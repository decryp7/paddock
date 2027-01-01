//! Sums for each thread. The thread writes without a lock; the writer of the report reads at the same time.
//!
//! A number is written by one thread only, so "read, add, write" can't lose anything. A table that is full says how much it didn't take.

use crate::limits;
use crate::who::{By, Class, Code, Method, Pair};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::OnceLock;

const CHUNK: usize = 256;
const CHUNKS: usize = limits::METHODS as usize / CHUNK;
/// How many places are tried before a table says "full".
const TRIES: usize = 16;

/// Adds to a number that only this thread writes.
fn add(to: &AtomicU64, n: u64) {
    to.store(to.load(Relaxed).wrapping_add(n), Relaxed);
}

/// How a call ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// It returned.
    Left,
    /// It ended with a tail call: another method took its place.
    Tail,
    /// An exception went through it.
    Unwound,
}

#[derive(Debug, Default)]
struct Row {
    entered: AtomicU64,
    left: AtomicU64,
    tail: AtomicU64,
    unwound: AtomicU64,
    open: AtomicU64,
    total: AtomicU64,
    own: AtomicU64,
}

/// What was counted for one method.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MethodSum {
    /// How often it was called.
    pub entered: u64,
    /// How often it returned.
    pub left: u64,
    /// How often it ended with a tail call.
    pub tail: u64,
    /// How often an exception went through it.
    pub unwound: u64,
    /// Calls that are open now.
    pub open: u64,
    /// Time from enter to end, in ticks; of calls inside themselves only the outermost counts.
    pub total: u64,
    /// The same without the calls inside it.
    pub own: u64,
}

impl MethodSum {
    /// Whether every call is accounted for. Calls that were too deep for the stack are not in `open`, so this is asked only when none was.
    pub fn is_balanced(&self) -> bool {
        self.entered == self.left + self.tail + self.unwound + self.open
    }
}

#[derive(Debug, Default)]
struct Slot {
    /// A [`Pair`], or 0 while the place is free.
    key: AtomicU64,
    count: AtomicU64,
    amount: AtomicU64,
}

/// Sums for pairs, such as caller and method. Open addressing in a fixed table.
#[derive(Debug)]
pub struct PairTable {
    slots: Box<[Slot]>,
    used: AtomicUsize,
    limit: usize,
}

impl PairTable {
    /// A table for `limit` pairs.
    pub fn new(limit: usize) -> PairTable {
        // Twice the places, a power of two: then a free one is near, and the remainder is a mask.
        let places = (limit.max(1) * 2).next_power_of_two();
        PairTable {
            slots: (0..places).map(|_| Slot::default()).collect(),
            used: AtomicUsize::new(0),
            limit,
        }
    }

    /// Adds one and `amount` to a pair. `false`: the table is full and nothing was added.
    #[must_use]
    pub fn add(&self, pair: Pair, amount: u64) -> bool {
        let key = pair.number();
        let mask = self.slots.len() - 1;
        let start = (key.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 40) as usize;
        for step in 0..TRIES.min(self.slots.len()) {
            let Some(slot) = self.slots.get((start + step) & mask) else {
                return false;
            };
            let here = slot.key.load(Relaxed);
            if here == key {
                add(&slot.count, 1);
                add(&slot.amount, amount);
                return true;
            }
            if here == 0 {
                let used = self.used.load(Relaxed);
                if used >= self.limit {
                    return false;
                }
                slot.count.store(1, Relaxed);
                slot.amount.store(amount, Relaxed);
                // The key last: a reader that sees it may see a count that is one behind, never one of another pair.
                slot.key.store(key, Relaxed);
                self.used.store(used + 1, Relaxed);
                return true;
            }
        }
        false
    }

    fn gather<A: Code + Ord, B: Code + Ord>(&self, into: &mut BTreeMap<(A, B), PairSum>) {
        for slot in &self.slots {
            if let Some(pair) = Pair::read(slot.key.load(Relaxed)) {
                let sum = into.entry(pair).or_default();
                sum.count += slot.count.load(Relaxed);
                sum.amount += slot.amount.load(Relaxed);
            }
        }
    }
}

/// What was counted for a pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PairSum {
    /// How often.
    pub count: u64,
    /// The sum of the amounts, such as bytes.
    pub amount: u64,
}

