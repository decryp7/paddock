//! What is alive: a picture of all objects, how types grow from one picture to the next, what holds an object, and objects that .NET moved.

use crate::limits;
use crate::who::{Class, ClassNumber, Place};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::num::NonZeroU32;

/// An object's bytes. `None`: .NET didn't say. No object has 0.
pub type Size = Option<NonZeroU32>;

/// A size for sums: one that isn't known adds nothing, and the results say how often that was.
pub fn adds(size: Size) -> u64 {
    size.map_or(0, |n| u64::from(n.get()))
}

/// One object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Object {
    address: u64,
    class: Class,
    bytes: Size,
    first_reference: u32,
    references: u32,
}

/// What keeps the first object of a chain alive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootKind {
    /// Something that .NET doesn't name further, static fields among them.
    Other,
    /// A variable of a running method.
    Stack,
    /// It waits for its finalizer.
    Finalizer,
    /// A handle, such as one given to code outside .NET.
    Handle,
}

impl RootKind {
    /// The kind for .NET's number (`COR_PRF_GC_ROOT_KIND`).
    pub fn of(number: u32) -> RootKind {
        match number {
            1 => RootKind::Stack,
            2 => RootKind::Finalizer,
            3 => RootKind::Handle,
            _ => RootKind::Other,
        }
    }
}

/// Whether a root keeps its object alive, by .NET's marks (`COR_PRF_GC_ROOT_FLAGS`). A weak one (2) only points at it.
pub fn holds(marks: u32) -> bool {
    marks & 2 == 0
}

/// How much one picture may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Room {
    /// Objects.
    pub objects: usize,
    /// References between them.
    pub references: usize,
    /// Roots.
    pub roots: usize,
}

impl Default for Room {
    fn default() -> Room {
        Room {
            objects: limits::OBJECTS,
            references: limits::REFERENCES,
            roots: limits::ROOTS,
        }
    }
}

/// Makes sure that one more fits. `false`: the limit is reached, or the system has no memory left. The program around us needs the memory too, so
/// a picture with something missing is better than the end of the program.
fn fits<T>(list: &mut Vec<T>, limit: usize) -> bool {
    list.len() < limit && (list.len() < list.capacity() || list.try_reserve(1).is_ok())
}

/// All objects of one moment, while .NET lists them.
#[derive(Debug, Default)]
pub struct Picture {
    objects: Vec<Object>,
    references: Vec<u64>,
    /// For each reference, where in its object it stands. Empty when nobody asked for holders.
    places: Vec<Place>,
    roots: Vec<(u64, RootKind)>,
    with_places: bool,
    room: Room,
    missing: u64,
}

/// Objects and bytes of a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Alive {
    /// The type.
    pub class: Class,
    /// How many.
    pub objects: u64,
    /// How many bytes.
    pub bytes: u64,
}

/// What a picture says.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Summary {
    /// .NET's answer to the request; below 0 it refused, and nothing is known.
    pub answer: i32,
    /// The types, the most bytes first; at most [`limits::PICTURE_TYPES`].
    pub types: Vec<Alive>,
    /// How many types there are in all.
    pub types_in_all: u64,
    /// All objects.
    pub objects: u64,
    /// All bytes.
    pub bytes: u64,
    /// Roots.
    pub roots: u64,
    /// Objects, references and roots that had no room. Not 0: the counts are too low, and a chain may be missing.
    pub missing: u64,
    /// Objects of a type that isn't known, or whose name isn't. Not 0: a type without a line may be among them.
    pub of_unknown_type: u64,
}

impl Summary {
    /// Whether the picture holds every object with its type and that type's name. Only then does "not in it" mean "none is alive".
    pub fn whole(&self) -> bool {
        self.answer >= 0 && self.missing == 0 && self.of_unknown_type == 0
    }

