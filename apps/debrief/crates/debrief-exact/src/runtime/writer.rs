//! Our own thread. Each second it writes the results into a file and puts that in the place of the last one; on request it takes a picture of memory.
//!
//! So a program that is ended hard leaves the results of the last second. Our thread is no thread of .NET, and .NET never stops it.

use super::shared::{lock, Shared, SHARED};
use super::{clock, guard, memory, CAUGHT};
use crate::counts::{ThreadCounts, UNKNOWN_METHOD};
use crate::limits;
use crate::report::{self, End, MethodRecord, Record, Start};
use crate::request::{self, Request, RequestError};
use crate::settings::Calls;
use crate::small::SmallMethods;
use debrief_nettrace_writer::{system_time, TraceHeader};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How often we look for a request.
const LOOK: Duration = Duration::from_millis(25);
/// The shortest time between two files.
const PERIOD: Duration = Duration::from_secs(1);
/// Writing takes at most this part of the time.
const SHARE: u32 = 20;
/// How long the end of the program waits for a file that is being written.
const PATIENCE: Duration = Duration::from_secs(5);

/// No method has the number of the unknown one.
const _: () = assert!(UNKNOWN_METHOD > limits::METHODS);

/// Held while a file is written. `true`: the last one is written, and nothing follows.
static WRITING: Mutex<bool> = Mutex::new(false);
/// Files that could not be written or removed, and why the latest could not.
static FAILED: Mutex<(u64, String)> = Mutex::new((0, String::new()));

fn failed(why: &io::Error) {
    let mut all = lock(&FAILED);
    *all = (all.0 + 1, why.to_string());
}

/// Starts the thread.
pub fn start() -> io::Result<()> {
    std::thread::Builder::new()
        .name("debrief-exact".into())
        .spawn(run)
        .map(|_runs_until_the_program_ends| ())
}

fn run() {
    let Some(shared) = SHARED.get() else { return };
    let (mut last, mut pause) = (Instant::now(), PERIOD);
    loop {
        std::thread::sleep(LOOK);
        let asked = shared.settings.memory.pictures && guard(false, || answer(shared));
        if asked || last.elapsed() >= pause {
            let begun = Instant::now();
            guard((), || write(shared, false));
            if asked {
                // Only now is the picture where Debrief looks for it.
                remove(&beside(&shared.settings.out, request::SUFFIX));
            }
            last = Instant::now();
            pause = PERIOD.max(begun.elapsed() * SHARE);
        }
    }
}

/// The program ends in the ordinary way.
pub fn finish() {
    if let Some(shared) = SHARED.get() {
        write(shared, true);
    }
}

/// Writes down why nothing is counted, for Debrief to show.
pub fn refuse(out: &Path, why: &str) {
    // When this fails too, there is no file at all, and Debrief says that the library wasn't heard of.
    if let Err(why) = std::fs::write(beside(out, REFUSED), format!("{why}\n")) {
        failed(&why);
    }
}

/// What the reason's file is called: the results' file with this behind it.
pub const REFUSED: &str = ".refused";

fn beside(out: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(out);
    name.push(suffix);
    PathBuf::from(name)
}

fn remove(file: &Path) {
    // It stays when somebody has it open. Then the same picture is taken again a moment later, and Debrief sees two of one name.
    if let Err(why) = std::fs::remove_file(file) {
        failed(&why);
    }
}

/// Looks for a request and takes the picture. `true`: there was one.
fn answer(shared: &Shared) -> bool {
    let mut text = String::new();
    // No file means no request, and that is how it is nearly always.
    let Ok(file) = std::fs::File::open(beside(&shared.settings.out, request::SUFFIX)) else {
        return false;
    };
    if file.take(limits::REQUEST).read_to_string(&mut text).is_err() {
        return false;
    }
    let request = match request::read(&text) {
        Ok(request) => request,
        Err(RequestError::Unfinished) if text.len() < limits::REQUEST as usize => return false,
        // Nobody waits for ever: a request that can't be answered gives a picture of its own name, without holders.
        Err(why) => Request {
            label: why.to_string(),
            types: Vec::new(),
        },
    };
    if lock(&shared.pictures).len() >= limits::PICTURES {
        shared.pictures_not_kept.fetch_add(1, Relaxed);
        return true;
    }
    let picture = memory::take_picture(shared, &request);
    lock(&shared.pictures).push(picture);
    true
}

/// Writes the results, if nobody else does right now.
fn write(shared: &Shared, last: bool) {
    let begun = Instant::now();
    let mut done = loop {
        match WRITING.try_lock() {
            Ok(done) => break done,
            Err(TryLockError::Poisoned(broken)) => break broken.into_inner(),
            // At the end of the program our thread may have been stopped in the middle. Then the last whole file has to do.
            Err(TryLockError::WouldBlock) if last && begun.elapsed() < PATIENCE => std::thread::sleep(Duration::from_millis(1)),
            Err(TryLockError::WouldBlock) => return,
        }
    };
    if *done {
        return;
    }
    *done = last;
    if let Err(why) = write_file(shared, last) {
        failed(&why);
    }
}