/// What wasn't recorded, and why. Every number here is shown beside the results.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Lost {
    /// Calls on a thread for which there was no table.
    pub calls_without_table: u64,
    /// Calls deeper than the stack: counted, but without time and caller.
    pub calls_too_deep: u64,
    /// Calls whose caller wasn't recorded, because the table was full.
    pub callers: u64,
    /// New objects that weren't recorded: the table was full, or their thread had none.
    pub allocations: u64,
    /// Ends of calls that didn't fit to the open one.
    pub mismatches: u64,
    /// Methods that were left out, because there were too many.
    pub methods: u64,
    /// Methods that were left out, because .NET didn't say what or where they are.
    pub methods_not_known: u64,
    /// Objects whose size .NET didn't say. They are counted, and their bytes are missing.
    pub sizes: u64,
    /// Methods and types in the results whose whole name .NET didn't say. They are counted.
    pub names: u64,
}

impl Lost {
    /// Whether every count is whole.
    pub fn nothing(&self) -> bool {
        *self == Lost::default()
    }

    /// What is missing, a sentence for each. Empty when every count is whole.
    pub fn sentences(&self) -> Vec<String> {
        let all = [
            (
                self.calls_without_table,
                "calls are not counted: more threads ran at once than the library has tables for",
            ),
            (
                self.calls_too_deep,
                "calls have no time and no caller: too many calls were open inside each other",
            ),
            (self.callers, "calls have no caller: the table of callers was full"),
            (
                self.allocations,
                "new objects are not in the sums: their thread had no table, or it was full",
            ),
            (
                self.mismatches,
                "ends of calls did not fit to the open call, so the times there are not sure",
            ),
            (self.methods, "methods are not counted: there were too many"),
            (
                self.methods_not_known,
                "methods are not counted: .NET didn't say which ones they are",
            ),
            (
                self.sizes,
                "objects are counted without their bytes: .NET didn't say how large they are",
            ),
            (
                self.names,
                "methods and types have no whole name: .NET didn't say it, so a search by name may miss them",
            ),
        ];
        all.iter().filter(|(n, _)| *n > 0).map(|(n, text)| format!("{n} {text}")).collect()
    }
}

/// The sums of one thread.
#[derive(Debug)]
pub struct ThreadCounts {
    rows: Box<[OnceLock<Box<[Row]>>]>,
    callers: OnceLock<PairTable>,
    allocations: OnceLock<PairTable>,
    callers_limit: usize,
    too_deep: AtomicU64,
    callers_lost: AtomicU64,
    allocations_lost: AtomicU64,
    mismatches: AtomicU64,
}

impl Default for ThreadCounts {
    fn default() -> ThreadCounts {
        ThreadCounts::new(limits::CALLERS)
    }
}

impl ThreadCounts {
    /// Empty sums with room for `callers` pairs of caller and method. Memory is taken only for what is used.
    pub fn new(callers: usize) -> ThreadCounts {
        ThreadCounts {
            rows: (0..CHUNKS).map(|_| OnceLock::new()).collect(),
            callers: OnceLock::new(),
            allocations: OnceLock::new(),
            callers_limit: callers,
            too_deep: AtomicU64::new(0),
            callers_lost: AtomicU64::new(0),
            allocations_lost: AtomicU64::new(0),
            mismatches: AtomicU64::new(0),
        }
    }

    fn row(&self, method: Method) -> Option<&Row> {
        let n = method.place();
        let chunk = self.rows.get(n / CHUNK)?;
        chunk.get_or_init(|| (0..CHUNK).map(|_| Row::default()).collect()).get(n % CHUNK)
    }

    /// A call began. `false`: there is no such row.
    #[must_use]
    pub fn entered(&self, method: Method) -> bool {
        self.row(method).inspect(|r| add(&r.entered, 1)).is_some()
    }

    /// A call ended in one of the three ways.
    pub fn ended(&self, method: Method, how: End) {
        if let Some(r) = self.row(method) {
            add(
                match how {
                    End::Left => &r.left,
                    End::Tail => &r.tail,
                    End::Unwound => &r.unwound,
                },
                1,
            );
        }
    }