    /// How many objects of a type were alive. `None`: the picture can't say. `class` is `None` for a type that the results don't name at all.
    pub fn alive(&self, class: Option<Class>) -> Option<u64> {
        match self.types.iter().find(|t| Some(t.class) == class) {
            // A type with a number has it for all its objects, so none of them is among the unknown ones.
            Some(t) => (self.missing == 0).then_some(t.objects),
            None => (self.whole() && self.types.len() as u64 == self.types_in_all).then_some(0),
        }
    }
}

/// One object of a chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Link {
    /// Its type.
    pub class: Class,
    /// Its size.
    pub bytes: Size,
    /// Where in it the reference to the next one stands.
    pub place: Place,
}

/// What was found out about what holds a type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Holding<C> {
    /// This holds an object of it.
    Chain(C),
    /// No object of it is alive.
    NoneAlive,
    /// One may be alive, and no way to it was found: the picture isn't whole, or .NET didn't name what holds it.
    Unknown,
}

/// What holds an object: from the root to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chain {
    /// What keeps the first one alive.
    pub root: RootKind,
    /// The objects, the held one last.
    pub links: Vec<Link>,
    /// Links that were left out in the middle, because the chain is longer than [`limits::CHAIN`].
    pub left_out: u64,
}

impl Picture {
    /// An empty picture. `with_places`: say for each reference where it stands, so that a chain can name fields.
    pub fn new(with_places: bool) -> Picture {
        Picture {
            with_places,
            ..Picture::default()
        }
    }

    /// The same with another limit.
    pub fn with_room(self, room: Room) -> Picture {
        Picture { room, ..self }
    }

    /// Whether places are wanted.
    pub fn with_places(&self) -> bool {
        self.with_places
    }

    /// An object with its references and, when wanted, their places.
    pub fn object(&mut self, address: u64, class: Class, bytes: Size, references: impl ExactSizeIterator<Item = (u64, Place)>) {
        let first = self.references.len();
        if !fits(&mut self.objects, self.room.objects) {
            self.missing += 1;
            return;
        }
        let asked = references.len();
        for (to, place) in references {
            let fits =
                fits(&mut self.references, self.room.references) && (!self.with_places || fits(&mut self.places, self.room.references));
            if !fits {
                break;
            }
            self.references.push(to);
            if self.with_places {
                self.places.push(place);
            }
        }
        let kept = self.references.len() - first;
        self.missing += (asked - kept) as u64;
        self.objects.push(Object {
            address,
            class,
            bytes,
            // Both fit: there are at most `limits::REFERENCES` of them.
            first_reference: first as u32,
            references: kept as u32,
        });
    }

    /// Something that points at an object from outside the heap, with .NET's marks for it. Only what keeps the object alive is taken.
    pub fn root(&mut self, address: u64, kind: RootKind, marks: u32) {
        if address == 0 || !holds(marks) {
            return;
        }
        if fits(&mut self.roots, self.room.roots) {
            self.roots.push((address, kind));
        } else {
            self.missing += 1;
        }
    }

    /// The picture's sums. `answer` is .NET's to the request for it, and `unnamed` are the types whose whole name isn't known.
    pub fn summary(&self, answer: i32, unnamed: &BTreeSet<ClassNumber>) -> Summary {
        let mut by_class: BTreeMap<Class, Alive> = BTreeMap::new();
        for o in &self.objects {
            let alive = by_class.entry(o.class).or_insert(Alive {
                class: o.class,
                objects: 0,
                bytes: 0,
            });
            alive.objects += 1;
            alive.bytes += adds(o.bytes);
        }
        let types_in_all = by_class.len() as u64;
        let of_unknown_type = by_class.values().filter(|t| match t.class {
            Class::Known(number) => unnamed.contains(&number),
            Class::Unknown => true,
        });
        let of_unknown_type = of_unknown_type.map(|t| t.objects).sum();
        let mut types: Vec<Alive> = by_class.into_values().collect();
        types.sort_by_key(|t| (std::cmp::Reverse(t.bytes), t.class));
        types.truncate(limits::PICTURE_TYPES);
        Summary {
            answer,
            types,
            types_in_all,
            objects: self.objects.len() as u64,
            bytes: self.objects.iter().map(|o| adds(o.bytes)).sum(),
            roots: self.roots.len() as u64,
            missing: self.missing,
            of_unknown_type,
        }
    }

