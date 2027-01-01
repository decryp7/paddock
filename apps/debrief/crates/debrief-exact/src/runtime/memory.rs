//! New objects, collections and pictures. The sums are made by the pure [`heap`](crate::heap).

use super::calls::with_thread;
use super::com::{Hr, Object, Range, S_OK};
use super::guard;
use super::shared::{lock, Shared, SHARED};
use crate::heap::{adds, Cleared, Followed, Holding, Link, Picture, RootKind};
use crate::limits;
use crate::names::Name;
use crate::report::{After, Collection, NamedChain, PictureRecord, Record};
use crate::request::Request;
use crate::who::{self, ClassNumber, Place};
use std::sync::atomic::{
    AtomicU64,
    Ordering::{Acquire, Relaxed},
};
use std::sync::Mutex;

const WORD: usize = size_of::<usize>();
/// Objects above this size don't get the places of their references: looking for them would take too long.
const SEARCHED: usize = 4096;
/// .NET stops the program for a collection (`COR_PRF_SUSPEND_FOR_GC`).
const FOR_COLLECTION: u32 = 1;

#[derive(Debug, Default)]
pub struct Memory {
    pub collections: Mutex<Vec<Collection>>,
    pub not_listed: AtomicU64,
    /// The collection that runs now.
    current: Mutex<Collection>,
    /// When the program was stopped for one.
    stopped: Mutex<Option<u64>>,
    picture: Mutex<Option<Picture>>,
    pub followed: Mutex<Followed>,
    cleared: Mutex<Cleared>,
}

/// A list that .NET hands over for the time of the call.
///
/// # Safety
/// `address` points at `count` values of `T`, or `count` is 0.
unsafe fn slice<'a, T>(address: usize, count: usize) -> &'a [T] {
    if count == 0 || address == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(address as *const T, count) }
    }
}

/// A new object (`ObjectAllocated`).
pub unsafe extern "system" fn allocated(_: Object, object: usize, id: usize) -> Hr {
    guard(S_OK, || {
        let Some(shared) = SHARED.get() else { return S_OK };
        #[cfg(feature = "red-proof")]
        if shared.has(crate::settings::Fault::Allocations) {
            return S_OK;
        }
        let seen = with_thread(shared, |t| {
            t.forget_after(shared.unloaded.load(Acquire));
            let known = match t.remembered(id) {
                Some((known, Some(class), bytes)) if *known == id => Some((*class, *bytes)),
                _ => None,
            };
            let asked = known.or_else(|| Some((shared.class(id)?, None)));
            let bytes = match asked {
                Some((_, Some(bytes))) => Some(bytes),
                _ => shared.bytes(object),
            };
            let Some((class, _)) = asked else {
                if shared.settings.memory.allocations {
                    t.recorder.allocated(who::Class::Unknown, adds(bytes));
                }
                return false;
            };
            if known.is_none() {
                if let Some(place) = t.remembered(id) {
                    *place = (id, Some(class), if class.sizes_differ { None } else { bytes });
                }
            }
            if shared.settings.memory.allocations {
                t.recorder.allocated(who::Class::Known(class.number), adds(bytes));
            }
            class.followed
        });
        let followed = seen.unwrap_or_else(|| {
            // This thread has no table. Its objects are missing in the sums, and the results say how many; following them needs no table.
            if shared.settings.memory.allocations {
                shared.objects_without_table.fetch_add(1, Relaxed);
            }
            shared.settings.follow.is_some() && shared.class(id).is_some_and(|c| c.followed)
        });
        if followed {
            lock(&shared.memory.followed).made(object as u64);
        }
        S_OK
    })
}

/// The program is being stopped (`RuntimeSuspendStarted`).
pub unsafe extern "system" fn stops(_: Object, why: usize) -> Hr {
    guard(S_OK, || {
        if let Some(shared) = SHARED.get() {
            *lock(&shared.memory.stopped) = (why as u32 == FOR_COLLECTION).then(|| shared.now());
        }
        S_OK
    })
}

/// The program runs again (`RuntimeResumeFinished`).
pub unsafe extern "system" fn runs_again(_: Object) -> Hr {
    guard(S_OK, || {
        let Some(shared) = SHARED.get() else { return S_OK };
        if let Some(since) = lock(&shared.memory.stopped).take() {
            let pause = shared.now().saturating_sub(since);
            if let Some(last) = lock(&shared.memory.collections).last_mut().filter(|c| c.pause.is_none()) {
                last.pause = Some(pause);
            }
        }
        S_OK
    })
}

