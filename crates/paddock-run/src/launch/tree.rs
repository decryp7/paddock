//! What a step and each program below it used, from the looks at its processes. Pure: rows, times and names come in, lines go out.

use super::judge::{Facts, Finding, Judging, Limits, Since};
use super::ms;
use crate::programs::{
    End, Event, Judge, Left, Looks, Outcome, Program, Reading, Sign, Span, Start, Unread, Used,
};
use paddock_proc::hang::HangWatch;
use paddock_proc::{IoBytes, ProcessId, Progress, TreeRow, TreeTotals};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

/// A program's line, for the caller to put into its place: the program, the span that started it, the time and what happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Said {
    pub id: ProcessId,
    pub parent: Span,
    pub at: u64,
    pub event: Event,
}

/// How often the misses of one program are said: one that comes and goes would fill the output.
pub(super) const MISSES_SAID: u32 = 3;

/// One look, as it came.
pub(super) struct Look<'a> {
    /// Epoch microseconds.
    pub at: u64,
    pub since: Since,
    /// The step's command had ended.
    pub over: bool,
    pub rows: &'a [TreeRow],
    /// The bytes the step has printed so far.
    pub output: u64,
    /// The last thing the step printed says that it waits for a lock.
    pub waits: bool,
    /// Its output cannot go on at the moment, because of us.
    pub held: bool,
    /// Of the known processes the look does not hold: those confirmed gone. A look can miss one that has not ended.
    pub gone: &'a dyn Fn(&[ProcessId]) -> Vec<ProcessId>,
}

/// How the step ended, for the programs that were below it.
pub(super) struct Rest<'a> {
    /// What still ran when the step's command had ended.
    pub left: &'a [ProcessId],
    /// What became of them.
    pub outcome: Outcome,
    /// Those that were told to end and still run.
    pub still: &'a [ProcessId],
}

/// Processor time and bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Work {
    cpu: u64,
    io: IoBytes,
}

impl Work {
    fn add(&mut self, other: Work) {
        self.cpu = self.cpu.saturating_add(other.cpu);
        self.io.read = self.io.read.saturating_add(other.io.read);
        self.io.written = self.io.written.saturating_add(other.io.written);
        self.io.other = self.io.other.saturating_add(other.io.other);
    }

    fn at_least(&mut self, other: Work) {
        self.cpu = self.cpu.max(other.cpu);
        self.io.read = self.io.read.max(other.io.read);
        self.io.written = self.io.written.max(other.io.written);
        self.io.other = self.io.other.max(other.io.other);
    }
}

/// What one look saw of a program and everything below it.
#[derive(Debug, Clone, Copy, Default)]
struct Sum {
    work: Work,
    bytes: u64,
    /// Something of a program in it could not be read, so there may be more than this.
    partly: bool,
}

impl Sum {
    fn add(&mut self, part: &Sum) {
        self.work.add(part.work);
        self.bytes = self.bytes.saturating_add(part.bytes);
        self.partly |= part.partly;
    }
}

/// What the looks at one program and everything below it add up to.
#[derive(Debug, Clone)]
struct Sums {
    /// The most ever seen, for the record: a sum falls while an ended child is not waited for yet.
    work: Work,
    /// The sum of the last look that saw everything, or more than that: what the next one is compared with. The most ever seen would hide
    /// the work of a step after a program has ended whose time nobody takes over.
    last: Work,
    peak: u64,
    /// Whether its own processor time, bytes and memory were read at least once.
    read: (bool, bool, bool),
    looks: u64,
    not_measured: u64,
    idle_ms: u64,
    /// It counts the time in which nothing moved.
    watch: HangWatch,
    output: u64,
    sign: Option<Sign>,
}

impl Sums {
    fn new() -> Sums {
        Sums {
            work: Work::default(),
            last: Work::default(),
            peak: 0,
            read: (false, false, false),
            looks: 0,
            not_measured: 0,
            idle_ms: 0,
            watch: HangWatch::measuring(0),
            output: 0,
            sign: None,
        }
    }