    /// For each wanted type the shortest chain from a root to one of its objects. `summary` is this picture's: it knows whether the picture is whole.
    pub fn holders(&mut self, summary: &Summary, wanted: &[Class]) -> Vec<Holding<Chain>> {
        // How each object was reached: from a root, or from an object at a place.
        let (mut reached, mut open): (Vec<Option<Step>>, VecDeque<u32>) = (Vec::new(), VecDeque::new());
        let count = self.objects.len();
        if reached.try_reserve_exact(count).is_err() || open.try_reserve_exact(count).is_err() {
            return wanted.iter().map(|_| Holding::Unknown).collect();
        }
        reached.resize(count, None);
        // By address, so that they can be looked up without a second table. What refers to them names addresses, not places in this list.
        self.objects.sort_unstable_by_key(|o| o.address);
        for &(address, kind) in &self.roots {
            reach(&self.objects, &mut reached, &mut open, address, Step::Root(kind));
        }
        let mut found: Vec<Option<u32>> = vec![None; wanted.len()];
        while let Some(i) = open.pop_front() {
            let Some(o) = self.objects.get(i as usize) else { continue };
            for (slot, _) in found.iter_mut().zip(wanted).filter(|(slot, w)| slot.is_none() && **w == o.class) {
                *slot = Some(i);
            }
            if found.iter().all(Option::is_some) {
                break;
            }
            let first = o.first_reference as usize;
            for k in first..first + o.references as usize {
                let place = self.places.get(k).copied().unwrap_or(Place::Unknown);
                if let Some(&to) = self.references.get(k) {
                    reach(&self.objects, &mut reached, &mut open, to, Step::From(i, place));
                }
            }
        }
        found
            .iter()
            .zip(wanted)
            .map(|(f, class)| match f.and_then(|f| self.chain(&reached, f)) {
                Some(chain) => Holding::Chain(chain),
                None if summary.whole() && self.objects.iter().all(|o| o.class != *class) => Holding::NoneAlive,
                None => Holding::Unknown,
            })
            .collect()
    }