    /// The stack holds a new call of this method.
    pub fn opened(&self, method: Method) {
        if let Some(r) = self.row(method) {
            add(&r.open, 1);
        }
    }

    /// The stack gave a call back, with its times. A method inside itself adds its total time only once, when its outermost call ends.
    pub fn closed(&self, method: Method, total: u64, own: u64) {
        if let Some(r) = self.row(method) {
            let open = r.open.load(Relaxed).saturating_sub(1);
            r.open.store(open, Relaxed);
            if open == 0 {
                add(&r.total, total);
            }
            add(&r.own, own);
        }
    }

    /// Who called whom.
    pub fn called(&self, caller: By, method: Method) {
        let table = self.callers.get_or_init(|| PairTable::new(self.callers_limit));
        if !table.add(Pair::new(caller, method), 0) {
            add(&self.callers_lost, 1);
        }
    }

    /// A new object of a type.
    pub fn allocated(&self, by: By, class: Class, bytes: u64) {
        let table = self.allocations.get_or_init(|| PairTable::new(limits::ALLOCATIONS));
        if !table.add(Pair::new(by, class), bytes) {
            add(&self.allocations_lost, 1);
        }
    }

    /// A call deeper than the stack.
    pub fn too_deep(&self) {
        add(&self.too_deep, 1);
    }

    /// An end that didn't fit.
    pub fn mismatch(&self) {
        add(&self.mismatches, 1);
    }
}

/// The sums of all threads together.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Sums {
    /// By method.
    pub methods: BTreeMap<Method, MethodSum>,
    /// By caller and method.
    pub callers: BTreeMap<(By, Method), u64>,
    /// Objects and bytes, by who made them and by type.
    pub allocations: BTreeMap<(By, Class), PairSum>,
    /// What is missing.
    pub lost: Lost,
}