    /// Takes one look. `None` for what could not be read of the program itself. `sum` is it and all below it: one with a part missing counts as
    /// not measured, and what it saw was used, so it counts for the peak. `held`: the program's own memory was read; one that has ended and
    /// was not collected yet has none, and nothing is missing then. What those below it hold counts all the same. `whole`: everything that belongs to `now` was read. What
    /// the look is worth to a judge comes back: `None` when it saw only a part and nothing of that part moved, because then nobody knows
    /// whether something did.
    fn take(
        &mut self,
        now: Option<Work>,
        whole: bool,
        sum: &Sum,
        held: bool,
        output: u64,
        passed: Duration,
    ) -> Option<Progress> {
        self.looks += 1;
        if now.is_none() || sum.partly {
            self.not_measured += 1;
        }
        if held || sum.bytes > 0 {
            self.peak = self.peak.max(sum.bytes);
            self.read.2 = true;
        }
        let (moved, used) = self.moves(now, whole, output);
        if !moved && used.is_some() {
            self.idle_ms = self.idle_ms.saturating_add(ms(passed));
        }
        self.watch.look(passed, output, used);
        used
    }

    /// Takes the newest numbers in. Whether something moved since the ones before, and the numbers as far as they say something.
    fn moves(&mut self, now: Option<Work>, whole: bool, output: u64) -> (bool, Option<Progress>) {
        let before = self.last;
        self.work.at_least(now.unwrap_or_default());
        // In a look that saw only a part, more than before is a sign of life, and less is what it missed.
        let rose = |w: &Work| w.cpu > before.cpu || w.io.total() > before.io.total();
        let now = now.filter(|w| whole || rose(w));
        self.last = now.unwrap_or(before);
        let sign = if output > self.output {
            Some(Sign::Output)
        } else if self.last.io != before.io {
            Some(Sign::Io)
        } else {
            (self.last.cpu != before.cpu).then_some(Sign::Cpu)
        };
        self.output = output;
        self.sign = sign.or(self.sign);
        let used = now.map(|w| Progress {
            cpu_micros: w.cpu,
            io_bytes: w.io.total(),
        });
        (sign.is_some(), used)
    }

    /// `output` is left out for a program below the step: nobody can tell who of them printed a line.
    fn used(&self, output: Reading<u64>) -> Used {
        let why = |read: bool| if read { Ok(()) } else { Err(Unread::Failed) };
        let (cpu, io, memory) = (why(self.read.0), why(self.read.1), why(self.read.2));
        Used {
            cpu_ms: cpu.map(|()| self.work.cpu / 1000),
            idle_ms: cpu.map(|()| self.idle_ms),
            peak_bytes: memory.map(|()| self.peak),
            read_bytes: io.map(|()| self.work.io.read),
            written_bytes: io.map(|()| self.work.io.written),
            output_bytes: output,
            longest_quiet_ms: cpu.map(|()| ms(self.watch.longest())),
            last_sign: self.sign.ok_or(if cpu.is_ok() {
                Unread::Gone
            } else {
                Unread::Failed
            }),
        }
    }

    fn looks(&self) -> Looks {
        Looks {
            taken: self.looks,
            not_measured: self.not_measured,
        }
    }
}

/// Of a program below the step, and of a step without a judge.
pub(super) const NO_JUDGE: Judge = Judge {
    found: Err(Unread::SwitchedOff),
    due: 0,
    looks: 0,
    not_measured: 0,
};

/// A process that runs, or ran at the look before.
struct Known {
    /// What its time goes to when it ends. When that ends first, this is the one above it.
    parent: Option<ProcessId>,
    /// What started it, as the first look at it found; that one has a line of its own, also when it is over by now.
    starter: Option<ProcessId>,
    /// Its own newest numbers, and those of its ended children that the system does not add to it.
    own: Work,
    gone: Work,
    /// Whether the system adds an ended child's processor time to the one that waited for it.
    adds_up: bool,
    sums: Sums,
    name: Option<String>,
    /// The span of what started it, once its start was written.
    below: Option<Span>,
}

impl Known {
    fn new(name: Option<String>) -> Known {
        Known {
            parent: None,
            starter: None,
            own: Work::default(),
            gone: Work::default(),
            adds_up: false,
            sums: Sums::new(),
            name,
            below: None,
        }
    }
}

