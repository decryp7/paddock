//! New objects, collections and pictures. The sums are made by the pure [`heap`](crate::heap).

use super::calls::with_thread;
use super::com::{Hr, Info, Object, S_OK};
use super::guard;
use super::shared::{lock, Shared, SHARED};
use crate::heap::{Cleared, Followed, Link, Picture, RootKind, NO_PLACE};
use crate::limits;
use crate::report::{Collection, NamedChain, PictureRecord, Record};
use crate::request::Request;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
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
            let known = match t.remembered(id) {
                Some((known, Some(class), bytes)) if *known == id => Some((*class, *bytes)),
                _ => None,
            };
            let Some((class, bytes)) = known.or_else(|| Some((shared.class(id)?, 0))) else {
                t.recorder.counts().allocation_lost();
                return false;
            };
            let bytes = match bytes {
                0 => shared.info.object_bytes(object).unwrap_or(0),
                bytes => bytes,
            };
            if known.is_none() {
                if let Some(place) = t.remembered(id) {
                    *place = (id, Some(class), if class.sizes_differ { 0 } else { bytes });
                }
            }
            if shared.settings.memory.allocations {
                t.recorder.allocated(class.number, u64::from(bytes));
            }
            class.followed
        });
        if seen == Some(true) {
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
            if let Some(last) = lock(&shared.memory.collections).last_mut().filter(|c| c.pause == 0) {
                last.pause = pause;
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
            let ranges = shared.info.ranges().unwrap_or_default();
            let mut cleared = lock(&shared.memory.cleared);
            *cleared = Cleared::default();
            cleared.collected = ranges
                .iter()
                .filter(|r| generations.checked_shr(r.generation).unwrap_or(0) & 1 != 0)
                .map(|r| (r.start as u64, r.length as u64))
                .collect();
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
            cleared.moves(*from as u64, u64::from(*length), *to as u64);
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
            cleared.stays(*start as u64, u64::from(*length));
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
        for r in shared.info.ranges().unwrap_or_default() {
            let generation = r.generation as usize;
            if let (Some(size), Some(reserved)) = (collection.sizes.get_mut(generation), collection.reserved.get_mut(generation)) {
                *size += r.length as u64;
                *reserved += r.reserved as u64;
            }
        }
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
        let class = shared.class(id).map_or(u32::MAX, |c| c.number);
        let bytes = shared.info.object_bytes(object).unwrap_or(0);
        // SAFETY: .NET hands over `count` references.
        let to = unsafe { slice::<usize>(to, count as u32 as usize) };
        // .NET doesn't say where in the object a reference stands. So we look for it, behind the first word, which names the type.
        let words = if with_places && (bytes as usize) <= SEARCHED {
            bytes as usize / WORD
        } else {
            0
        };
        let place = |reference: usize| {
            // One word of the size stands in front of the object.
            (1..words.saturating_sub(1))
                // SAFETY: the place lies inside the object, and the program stands still.
                .find(|w| unsafe { ((object + w * WORD) as *const usize).read_volatile() } == reference)
                .map_or(NO_PLACE, |w| (w * WORD) as u32)
        };
        let found: Vec<(u64, u32)> = to
            .iter()
            .map(|&r| (r as u64, if words > 0 { place(r) } else { NO_PLACE }))
            .collect();
        if let Some(picture) = lock(&shared.memory.picture).as_mut() {
            picture.object(object as u64, class, bytes, found.into_iter());
        }
        S_OK
    })
}

/// What keeps objects alive, while a picture is taken (`RootReferences2`).
pub unsafe extern "system" fn roots(_: Object, count: usize, objects: usize, kinds: usize, _flags: usize, _ids: usize) -> Hr {
    guard(S_OK, || {
        let Some(shared) = SHARED.get() else { return S_OK };
        if let Some(picture) = lock(&shared.memory.picture).as_mut() {
            let count = count as u32 as usize;
            // SAFETY: .NET hands over lists of `count` values.
            let (objects, kinds) = unsafe { (slice::<usize>(objects, count), slice::<u32>(kinds, count)) };
            for (object, kind) in objects.iter().zip(kinds) {
                picture.root(*object as u64, RootKind::of(*kind));
            }
        }
        S_OK
    })
}

/// Takes a picture: collects everything, and .NET lists what is alive. Only our own thread may call it.
pub fn take_picture(shared: &Shared, request: &Request) -> Vec<Record> {
    *lock(&shared.memory.picture) = Some(Picture::new(!request.types.is_empty()));
    let answer = shared.info.collect();
    let picture = lock(&shared.memory.picture).take().unwrap_or_default();
    let mut summary = picture.summary();
    let types = std::mem::take(&mut summary.types);
    // A copy, because .NET is asked below and no lock may be held then.
    let names: Vec<(String, usize)> = lock(&shared.classes).names.clone();
    let mut records = vec![Record::Picture(PictureRecord {
        label: request.label.clone(),
        taken: shared.now(),
        answer,
        summary,
        followed: lock(&shared.memory.followed).sum(),
    })];
    records.extend(types.into_iter().map(Record::Alive));
    // Two types may have one name, when two files hold it. Each is looked for.
    let wanted: Vec<(usize, u32)> = request
        .types
        .iter()
        .enumerate()
        .flat_map(|(i, t)| {
            names
                .iter()
                .zip(0..)
                .filter(move |((n, _), _)| n == t)
                .map(move |(_, class)| (i, class))
        })
        .collect();
    let chains = picture.holders(&wanted.iter().map(|w| w.1).collect::<Vec<_>>());
    for (i, name) in request.types.iter().enumerate() {
        let chain = wanted
            .iter()
            .zip(&chains)
            .find_map(|((of, _), chain)| chain.as_ref().filter(|_| *of == i));
        records.push(Record::Holder {
            name: name.clone(),
            chain: chain.map(|c| NamedChain::of(c, |link| named(shared.info, &names, link))),
        });
    }
    records
}

/// The names of a link: its type, and the field or the place in the list that holds the next one.
fn named(info: Info, names: &[(String, usize)], link: &Link) -> (String, String) {
    let Some((name, id)) = names.get(link.class as usize) else {
        return ("?".to_string(), String::new());
    };
    let field = if link.place == NO_PLACE {
        String::new()
    } else if name.ends_with(']') {
        // Before the first entry stand the type and the length, a word each.
        format!("[{}]", (link.place as usize / WORD).saturating_sub(2))
    } else {
        super::metadata::field_name(info, *id, link.place).unwrap_or_default()
    };
    (name.clone(), field)
}