impl Sums {
    /// Adds the sums of the threads up. They may go on counting meanwhile; then each number is one of the last moments.
    pub fn of<'a>(threads: impl IntoIterator<Item = &'a ThreadCounts>) -> Sums {
        let (mut sums, mut callers) = (Sums::default(), BTreeMap::new());
        for t in threads {
            for (n, chunk) in t.rows.iter().enumerate() {
                for (i, r) in chunk.get().into_iter().flatten().enumerate() {
                    let entered = r.entered.load(Relaxed);
                    let Some(method) = Method::new((n * CHUNK + i + 1) as u32).filter(|_| entered > 0) else {
                        continue;
                    };
                    let sum = sums.methods.entry(method).or_default();
                    sum.entered += entered;
                    sum.left += r.left.load(Relaxed);
                    sum.tail += r.tail.load(Relaxed);
                    sum.unwound += r.unwound.load(Relaxed);
                    sum.open += r.open.load(Relaxed);
                    sum.total += r.total.load(Relaxed);
                    sum.own += r.own.load(Relaxed);
                }
            }
            if let Some(table) = t.callers.get() {
                table.gather(&mut callers);
            }
            if let Some(table) = t.allocations.get() {
                table.gather(&mut sums.allocations);
            }
            sums.lost.calls_too_deep += t.too_deep.load(Relaxed);
            sums.lost.callers += t.callers_lost.load(Relaxed);
            sums.lost.allocations += t.allocations_lost.load(Relaxed);
            sums.lost.mismatches += t.mismatches.load(Relaxed);
        }
        sums.callers = callers.into_iter().map(|(pair, sum): (_, PairSum)| (pair, sum.count)).collect();
        sums
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::who::ClassNumber;

    const A: Method = method(1);
    const B: Method = method(300);

    const fn method(n: u32) -> Method {
        Method::new(n).unwrap()
    }
    fn class(n: u32) -> Class {
        Class::Known(ClassNumber::new(n).unwrap())
    }

    #[test]
    fn threads_are_added_up() {
        let threads = [ThreadCounts::default(), ThreadCounts::default()];
        for t in &threads {
            for _ in 0..3 {
                assert!(t.entered(B));
                t.opened(B);
                t.called(By::Method(A), B);
                t.closed(B, 10, 4);
                t.ended(B, End::Left);
            }
            t.allocated(By::Method(B), class(7), 24);
            t.allocated(By::Unknown, class(7), 24);
        }
        let sums = Sums::of(&threads);
        let expected = MethodSum {
            entered: 6,
            left: 6,
            total: 60,
            own: 24,
            ..MethodSum::default()
        };
        assert_eq!(sums.methods, BTreeMap::from([(B, expected)]));
        assert!(expected.is_balanced());
        assert_eq!(sums.callers, BTreeMap::from([((By::Method(A), B), 6)]));
        let two = PairSum { count: 2, amount: 48 };
        assert_eq!(
            sums.allocations,
            BTreeMap::from([((By::Method(B), class(7)), two), ((By::Unknown, class(7)), two)])
        );
        assert!(sums.lost.nothing());
    }

    /// Each object is in the sums or in "lost", whoever made it and whatever it is (finding 2103: the first type, made outside, was in neither).
    #[test]
    fn no_pair_looks_like_a_free_place() {
        let t = ThreadCounts::default();
        let pairs = [
            (By::Outside, class(1)),
            (By::Unknown, class(1)),
            (By::Outside, Class::Unknown),
            (By::Method(A), Class::Unknown),
        ];
        for (by, class) in pairs {
            t.allocated(by, class, 24);
        }
        let sums = Sums::of([&t]);
        let one = PairSum { count: 1, amount: 24 };
        assert_eq!(sums.allocations, pairs.into_iter().map(|p| (p, one)).collect());
        assert!(sums.lost.nothing());
    }

    #[test]
    fn a_method_inside_itself_has_its_time_once() {
        let t = ThreadCounts::default();
        t.opened(A);
        t.opened(A);
        t.closed(A, 30, 30);
        t.closed(A, 100, 70);
        let sum = Sums::of([&t]).methods;
        assert!(sum.is_empty(), "a method without an enter is no result");
        assert!(t.entered(A));
        let sum = Sums::of([&t]).methods[&A];
        assert_eq!((sum.total, sum.own, sum.open), (100, 100, 0));
    }

    #[test]
    fn a_full_table_says_how_much_is_missing() {
        let t = ThreadCounts::new(2);
        for n in 1..=5 {
            t.called(By::Outside, method(n));
            t.called(By::Outside, method(n));
        }
        let sums = Sums::of([&t]);
        assert_eq!(sums.callers.len(), 2);
        assert_eq!(
            sums.callers.values().sum::<u64>() + sums.lost.callers,
            10,
            "each call is in one of the two"
        );
        assert!(!sums.lost.nothing());
        let none = ThreadCounts::new(0);
        none.called(By::Outside, A);
        assert_eq!(Sums::of([&none]).lost.callers, 1);
    }

    #[test]
    fn a_method_beyond_the_table_is_refused() {
        let t = ThreadCounts::default();
        assert!(t.entered(method(limits::METHODS)));
        assert!(!t.entered(method(limits::METHODS + 1)));
        assert!(!t.entered(method(u32::MAX)));
    }

    #[test]
    fn every_pair_up_to_the_limit_finds_a_place() {
        let t = PairTable::new(limits::CALLERS);
        let taken = (1..=limits::CALLERS as u32)
            .filter(|&n| t.add(Pair::new(method(1 + n / 64), method(n)), 1))
            .count();
        // Sixteen tries in a half empty table: a few may go without a place, and they are counted as missing.
        assert!(taken >= limits::CALLERS * 999 / 1000, "{taken}");
    }

    #[test]
    fn a_reader_beside_the_writer_never_sees_a_wrong_pair() {
        let t = ThreadCounts::default();
        std::thread::scope(|s| {
            let writer = s.spawn(|| {
                for n in 0..200_000u32 {
                    assert!(t.entered(A));
                    t.called(By::Method(A), method(1 + n % 50));
                }
            });
            let mut before = 0;
            while !writer.is_finished() {
                let sums = Sums::of([&t]);
                let now = sums.methods.get(&A).map_or(0, |m| m.entered);
                assert!(now >= before, "a count never goes back");
                before = now;
                assert!(sums
                    .callers
                    .keys()
                    .all(|(c, m)| *c == By::Method(A) && (1..=50).contains(&m.number())));
            }
        });
        let sums = Sums::of([&t]);
        assert_eq!(sums.methods[&A].entered, 200_000);
        assert_eq!(sums.callers.values().sum::<u64>(), 200_000);
    }
}