/// Those of the look of which something could not be read. One that has ended, and that nobody has reaped, has nothing left to read.
fn unread(look: &Look<'_>) -> BTreeSet<ProcessId> {
    let read = |r: &&TreeRow| r.memory.is_some() && r.sample.is_some_and(|s| s.io.is_some());
    let open = look.rows.iter().filter(|r| !read(r));
    let open: Vec<ProcessId> = open.map(|r| r.id).collect();
    if open.is_empty() {
        return BTreeSet::new();
    }
    let gone = (look.gone)(&open);
    open.into_iter().filter(|id| !gone.contains(id)).collect()
}

/// `ids`, each after the one that `parent` names for it; where that says nothing, the older one first. The pid says nothing (Windows gives any
/// that is free), and the start alone is not enough: Linux counts it in hundredths of a second, so a parent and its child can have the same.
/// Parents in a circle end where the circle closes.
pub(super) fn parents_first(
    ids: impl IntoIterator<Item = ProcessId>,
    parent: impl Fn(ProcessId) -> Option<ProcessId>,
) -> Vec<ProcessId> {
    let mut open: BTreeSet<_> = ids.into_iter().map(|id| (id.started(), id)).collect();
    let mut out = Vec::with_capacity(open.len());
    while let Some((_, first)) = open.pop_first() {
        // It and those above it that have no place yet.
        let mut line = vec![first];
        let mut at = first;
        while let Some(up) = parent(at).filter(|p| open.remove(&(p.started(), *p))) {
            line.push(up);
            at = up;
        }
        out.extend(line.into_iter().rev());
    }
    out
}

/// No tree of programs is deeper; a walk up ends here whatever the rows say.
const DEEPEST: usize = 1000;

/// The step's processes.
pub(super) struct Tree<'a> {
    root: ProcessId,
    span: Span,
    program: Program,
    step: Sums,
    /// `None`: nobody judges the step.
    judge: Option<Judging>,
    finding: Option<Finding>,
    known: BTreeMap<ProcessId, Known>,
    /// The step's own process under the name of the program it became (`bash -c "cargo test"` runs as cargo).
    became: bool,
    /// The look that found the step's command ended was taken: what a later one would see is the launcher's own end of the programs.
    closed: bool,
    /// Known programs the last look did not hold and that were not confirmed gone.
    unsure: BTreeSet<ProcessId>,
    /// Those of them that were not said yet ([`Tree::take_missed`]).
    missed: Vec<ProcessId>,
    /// How often each was missed anew.
    times_missed: BTreeMap<ProcessId, u32>,
    /// The misses that are not said, of programs that came and went more often than [`MISSES_SAID`].
    misses_left_out: u64,
    counts: (Reading<u64>, Reading<u64>),
    listed: &'a dyn Fn(&str) -> bool,
    name: &'a dyn Fn(ProcessId) -> Option<String>,
}

