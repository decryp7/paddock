//! What is alive: a picture of all objects, how types grow from one picture to the next, what holds an object, and objects that .NET moved.

use crate::limits;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

/// A type, as a number that the caller knows.
pub type Class = u32;

/// One object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Object {
    address: u64,
    class: Class,
    bytes: u32,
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

/// All objects of one moment, while .NET lists them.
#[derive(Debug, Default)]
pub struct Picture {
    objects: Vec<Object>,
    references: Vec<u64>,
    /// For each reference, where in its object it stands; [`NO_PLACE`] when that isn't known. Empty when nobody asked for holders.
    places: Vec<u32>,
    roots: Vec<(u64, RootKind)>,
    with_places: bool,
    missing: u64,
}

/// The place of a reference that isn't known.
pub const NO_PLACE: u32 = u32::MAX;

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
}

/// One object of a chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Link {
    /// Its type.
    pub class: Class,
    /// Its size.
    pub bytes: u32,
    /// Where in it the reference to the next one stands, or [`NO_PLACE`].
    pub place: u32,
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

    /// Whether places are wanted.
    pub fn with_places(&self) -> bool {
        self.with_places
    }

    /// An object with its references and, when wanted, their places.
    pub fn object(&mut self, address: u64, class: Class, bytes: u32, references: impl ExactSizeIterator<Item = (u64, u32)>) {
        let first = self.references.len();
        if self.objects.len() >= limits::OBJECTS {
            self.missing += 1;
            return;
        }
        let asked = references.len();
        let room = limits::REFERENCES - first.min(limits::REFERENCES);
        for (to, place) in references.take(room) {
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

    /// Something that keeps an object alive.
    pub fn root(&mut self, address: u64, kind: RootKind) {
        if self.roots.len() >= limits::ROOTS {
            self.missing += 1;
        } else if address != 0 {
            self.roots.push((address, kind));
        }
    }

    /// The picture's sums.
    pub fn summary(&self) -> Summary {
        let mut by_class: BTreeMap<Class, Alive> = BTreeMap::new();
        for o in &self.objects {
            let alive = by_class.entry(o.class).or_insert(Alive {
                class: o.class,
                objects: 0,
                bytes: 0,
            });
            alive.objects += 1;
            alive.bytes += u64::from(o.bytes);
        }
        let types_in_all = by_class.len() as u64;
        let mut types: Vec<Alive> = by_class.into_values().collect();
        types.sort_by_key(|t| (std::cmp::Reverse(t.bytes), t.class));
        types.truncate(limits::PICTURE_TYPES);
        Summary {
            types,
            types_in_all,
            objects: self.objects.len() as u64,
            bytes: self.objects.iter().map(|o| u64::from(o.bytes)).sum(),
            roots: self.roots.len() as u64,
            missing: self.missing,
        }
    }

    /// For each wanted type the shortest chain from a root to one of its objects. `None`: no root leads to one.
    pub fn holders(&self, wanted: &[Class]) -> Vec<Option<Chain>> {
        let index: HashMap<u64, u32> = self.objects.iter().zip(0u32..).map(|(o, i)| (o.address, i)).collect();
        // How each object was reached: from a root, or from an object at a place.
        let mut reached: Vec<Option<Step>> = vec![None; self.objects.len()];
        let mut open = VecDeque::new();
        for &(address, kind) in &self.roots {
            reach(&index, &mut reached, &mut open, address, Step::Root(kind));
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
                let place = self.places.get(k).copied().unwrap_or(NO_PLACE);
                if let Some(&to) = self.references.get(k) {
                    reach(&index, &mut reached, &mut open, to, Step::From(i, place));
                }
            }
        }
        found.into_iter().map(|f| self.chain(&reached, f?)).collect()
    }

    fn chain(&self, reached: &[Option<Step>], to: u32) -> Option<Chain> {
        let (mut links, mut left_out, mut at, mut place) = (VecDeque::new(), 0, to, NO_PLACE);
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
    From(u32, u32),
}

fn reach(index: &HashMap<u64, u32>, reached: &mut [Option<Step>], open: &mut VecDeque<u32>, address: u64, how: Step) {
    if let Some(&i) = index.get(&address) {
        if let Some(slot @ None) = reached.get_mut(i as usize) {
            *slot = Some(how);
            open.push_back(i);
        }
    }
}

/// How many objects of a type came from one picture to the next, for the last `rounds` steps. A type that a cut picture doesn't list is `None`:
/// it may have been there.
pub fn growth(pictures: &[Summary], class: Class, rounds: usize) -> Vec<Option<i64>> {
    let count = |p: &Summary| match p.types.iter().find(|t| t.class == class) {
        Some(t) => i64::try_from(t.objects).ok(),
        None if p.types.len() as u64 == p.types_in_all && p.missing == 0 => Some(0),
        None => None,
    };
    let counts: Vec<Option<i64>> = pictures.iter().map(count).collect();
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
    /// The memory that was collected.
    pub collected: Vec<(u64, u64)>,
    /// Where live objects were, how long the range is, and where it went.
    pub moved: Vec<(u64, u64, u64)>,
    /// Ranges of live objects that stayed.
    pub stayed: Vec<(u64, u64)>,
    /// Ranges that had no room.
    pub missing: u64,
}

impl Cleared {
    /// Takes down a range that moved.
    pub fn moves(&mut self, from: u64, length: u64, to: u64) {
        if self.moved.len() < limits::RANGES {
            self.moved.push((from, length, to));
        } else {
            self.missing += 1;
        }
    }

    /// Takes down a range that stayed.
    pub fn stays(&mut self, start: u64, length: u64) {
        if self.stayed.len() < limits::RANGES {
            self.stayed.push((start, length));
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
    /// Not followed, because there were too many. Not 0: the other numbers are too low.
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
        cleared.collected.sort_unstable();
        self.missing += cleared.missing;
        let (mut now, mut moves, mut gone) = (BTreeSet::new(), 0, 0);
        for &address in &self.addresses {
            let inside = |ranges: &[(u64, u64)]| {
                let i = ranges.partition_point(|r| r.0 <= address);
                ranges[..i].last().is_some_and(|r| address - r.0 < r.1)
            };
            let i = cleared.moved.partition_point(|m| m.0 <= address);
            match cleared.moved[..i].last().filter(|m| address - m.0 < m.1) {
                _ if !inside(&cleared.collected) => {
                    now.insert(address);
                }
                Some(&(from, _, to)) => {
                    now.insert(to + (address - from));
                    moves += 1;
                }
                None if inside(&cleared.stayed) => {
                    now.insert(address);
                }
                None => gone += 1,
            }
        }
        self.addresses = now;
        self.moves += moves;
        self.gone += gone;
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

    const LIST: Class = 1;
    const ARRAY: Class = 2;
    const ITEM: Class = 3;
    const LOST: Class = 4;

    /// A list holds an array, the array two items; the items point back at the list, and one reference leads nowhere.
    fn picture() -> Picture {
        let mut p = Picture::new(true);
        p.object(10, LIST, 32, [(20, 8)].into_iter());
        p.object(20, ARRAY, 40, [(30, 16), (31, 24), (999, 32)].into_iter());
        p.object(30, ITEM, 24, [(10, 8)].into_iter());
        p.object(31, ITEM, 24, [(10, 8)].into_iter());
        p.object(40, LOST, 100, [].into_iter());
        p.root(10, RootKind::Handle);
        p.root(0, RootKind::Stack);
        p
    }

    #[test]
    fn sums_by_type_the_largest_first() {
        let s = picture().summary();
        let line = |class, objects, bytes| Alive { class, objects, bytes };
        assert_eq!(
            s.types,
            [line(LOST, 1, 100), line(ITEM, 2, 48), line(ARRAY, 1, 40), line(LIST, 1, 32)]
        );
        assert_eq!((s.types_in_all, s.objects, s.bytes, s.roots, s.missing), (4, 5, 220, 1, 0));
        assert_eq!(Picture::default().summary(), Summary::default());
    }

    #[test]
    fn what_holds_an_object() {
        let chains = picture().holders(&[ITEM, LOST, LIST]);
        let link = |class, bytes, place| Link { class, bytes, place };
        assert_eq!(
            chains,
            [
                Some(Chain {
                    root: RootKind::Handle,
                    links: vec![link(LIST, 32, 8), link(ARRAY, 40, 16), link(ITEM, 24, NO_PLACE)],
                    left_out: 0
                }),
                None,
                Some(Chain {
                    root: RootKind::Handle,
                    links: vec![link(LIST, 32, NO_PLACE)],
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
            p.object(i + 1, if i + 1 == long { ITEM } else { LIST }, i as u32, [(i + 2, 0)].into_iter());
        }
        p.root(1, RootKind::Stack);
        let chain = p.holders(&[ITEM]).remove(0).unwrap();
        assert_eq!((chain.links.len(), chain.left_out), (limits::CHAIN, 50));
        assert_eq!((chain.links[0].bytes, chain.links[limits::CHAIN - 1].bytes), (0, long as u32 - 1));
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
        assert_eq!(growth(&pictures, ITEM, 9), expected, "a cut list is not an empty one");
        assert_eq!(growth(&pictures, ITEM, 1), [Some(1)]);
        assert!(growth(&pictures[..1], ITEM, 5).is_empty() && growth(&[], ITEM, 5).is_empty());
    }

    #[test]
    fn objects_are_found_again_after_a_collection() {
        let mut f = Followed::default();
        for address in [100, 108, 200, 300, 900] {
            f.made(address);
        }
        f.after(Cleared {
            collected: vec![(100, 400)],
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
        f.after(Cleared::default());
        assert_eq!(f.sum(), sum);
    }

    #[test]
    fn kinds_of_roots() {
        let kinds = [0, 1, 2, 3, 99].map(RootKind::of);
        use RootKind::*;
        assert_eq!(kinds, [Other, Stack, Finalizer, Handle, Other]);
    }
}