/// A collection begins (`GarbageCollectionStarted`).
pub unsafe extern "system" fn collection_begins(_: Object, count: usize, collected: usize, reason: usize) -> Hr {
    guard(S_OK, || {
        let Some(shared) = SHARED.get() else { return S_OK };
        // SAFETY: .NET hands over `count` answers, one for each generation.
        let collected = unsafe { slice::<i32>(collected, (count as i32).max(0) as usize) };
        let generations = collected
            .iter()
            .take(32)
            .enumerate()
            .fold(0, |all, (i, yes)| all | (u32::from(*yes != 0) << i));
        {
            let mut current = lock(&shared.memory.current);
            *current = Collection {
                number: current.number + 1,
                reason: reason as u32,
                generations,
                start: shared.now(),
                ..Collection::default()
            };
        }
        if shared.settings.follow.is_some() {
            let of_these = |r: &Range| generations.checked_shr(r.generation).unwrap_or(0) & 1 != 0;
            let collected = shared.info.ranges().map(|ranges| {
                let ranges = ranges.iter().filter(|r| of_these(r));
                ranges.map(|r| (r.start as u64, r.length as u64)).collect()
            });
            *lock(&shared.memory.cleared) = Cleared::begins(collected);
        }
        S_OK
    })
}

/// Live objects that .NET moved (`MovedReferences`).
pub unsafe extern "system" fn moved(_: Object, count: usize, from: usize, to: usize, lengths: usize) -> Hr {
    guard(S_OK, || {
        let Some(shared) = SHARED.get().filter(|s| s.settings.follow.is_some()) else {
            return S_OK;
        };
        let count = count as u32 as usize;
        // SAFETY: .NET hands over three lists of `count` values.
        let (from, to, lengths) = unsafe { (slice::<usize>(from, count), slice::<usize>(to, count), slice::<u32>(lengths, count)) };
        let mut cleared = lock(&shared.memory.cleared);
        for ((from, to), length) in from.iter().zip(to).zip(lengths) {
            cleared.moves(*from as u64, *length, *to as u64);
        }
        S_OK
    })
}

/// Live objects that stayed (`SurvivingReferences`).
pub unsafe extern "system" fn stayed(_: Object, count: usize, starts: usize, lengths: usize) -> Hr {
    guard(S_OK, || {
        let Some(shared) = SHARED.get().filter(|s| s.settings.follow.is_some()) else {
            return S_OK;
        };
        let count = count as u32 as usize;
        // SAFETY: .NET hands over two lists of `count` values.
        let (starts, lengths) = unsafe { (slice::<usize>(starts, count), slice::<u32>(lengths, count)) };
        let mut cleared = lock(&shared.memory.cleared);
        for (start, length) in starts.iter().zip(lengths) {
            cleared.stays(*start as u64, *length);
        }
        S_OK
    })
}

/// A collection ends (`GarbageCollectionFinished`).
pub unsafe extern "system" fn collection_ends(_: Object) -> Hr {
    guard(S_OK, || {
        let Some(shared) = SHARED.get() else { return S_OK };
        let end = shared.now();
        let mut collection = *lock(&shared.memory.current);
        collection.took = end.saturating_sub(collection.start);
        collection.after = shared.info.ranges().map(|ranges| {
            let mut after = After::default();
            for r in ranges {
                let generation = r.generation as usize;
                if let (Some(size), Some(reserved)) = (after.sizes.get_mut(generation), after.reserved.get_mut(generation)) {
                    *size += r.length as u64;
                    *reserved += r.reserved as u64;
                }
            }
            after
        });
        if shared.settings.memory.collections {
            let mut all = lock(&shared.memory.collections);
            if all.len() < limits::COLLECTIONS {
                all.push(collection);
            } else {
                shared.memory.not_listed.fetch_add(1, Relaxed);
            }
        }
        if shared.settings.follow.is_some() {
            let cleared = std::mem::take(&mut *lock(&shared.memory.cleared));
            #[cfg(feature = "red-proof")]
            if shared.has(crate::settings::Fault::Moves) {
                return S_OK;
            }
            lock(&shared.memory.followed).after(cleared);
        }
        S_OK
    })
}

/// A live object with its references, while a picture is taken (`ObjectReferences`).
pub unsafe extern "system" fn references(_: Object, object: usize, id: usize, count: usize, to: usize) -> Hr {
    guard(S_OK, || {
        let Some(shared) = SHARED.get() else { return S_OK };
        let Some(with_places) = lock(&shared.memory.picture).as_ref().map(Picture::with_places) else {
            return S_OK;
        };
        let class = shared.class_of(id);
        let bytes = shared.bytes(object);
        // SAFETY: .NET hands over `count` references.
        let to = unsafe { slice::<usize>(to, count as u32 as usize) };
        // .NET doesn't say where in the object a reference stands. So we look for it, behind the first word, which names the type.
        let words = bytes
            .map(|n| n.get() as usize)
            .filter(|n| with_places && *n <= SEARCHED)
            .map_or(0, |n| n / WORD);
        let place = |reference: usize| {
            // One word of the size stands in front of the object.
            (1..words.saturating_sub(1))
                // SAFETY: the place lies inside the object, and the program stands still.
                .find(|w| unsafe { ((object + w * WORD) as *const usize).read_volatile() } == reference)
                .map_or(Place::Unknown, |w| Place::at(w * WORD))
        };
        // One after the other into the picture, which has a limit. A list of its own could be larger than the memory that is left.
        let found = to.iter().map(|&r| (r as u64, if words > 0 { place(r) } else { Place::Unknown }));
        if let Some(picture) = lock(&shared.memory.picture).as_mut() {
            picture.object(object as u64, class, bytes, found);
        }
        S_OK
    })
}