impl<'a> Tree<'a> {
    /// The tree of the step `span`, whose command runs as `root` and was started as `program`.
    pub fn new(
        root: ProcessId,
        span: Span,
        program: Program,
        listed: &'a dyn Fn(&str) -> bool,
        name: &'a dyn Fn(ProcessId) -> Option<String>,
    ) -> Tree<'a> {
        Tree {
            root,
            span,
            program,
            step: Sums::new(),
            judge: None,
            finding: None,
            known: BTreeMap::new(),
            became: false,
            closed: false,
            unsure: BTreeSet::new(),
            missed: Vec::new(),
            times_missed: BTreeMap::new(),
            misses_left_out: 0,
            counts: (Err(Unread::Gone), Err(Unread::Gone)),
            listed,
            name,
        }
    }

    /// The same tree, its step judged by `limits`; `None`: by nobody.
    pub fn judged_by(mut self, limits: Option<Limits>) -> Tree<'a> {
        if let Some(limits) = limits {
            self.judge = Some(Judging::new(limits));
        }
        self
    }

    /// What the judge found since this was asked last.
    pub fn take_finding(&mut self) -> Option<Finding> {
        self.finding.take()
    }

    /// Every process of the last look: the next one finds those of them whose parent has ended.
    pub fn known(&self) -> Vec<ProcessId> {
        self.known.keys().copied().collect()
    }

    /// The most memory the step used at once, in bytes; `None`: it could not be read.
    pub fn peak(&self) -> Option<u64> {
        self.step.read.2.then_some(self.step.peak)
    }

    /// The programs a look has missed since this was asked last.
    pub fn take_missed(&mut self) -> Vec<ProcessId> {
        std::mem::take(&mut self.missed)
    }

    /// How many misses [`Tree::take_missed`] left out.
    pub fn misses_left_out(&self) -> u64 {
        self.misses_left_out
    }

    /// The step's processor time so far, microseconds.
    pub fn cpu_micros(&self) -> u64 {
        self.step.work.cpu
    }

    /// How many programs ran at the last look, and their threads.
    pub fn counts(&self) -> (Reading<u64>, Reading<u64>) {
        self.counts
    }

    /// Takes one look and says which programs began and ended. The one that finds the command ended is the last that counts.
    pub fn look(&mut self, look: &Look<'_>) -> Vec<Said> {
        if self.closed {
            return Vec::new();
        }
        self.closed = look.over;
        // One that could not be read is no zero.
        let threads: Option<u64> = look.rows.iter().map(|r| r.threads.map(u64::from)).sum();
        self.counts = (
            u64::try_from(look.rows.len()).map_err(|_| Unread::Failed),
            threads.ok_or(Unread::Failed),
        );
        let (mut said, mut ends) = (Vec::new(), Vec::new());
        let seen = look.since.seen();
        let here: BTreeSet<ProcessId> = look.rows.iter().map(|r| r.id).collect();
        // Written at the second look, when the name is right; a program that ends before it is written at its end.
        let mut due = Vec::new();
        for r in look.rows {
            let k = self.known.entry(r.id).or_insert_with(|| Known::new(None));
            k.parent = r.parent.or(k.parent);
            if k.sums.looks == 0 {
                k.starter = k.starter.or(r.parent);
            } else if k.below.is_none() {
                due.push(r.id);
            }
            // Again at the second look: a shell or a starter may have become its program meanwhile.
            if k.sums.looks < 2 {
                k.name = (self.name)(r.id).or(k.name.take());
            }
            if let Some(s) = r.sample {
                k.own.at_least(Work {
                    cpu: s.micros.saturating_add(s.waited_micros.unwrap_or(0)),
                    io: s.io.unwrap_or_default(),
                });
                k.adds_up |= s.waited_micros.is_some();
                k.sums.read.0 = true;
                k.sums.read.1 |= s.io.is_some();
            }
        }
        self.unsure.retain(|id| !here.contains(id));
        let missing = self.known.keys().copied();
        let mut missing = self.in_order(missing.filter(|id| !here.contains(id)));
        // Those below first, so that what a program left goes to a parent that is still in the table.
        missing.reverse();
        let gone = if missing.is_empty() {
            Vec::new()
        } else {
            (look.gone)(&missing)
        };
        let gone: BTreeSet<ProcessId> = gone.into_iter().collect();
        // The end of one that the last look finds gone is written with the step's: a launcher that did not wait for this look may have
        // ended it, and names it then.
        let ended = |id: ProcessId, root| gone.contains(&id) && id != root && !look.over;
        due.extend(missing.iter().filter(|id| ended(**id, self.root)));
        for id in self.in_order(due) {
            self.write_start(id, &mut said);
        }
        for id in missing {
            // One that was only missed is not over: it would be written as ended, and then as started a second time.
            if !gone.contains(&id) {
                if self.unsure.insert(id) {
                    let times = self.times_missed.entry(id).or_default();
                    *times += 1;
                    if *times <= MISSES_SAID {
                        self.missed.push(id);
                    } else {
                        self.misses_left_out += 1;
                    }
                }
                // Nothing of it was seen: the look is one in which it was not measured, and its numbers are not whole.
                if let Some(k) = self.known.get_mut(&id) {
                    k.sums.take(None, false, &Sum::default(), false, 0, seen);
                }
                continue;
            }
            self.unsure.remove(&id);
            self.leaves(id);
            if ended(id, self.root) {
                let end = (Outcome::NotKnown, Unread::NotOffered);
                self.write_end(id, look.at, end, &mut ends);
                self.forget(id);
            }
        }
        let unread = unread(look);
        let sums = self.below(look.rows, &unread);
        for r in look.rows {
            let Some(k) = self.known.get_mut(&r.id) else {
                continue;
            };
            let sum = sums.get(&r.id).copied().unwrap_or_default();
            let work = r.sample.map(|_| sum.work);
            k.sums.take(work, true, &sum, r.memory.is_some(), 0, seen);
        }
        let own = look.rows.iter().find(|r| r.id == self.root);
        let whole = sums.get(&self.root).copied().unwrap_or_default();
        self.step.read.0 |= own.is_some_and(|r| r.sample.is_some());
        self.step.read.1 |= own.is_some_and(|r| r.sample.is_some_and(|s| s.io.is_some()));
        let counted = |r: &TreeRow| r.sample.is_some() || !unread.contains(&r.id);
        let counted = look.rows.iter().all(counted);
        let used = self.step.take(
            own.and_then(|r| r.sample).map(|_| whole.work),
            self.unsure.is_empty() && counted,
            &whole,
            own.is_some_and(|r| r.memory.is_some()),
            look.output,
            seen,
        );
        self.judge(look, used);
        said.append(&mut ends);
        said
    }

    /// `ids`, a program after the one that started it. One without a known parent was started by the step.
    fn in_order(&self, ids: impl IntoIterator<Item = ProcessId>) -> Vec<ProcessId> {
        parents_first(ids, |id| {
            let up = self.known.get(&id).and_then(|k| k.parent);
            up.or(Some(self.root)).filter(|_| id != self.root)
        })
    }

    /// Hands the look to the step's judge.
    fn judge(&mut self, look: &Look<'_>, used: Option<Progress>) {
        let Some(judge) = &mut self.judge else {
            return;
        };
        let found = judge.look(&Facts {
            since: look.since,
            over: look.over,
            used,
            output: look.output,
            waits: look.waits,
            held: look.held,
            paused: look
                .rows
                .iter()
                .any(|r| r.sample.and_then(|s| s.stopped) == Some(true)),
        });
        self.finding = found.or(self.finding);
    }

    /// The step has ended: what is still open is closed. `totals` is the system's own count, read before the step was reaped.
    pub fn finish(
        &mut self,
        at: u64,
        output: u64,
        totals: Option<TreeTotals>,
        end: &End,
        rest: &Rest<'_>,
    ) -> (End, Vec<Said>) {
        if let Some(t) = totals {
            let work = Work {
                cpu: t.cpu_micros,
                io: t.io.unwrap_or_default(),
            };
            self.step.read.0 = true;
            self.step.read.1 |= t.io.is_some();
            self.step.moves(Some(work), false, output);
        } else {
            self.step.moves(None, false, output);
        }
        let mut used = self.step.used(Ok(output));
        let judge = self.judge.as_ref().map_or(NO_JUDGE, |judge| {
            used.longest_quiet_ms = used.longest_quiet_ms.map(|_| ms(judge.longest()));
            judge.end()
        });
        let step = End {
            used,
            looks: self.step.looks(),
            judge,
            ..end.clone()
        };
        let mut said = Vec::new();
        for id in rest.left.iter().chain(rest.still) {
            // Started between the last look and the step's end.
            let name = self.name;
            self.known
                .entry(*id)
                .or_insert_with(|| Known::new(name(*id)));
        }
        let mut open = self.in_order(self.known());
        open.retain(|id| *id != self.root);
        for id in &open {
            self.write_start(*id, &mut said);
        }
        for id in open.into_iter().rev() {
            let how = match rest.outcome {
                _ if rest.still.contains(&id) => (Outcome::NotEnded, Unread::StillRunning),
                // Missed by the last look and never confirmed gone: that it ended could not be read.
                _ if self.unsure.contains(&id) && !rest.left.contains(&id) => {
                    (Outcome::NotKnown, Unread::Failed)
                }
                _ if !rest.left.contains(&id) => (Outcome::NotKnown, Unread::NotOffered),
                Outcome::Released => (Outcome::Released, Unread::StillRunning),
                ended => (ended, Unread::NotOffered),
            };
            self.write_end(id, at, how, &mut said);
        }
        if self.became {
            let used = Used {
                output_bytes: Err(Unread::NotOffered),
                ..step.used.clone()
            };
            let event = Event::ProgramEnd(End {
                used,
                ..step.clone()
            });
            said.push(Said {
                id: self.root,
                parent: self.span.clone(),
                at,
                event,
            });
        }
        (step, said)
    }

    /// Hands what an ended program used on to its parent where the system does not.
    fn leaves(&mut self, id: ProcessId) {
        let Some(k) = self.known.get(&id) else {
            return;
        };
        let Some(parent) = k.parent else { return };
        let mut left = k.gone;
        let mut own = k.own;
        // Also when its parent went with it: the time is then with the parent's own parent.
        if k.adds_up {
            own.cpu = 0;
        }
        if IoBytes::HOLDS_WAITED {
            own.io = IoBytes::default();
        }
        left.add(own);
        if let Some(p) = self.known.get_mut(&parent) {
            p.gone.add(left);
        }
    }

    /// Takes an ended program out; what it started belongs to its own parent from now on.
    fn forget(&mut self, id: ProcessId) {
        let parent = self.known.remove(&id).and_then(|k| k.parent);
        for k in self.known.values_mut().filter(|k| k.parent == Some(id)) {
            k.parent = parent;
        }
    }

    /// Of each process of the look the sum over itself and everything below it: its work and its memory. `unread`: of these something is missing.
    fn below(&self, rows: &[TreeRow], unread: &BTreeSet<ProcessId>) -> BTreeMap<ProcessId, Sum> {
        let mut sums: BTreeMap<ProcessId, Sum> = BTreeMap::new();
        for r in rows {
            let Some(k) = self.known.get(&r.id) else {
                continue;
            };
            let mut work = k.own;
            work.add(k.gone);
            let part = Sum {
                work,
                bytes: r.memory.unwrap_or(0),
                partly: unread.contains(&r.id),
            };
            let mut at = Some(r.id);
            // One without a known parent was started by the step.
            let mut reached = false;
            for _ in 0..DEEPEST {
                let Some(id) = at else { break };
                sums.entry(id).or_default().add(&part);
                reached |= id == self.root;
                at = self.known.get(&id).and_then(|k| k.parent);
            }
            if !reached {
                sums.entry(self.root).or_default().add(&part);
            }
        }
        sums
    }

    fn write_start(&mut self, id: ProcessId, said: &mut Vec<Said>) {
        let Some(k) = self.known.get(&id) else {
            return;
        };
        if k.below.is_some() {
            return;
        }
        let program = Program::of(k.name.as_deref().unwrap_or(""), self.listed);
        let starter = k.starter;
        if id == self.root {
            // The program the step was started as has the step's own line.
            if program == self.program || k.name.is_none() {
                return;
            }
            self.became = true;
        }
        let parent = starter
            .filter(|p| *p != self.root)
            .or(Some(self.root).filter(|root| self.became && id != *root))
            .map_or_else(|| self.span.clone(), Span::program);
        if let Some(k) = self.known.get_mut(&id) {
            k.below = Some(parent.clone());
        }
        said.push(Said {
            id,
            parent,
            at: id.started().as_micros(),
            event: Event::ProgramStart(Start {
                program,
                process: id,
            }),
        });
    }

    fn write_end(
        &self,
        id: ProcessId,
        at: u64,
        (outcome, why): (Outcome, Unread),
        said: &mut Vec<Said>,
    ) {
        let Some(k) = self.known.get(&id) else {
            return;
        };
        let Some(parent) = k.below.clone() else {
            return;
        };
        said.push(Said {
            id,
            parent,
            at,
            event: Event::ProgramEnd(End {
                left: Left::Unread(why),
                outcome,
                duration_ms: at.saturating_sub(id.started().as_micros()) / 1000,
                used: k.sums.used(Err(Unread::NotOffered)),
                looks: k.sums.looks(),
                judge: NO_JUDGE,
            }),
        });
    }
}