    fn chain(&self, reached: &[Option<Step>], to: u32) -> Option<Chain> {
        let (mut links, mut left_out, mut at, mut place) = (VecDeque::new(), 0, to, Place::Unknown);
        loop {
            let o = self.objects.get(at as usize)?;
            links.push_front(Link {
                class: o.class,
                bytes: o.bytes,
                place,
            });
            if links.len() > limits::CHAIN {
                // The end near the held object and the one near the root say the most: of a long chain the middle goes.
                links.remove(limits::CHAIN / 2);
                left_out += 1;
            }
            match (*reached.get(at as usize)?)? {
                Step::Root(root) => {
                    return Some(Chain {
                        root,
                        links: links.into(),
                        left_out,
                    })
                }
                Step::From(holder, where_) => (at, place) = (holder, where_),
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Step {
    Root(RootKind),
    From(u32, Place),
}

/// Takes down how the object at an address was reached. The address may lie inside it: a variable can point at a field or an entry.
fn reach(objects: &[Object], reached: &mut [Option<Step>], open: &mut VecDeque<u32>, address: u64, how: Step) {
    let after = objects.partition_point(|o| o.address <= address);
    let Some((i, o)) = after.checked_sub(1).and_then(|i| Some((i, objects.get(i)?))) else {
        return;
    };
    if address - o.address < adds(o.bytes).max(1) {
        if let Some(slot @ None) = reached.get_mut(i) {
            *slot = Some(how);
            // There are at most `limits::OBJECTS` of them.
            open.push_back(i as u32);
        }
    }
}

/// How many objects of a type came from one picture to the next, for the last `rounds` steps. `None`: one of the two pictures can't say
/// ([`Summary::alive`]).
pub fn growth(pictures: &[Summary], class: Option<Class>, rounds: usize) -> Vec<Option<i64>> {
    let counts: Vec<Option<i64>> = pictures.iter().map(|p| i64::try_from(p.alive(class)?).ok()).collect();
    let steps: Vec<Option<i64>> = counts.windows(2).map(|w| Some(w[1]? - w[0]?)).collect();
    steps[steps.len().saturating_sub(rounds)..].to_vec()
}

/// The objects of one type, followed through collections. .NET moves objects, so an address alone says nothing later.
#[derive(Debug, Default)]
pub struct Followed {
    addresses: BTreeSet<u64>,
    seen: u64,
    moves: u64,
    gone: u64,
    missing: u64,
}

/// What one collection did to the memory it looked at. Ranges are start and length.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cleared {
    /// The memory that was collected. `None`: .NET didn't say.
    pub collected: Option<Vec<(u64, u64)>>,
    /// Where live objects were, how long the range is, and where it went.
    pub moved: Vec<(u64, u64, u64)>,
    /// Ranges of live objects that stayed.
    pub stayed: Vec<(u64, u64)>,
    /// Ranges that had no room, or whose length .NET couldn't say: in this interface it stops at 4 GB, and the greatest number means "more".
    pub missing: u64,
}

impl Cleared {
    /// A collection of this memory begins.
    pub fn begins(collected: Option<Vec<(u64, u64)>>) -> Cleared {
        Cleared {
            collected,
            ..Cleared::default()
        }
    }

    /// Takes down a range that moved.
    pub fn moves(&mut self, from: u64, length: u32, to: u64) {
        if length < u32::MAX && fits(&mut self.moved, limits::RANGES) {
            self.moved.push((from, u64::from(length), to));
        } else {
            self.missing += 1;
        }
    }

    /// Takes down a range that stayed.
    pub fn stays(&mut self, start: u64, length: u32) {
        if length < u32::MAX && fits(&mut self.stayed, limits::RANGES) {
            self.stayed.push((start, u64::from(length)));
        } else {
            self.missing += 1;
        }
    }
}

/// Where the followed objects are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FollowedSum {
    /// Made so far.
    pub made: u64,
    /// Alive at the last collection, or made since.
    pub alive: u64,
    /// Moves that were followed.
    pub moves: u64,
    /// Gone.
    pub gone: u64,
    /// Not followed, or no longer: there were too many, or .NET didn't say what it did. Not 0: the other numbers are too low.
    pub missing: u64,
}

impl Followed {
    /// A new object.
    pub fn made(&mut self, address: u64) {
        self.seen += 1;
        if self.addresses.len() < limits::FOLLOWED {
            self.addresses.insert(address);
        } else {
            self.missing += 1;
        }
    }

    /// A collection has ended.
    pub fn after(&mut self, mut cleared: Cleared) {
        cleared.moved.sort_unstable();
        cleared.stayed.sort_unstable();
        self.missing += cleared.missing;
        let Some(mut collected) = cleared.collected else {
            // Each of them may be gone or somewhere else now. Nobody knows, so none is called alive.
            self.missing += self.addresses.len() as u64;
            self.addresses.clear();
            return;
        };
        collected.sort_unstable();
        let (mut now, mut moves, mut gone, mut missing) = (BTreeSet::new(), 0, 0, 0);
        for &address in &self.addresses {
            let inside = |ranges: &[(u64, u64)]| {
                let i = ranges.partition_point(|r| r.0 <= address);
                ranges[..i].last().is_some_and(|r| address - r.0 < r.1)
            };
            let i = cleared.moved.partition_point(|m| m.0 <= address);
            match cleared.moved[..i].last().filter(|m| address - m.0 < m.1) {
                _ if !inside(&collected) => {
                    now.insert(address);
                }
                Some(&(from, _, to)) => {
                    now.insert(to + (address - from));
                    moves += 1;
                }
                None if inside(&cleared.stayed) => {
                    now.insert(address);
                }
                // It may have moved or stayed in a range that had no room.
                None if cleared.missing > 0 => missing += 1,
                None => gone += 1,
            }
        }
        self.addresses = now;
        self.moves += moves;
        self.gone += gone;
        self.missing += missing;
    }

    /// The sums.
    pub fn sum(&self) -> FollowedSum {
        FollowedSum {
            made: self.seen,
            alive: self.addresses.len() as u64,
            moves: self.moves,
            gone: self.gone,
            missing: self.missing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: Class = class(1);
    const ARRAY: Class = class(2);
    const ITEM: Class = class(3);
    const LOST: Class = class(4);

    const fn class(n: u32) -> Class {
        Class::Known(crate::who::ClassNumber::new(n).unwrap())
    }
    fn size(bytes: u32) -> Size {
        NonZeroU32::new(bytes)
    }
    /// What holds them in a picture that .NET took.
    fn holders(mut p: Picture, wanted: &[Class]) -> Vec<Holding<Chain>> {
        let summary = p.summary(0, &BTreeSet::new());
        p.holders(&summary, wanted)
    }
    fn at(bytes: usize) -> Place {
        Place::at(bytes)
    }

    /// A list holds an array, the array two items; the items point back at the list, and one reference leads nowhere.
    fn picture() -> Picture {
        let mut p = Picture::new(true);
        p.object(10, LIST, size(32), [(20, at(8))].into_iter());
        p.object(20, ARRAY, size(40), [(30, at(16)), (31, at(24)), (999, at(32))].into_iter());
        p.object(30, ITEM, size(24), [(10, at(8))].into_iter());
        p.object(31, ITEM, size(24), [(10, at(8))].into_iter());
        p.object(40, LOST, size(100), [].into_iter());
        p.root(10, RootKind::Handle, 0);
        p.root(0, RootKind::Stack, 0);
        p
    }

    #[test]
    fn sums_by_type_the_largest_first() {
        let s = picture().summary(0, &BTreeSet::new());
        let line = |class, objects, bytes| Alive { class, objects, bytes };
        assert_eq!(
            s.types,
            [line(LOST, 1, 100), line(ITEM, 2, 48), line(ARRAY, 1, 40), line(LIST, 1, 32)]
        );
        assert_eq!((s.types_in_all, s.objects, s.bytes, s.roots, s.missing), (4, 5, 220, 1, 0));
        assert_eq!(Picture::default().summary(0, &BTreeSet::new()), Summary::default());
    }

    #[test]
    fn what_holds_an_object() {
        let chains = holders(picture(), &[ITEM, LOST, LIST]);
        let link = |class, bytes, place| Link {
            class,
            bytes: size(bytes),
            place,
        };
        assert_eq!(
            chains,
            [
                Holding::Chain(Chain {
                    root: RootKind::Handle,
                    links: vec![link(LIST, 32, at(8)), link(ARRAY, 40, at(16)), link(ITEM, 24, Place::Unknown)],
                    left_out: 0
                }),
                Holding::Unknown,
                Holding::Chain(Chain {
                    root: RootKind::Handle,
                    links: vec![link(LIST, 32, Place::Unknown)],
                    left_out: 0
                }),
            ]
        );
    }

    #[test]
    fn a_very_long_chain_keeps_both_ends() {
        let mut p = Picture::new(false);
        let long = limits::CHAIN as u64 + 50;
        for i in 0..long {
            p.object(
                i + 1,
                if i + 1 == long { ITEM } else { LIST },
                size(i as u32),
                [(i + 2, at(0))].into_iter(),
            );
        }
        p.root(1, RootKind::Stack, 0);
        let Holding::Chain(chain) = holders(p, &[ITEM]).remove(0) else {
            panic!("a root leads to it")
        };
        assert_eq!((chain.links.len(), chain.left_out), (limits::CHAIN, 50));
        assert_eq!(
            (chain.links[0].bytes, chain.links[limits::CHAIN - 1].bytes),
            (None, size(long as u32 - 1)),
            "the first has no known size"
        );
    }

    #[test]
    fn growth_between_pictures() {
        let with = |objects: u64, types_in_all| Summary {
            types: (objects > 0)
                .then_some(Alive {
                    class: ITEM,
                    objects,
                    bytes: 1,
                })
                .into_iter()
                .collect(),
            types_in_all,
            ..Summary::default()
        };
        let pictures = [with(5, 1), with(8, 1), with(0, 0), with(0, 3000), with(4, 1), with(5, 1)];
        let expected = [Some(3), Some(-8), None, None, Some(1)];
        assert_eq!(growth(&pictures, Some(ITEM), 9), expected, "a cut list is not an empty one");
        assert_eq!(growth(&pictures, Some(ITEM), 1), [Some(1)]);
        assert_eq!(
            growth(&pictures[2..], None, 9),
            [None, None, Some(0)],
            "none in a whole list, not known in a cut one"
        );
        assert!(growth(&pictures[..1], Some(ITEM), 5).is_empty() && growth(&[], Some(ITEM), 5).is_empty());
    }

    #[test]
    fn objects_are_found_again_after_a_collection() {
        let mut f = Followed::default();
        for address in [100, 108, 200, 300, 900] {
            f.made(address);
        }
        f.after(Cleared {
            collected: Some(vec![(100, 400)]),
            moved: vec![(200, 8, 50), (96, 8, 400)],
            stayed: vec![(108, 8)],
            missing: 0,
        });
        // 100 moved to 404, 108 stayed, 200 moved to 50, 300 is gone, 900 wasn't looked at.
        assert_eq!(f.addresses, BTreeSet::from([50, 108, 404, 900]));
        let sum = FollowedSum {
            made: 5,
            alive: 4,
            moves: 2,
            gone: 1,
            missing: 0,
        };
        assert_eq!(f.sum(), sum);
        // Nothing was collected: nothing changes.
        f.after(Cleared::begins(Some(Vec::new())));
        assert_eq!(f.sum(), sum);
        // .NET doesn't say what it collected: none of the four is called alive.
        f.after(Cleared::begins(None));
        let after = FollowedSum {
            alive: 0,
            missing: 4,
            ..sum
        };
        assert_eq!(f.sum(), after);
    }

    #[test]
    fn a_range_whose_length_did_not_fit_is_missing() {
        let mut c = Cleared::begins(Some(Vec::new()));
        c.moves(1, u32::MAX, 9);
        c.stays(1, u32::MAX);
        c.moves(1, 8, 9);
        assert_eq!((c.moved, c.stayed, c.missing), (vec![(1, 8, 9)], vec![], 2));
    }

    /// .NET lists weak handles among the roots, and a weak one is always the shortest way.
    #[test]
    fn a_weak_root_holds_nothing() {
        let mut p = picture();
        p.root(30, RootKind::Handle, 2);
        p.root(40, RootKind::Handle, 2);
        assert_eq!(p.summary(0, &BTreeSet::new()).roots, 1);
        assert_eq!(holders(p, &[ITEM, LOST]), holders(picture(), &[ITEM, LOST]));
        assert!(holds(0) && holds(1) && holds(4) && holds(8) && !holds(2) && !holds(3));
    }

    #[test]
    fn a_root_may_point_into_an_object() {
        let mut p = Picture::new(false);
        p.object(100, LIST, size(32), [].into_iter());
        p.object(200, ITEM, size(32), [].into_iter());
        p.root(132, RootKind::Stack, 4);
        p.root(216, RootKind::Stack, 4);
        let found = holders(p, &[LIST, ITEM, LOST]);
        assert!(
            matches!(found[..], [Holding::Unknown, Holding::Chain(_), Holding::NoneAlive]),
            "behind the first, inside the second, and no third: {found:?}"
        );
    }

    /// What has no room is counted, whether the limit or the memory ends first.
    #[test]
    fn kept_and_missing_are_everything_together() {
        let room = Room {
            objects: 2,
            references: 3,
            roots: 1,
        };
        let mut p = Picture::new(true).with_room(room);
        for address in 1..=5 {
            p.object(address, LIST, size(1), [(1, at(8)), (2, at(16))].into_iter());
            p.root(address, RootKind::Stack, 0);
        }
        // Three objects, one reference of the second one, and four roots.
        assert_eq!((p.objects.len(), p.references.len(), p.places.len(), p.roots.len()), (2, 3, 3, 1));
        assert_eq!(p.summary(0, &BTreeSet::new()).missing, 3 + 1 + 4);
        assert_eq!(holders(p, &[ITEM]), [Holding::Unknown], "it may be among the missing ones");
        let mut full: Vec<u64> = Vec::new();
        assert!(
            full.try_reserve(usize::MAX / 16).is_err() && fits(&mut full, 1),
            "a refused request leaves the list as it was"
        );
    }

    /// "None" is said only by a picture that holds everything.
    #[test]
    fn a_picture_that_is_not_whole_never_says_none() {
        let named = BTreeSet::new();
        let refused = Picture::default().summary(-1, &named);
        let good = picture().summary(0, &named);
        let mut p = picture();
        p.object(50, Class::Unknown, size(24), [].into_iter());
        let unnamed = p.summary(0, &named);
        let whole = [&good, &refused, &unnamed].map(Summary::whole);
        assert_eq!((whole, unnamed.of_unknown_type), ([true, false, false], 1));
        // The two items have a number, and .NET didn't say what it stands for.
        let Class::Known(item) = ITEM else { panic!("it has a number") };
        let without_name = picture().summary(0, &BTreeSet::from([item]));
        assert_eq!(
            (
                without_name.of_unknown_type,
                without_name.alive(None),
                without_name.alive(Some(ITEM))
            ),
            (2, None, Some(2))
        );
        // A type without a name in the results, and one that has a line.
        assert_eq!([&good, &refused, &unnamed].map(|s| s.alive(None)), [Some(0), None, None]);
        assert_eq!([&good, &refused, &unnamed].map(|s| s.alive(Some(ITEM))), [Some(2), None, Some(2)]);
        let steps = growth(&[good.clone(), refused.clone(), good.clone(), good], Some(ITEM), 9);
        assert_eq!(steps, [None, None, Some(0)], "a refused picture is no fall to 0");
        let other = class(9);
        assert_eq!(holders(p, &[other]), [Holding::Unknown], "one of the unknown ones may be it");
        assert_eq!(holders(picture(), &[other]), [Holding::NoneAlive]);
        assert_eq!(Picture::default().holders(&refused, &[other]), [Holding::Unknown]);
    }

    #[test]
    fn what_may_be_in_a_lost_range_is_not_called_gone() {
        let mut f = Followed::default();
        f.made(100);
        f.made(900);
        let mut c = Cleared::begins(Some(vec![(0, 500)]));
        c.stays(96, u32::MAX);
        f.after(c);
        let sum = f.sum();
        assert_eq!(
            (sum.alive, sum.gone, sum.missing),
            (1, 0, 2),
            "the range, and the object that it may have held"
        );
    }

    #[test]
    fn kinds_of_roots() {
        let kinds = [0, 1, 2, 3, 99].map(RootKind::of);
        use RootKind::*;
        assert_eq!(kinds, [Other, Stack, Finalizer, Handle, Other]);
    }
}