fn write_file(shared: &Shared, last: bool) -> io::Result<()> {
    let out = &shared.settings.out;
    let unfinished = beside(out, ".part");
    let at = clock::now() as i64;
    let since_1970 = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let header = TraceHeader {
        sync_time: i64::try_from(since_1970.as_millis()).ok().and_then(system_time).unwrap_or_default(),
        sync_ticks: at,
        ticks_per_second: clock::frequency(),
        pointer_size: size_of::<usize>() as u32,
        process_id: std::process::id(),
        processors: std::thread::available_parallelism().map_or(0, |n| n.get() as u32),
        sampling_ns: 0,
    };
    let file = io::BufWriter::new(std::fs::File::create(&unfinished)?);
    report::write(file, &header, at, records(shared, last))?;
    replace(&unfinished, out, if last { PATIENCE } else { Duration::ZERO })
}

/// Puts the new file in the place of the old one. On Windows that fails while Debrief reads the old one; the last file waits for it.
fn replace(new: &Path, old: &Path, patience: Duration) -> io::Result<()> {
    let begun = Instant::now();
    loop {
        match std::fs::rename(new, old) {
            Err(_) if begun.elapsed() < patience => std::thread::sleep(Duration::from_millis(20)),
            done => return done,
        }
    }
}

/// All results as events.
fn records(shared: &Shared, last: bool) -> Vec<Record> {
    let threads: Vec<Arc<ThreadCounts>> = lock(&shared.threads).all.clone();
    let sums = crate::counts::Sums::of(threads.iter().map(Arc::as_ref));
    let pictures: Vec<Vec<Record>> = lock(&shared.pictures).clone();
    let mut all = vec![Record::Start(begin(shared))];
    {
        let melted = lock(&shared.melted).clone();
        let methods = lock(&shared.methods);
        for ((name, module), number) in methods.names.iter().zip(1..) {
            let method = crate::stack::Method(number);
            let sum = sums.methods.get(&method).copied().unwrap_or_default();
            let at_least = melted.contains(method);
            // A method that .NET looked at and never ran says nothing. One that was only ever melted says "at least 0".
            if sum.entered > 0 || at_least {
                all.push(Record::Method(MethodRecord {
                    method,
                    name: name.clone(),
                    module: module.name.clone(),
                    sum,
                    at_least,
                }));
            }
        }
    }
    all.extend(
        sums.callers
            .iter()
            .map(|(&(caller, method), &calls)| Record::Caller { caller, method, calls }),
    );
    let used: BTreeSet<u32> = (sums.allocations.keys().map(|k| k.1))
        .chain(pictures.iter().flatten().filter_map(|r| match r {
            Record::Alive(a) => Some(a.class),
            _ => None,
        }))
        .collect();
    {
        let classes = lock(&shared.classes);
        let name = |class: u32| classes.names.get(class as usize).map_or("?", |c| c.0.as_str()).to_string();
        all.extend(used.into_iter().map(|class| Record::Class { class, name: name(class) }));
    }
    all.extend(
        sums.allocations
            .iter()
            .map(|(&(by, class), &sum)| Record::Allocation { by, class, sum }),
    );
    all.extend(lock(&shared.memory.collections).iter().copied().map(Record::Collection));
    all.extend(pictures.into_iter().flatten());
    let (own, mut lost) = (sums.lost, shared.lost());
    lost.calls_too_deep = own.calls_too_deep;
    lost.callers = own.callers;
    lost.allocations = own.allocations;
    lost.mismatches = own.mismatches;
    all.push(Record::Lost(lost));
    let (writes_failed, write_error) = lock(&FAILED).clone();
    all.push(Record::End(End {
        last,
        exceptions: shared.exceptions.load(Relaxed),
        compiled: shared.compiled.load(Relaxed),
        threads: threads.len() as u32,
        caught: CAUGHT.load(Relaxed),
        writes_failed,
        write_error,
        collections_not_listed: shared.memory.not_listed.load(Relaxed),
        pictures_not_kept: shared.pictures_not_kept.load(Relaxed),
    }));
    all
}

fn begin(shared: &Shared) -> Start {
    let (runtime, version) = shared.info.version().unwrap_or_default();
    let s = &shared.settings;
    Start {
        process: std::process::id(),
        runtime: u8::try_from(runtime).unwrap_or(0),
        version,
        calls: match s.calls {
            Calls::Off => 0,
            Calls::Count => 1,
            Calls::Stack => 2,
            Calls::Times => 3,
        },
        small: match s.small {
            SmallMethods::AsAlways => 0,
            SmallMethods::KeepCounted => 1,
            SmallMethods::KeepAll => 2,
        },
        memory: u8::from(s.memory.collections) | u8::from(s.memory.allocations) << 1 | u8::from(s.memory.pictures) << 2,
    }
}