/// What keeps objects alive, while a picture is taken (`RootReferences2`).
pub unsafe extern "system" fn roots(_: Object, count: usize, objects: usize, kinds: usize, marks: usize, _ids: usize) -> Hr {
    guard(S_OK, || {
        let Some(shared) = SHARED.get() else { return S_OK };
        if let Some(picture) = lock(&shared.memory.picture).as_mut() {
            let count = count as u32 as usize;
            // SAFETY: .NET hands over lists of `count` values.
            let (objects, kinds, marks) = unsafe {
                (
                    slice::<usize>(objects, count),
                    slice::<u32>(kinds, count),
                    slice::<u32>(marks, count),
                )
            };
            for ((object, kind), marks) in objects.iter().zip(kinds).zip(marks) {
                picture.root(*object as u64, RootKind::of(*kind), *marks);
            }
        }
        S_OK
    })
}

/// Takes a picture: collects everything, and .NET lists what is alive. Only our own thread may call it.
pub fn take_picture(shared: &Shared, request: &Request) -> Vec<Record> {
    *lock(&shared.memory.picture) = Some(Picture::new(!request.types.is_empty()));
    let answer = shared.info.collect();
    let mut picture = lock(&shared.memory.picture).take().unwrap_or_default();
    // A copy, because .NET is asked below and no lock may be held then.
    let names: Vec<(Name, usize)> = lock(&shared.classes).names.clone();
    let unnamed = names.iter().zip(1..).filter(|((name, _), _)| !name.whole());
    let mut summary = picture.summary(answer, &unnamed.filter_map(|(_, n)| ClassNumber::new(n)).collect());
    let types = std::mem::take(&mut summary.types);
    let mut records = vec![Record::Picture(PictureRecord {
        label: request.label.clone(),
        taken: shared.now(),
        summary: summary.clone(),
        followed: lock(&shared.memory.followed).sum(),
    })];
    records.extend(types.into_iter().map(Record::Alive));
    // Two types may have one name, when two files hold it. Each is looked for.
    let wanted: Vec<(usize, who::Class)> = request
        .types
        .iter()
        .enumerate()
        .flat_map(|(i, t)| {
            names
                .iter()
                .zip(1..)
                .filter(move |((n, _), _)| n.is(t) == Some(true))
                .filter_map(move |(_, n)| Some((i, who::Class::Known(ClassNumber::new(n)?))))
        })
        .collect();
    let chains = picture.holders(&summary, &wanted.iter().map(|w| w.1).collect::<Vec<_>>());
    for (i, name) in request.types.iter().enumerate() {
        let mut of_this = wanted.iter().zip(&chains).filter(|((of, _), _)| *of == i).map(|(_, chain)| chain);
        let chain = of_this.clone().find_map(|found| match found {
            Holding::Chain(chain) => Some(chain),
            Holding::NoneAlive | Holding::Unknown => None,
        });
        let found = match chain {
            Some(chain) => Holding::Chain(NamedChain::of(chain, |link| named(shared, &names, link))),
            // A type that was never met has no entry here, so nothing in the list speaks against "none alive" but a picture that isn't whole.
            None if summary.whole() && of_this.all(|found| *found == Holding::NoneAlive) => Holding::NoneAlive,
            None => Holding::Unknown,
        };
        records.push(Record::Holder { name: name.clone(), found });
    }
    records
}

/// The names of a link: its type, and the field or the place in the list that holds the next one.
fn named(shared: &Shared, names: &[(Name, usize)], link: &Link) -> (Name, Option<String>) {
    let who::Class::Known(class) = link.class else {
        return (Name::Unknown, None);
    };
    let Some((name, id)) = names.get(class.place()) else {
        return (Name::Unknown, None);
    };
    let field = match link.place {
        Place::Unknown => None,
        // Before the first entry stand the type and the length, a word each.
        Place::At(bytes) if name.text().ends_with(']') => Some(format!("[{}]", (bytes.get() as usize / WORD).saturating_sub(2))),
        // Its module may be gone since the picture, and the number with it. That can still happen after this look, a moment before the question.
        Place::At(_) if !shared.still(class, *id) => None,
        Place::At(bytes) => super::metadata::field_name(shared.info, *id, bytes.get()),
    };
    (name.clone(), field)
}
