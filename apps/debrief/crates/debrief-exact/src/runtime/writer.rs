//! Our own thread. Each second it writes the results into a file and puts that in the place of the last one; on request it takes a picture of memory.
//!
//! So a program that is ended hard leaves the results of the last second. Our thread is no thread of .NET, and .NET never stops it.

use super::shared::{lock, Shared, SHARED};
use super::{clock, guard, memory, CAUGHT};
use crate::counts::ThreadCounts;
use crate::limits;
use crate::names::Name;
use crate::report::{self, End, MethodRecord, Record, Start};
use crate::request::{self, Request, RequestError};
use crate::settings::Calls;
use crate::small::SmallMethods;
use crate::who::{Class, ClassNumber, Method};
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

/// How long we go on trying while the program runs. A virus scanner often holds a new file for a moment.
const MOMENT: Duration = Duration::from_millis(200);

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
    // The request that was answered and could not be removed.
    let mut stays: Option<Vec<u8>> = None;
    loop {
        std::thread::sleep(LOOK);
        let asked = if shared.settings.memory.pictures {
            guard(None, || answer(shared, &mut stays))
        } else {
            None
        };
        if asked.is_some() || last.elapsed() >= pause {
            let begun = Instant::now();
            guard((), || write(shared, false));
            if let Some(request) = asked {
                // Only now is the picture where Debrief looks for it.
                if let Err(why) = remove(&beside(&shared.settings.out, request::SUFFIX), MOMENT) {
                    failed(&why);
                    stays = Some(request);
                }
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

/// Tries something until it works or `patience` is over, and gives the last answer.
fn until(patience: Duration, mut attempt: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    let begun = Instant::now();
    loop {
        match attempt() {
            // clock: matter: somebody else has the file open, and how long is his matter.
            Err(_) if begun.elapsed() < patience => std::thread::sleep(Duration::from_millis(20)),
            done => return done,
        }
    }
}

/// Removes a file. One that is gone already is fine.
fn remove(file: &Path, patience: Duration) -> io::Result<()> {
    until(patience, || match std::fs::remove_file(file) {
        Err(why) if why.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    })
}

/// Looks for a request that nobody has answered yet, and gives its text.
///
/// `stays` is one that was answered and could not be removed. It isn't answered twice: each picture stops the program for a moment.
fn look(asked: &Path, stays: &mut Option<Vec<u8>>) -> Option<Vec<u8>> {
    let mut text = Vec::new();
    let file = match std::fs::File::open(asked) {
        Ok(file) => file,
        // No file means no request, and that is how it is nearly always.
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            *stays = None;
            return None;
        }
        // Somebody holds it. It is still the same one, and the next look comes in a moment.
        Err(_) => return None,
    };
    // Somebody is still writing it; the next look comes in a moment.
    file.take(limits::REQUEST).read_to_end(&mut text).ok()?;
    if stays.as_ref() == Some(&text) {
        // It failed before and was shown then. A new request can't come while the old one is there.
        if remove(asked, Duration::ZERO).is_ok() {
            *stays = None;
        }
        return None;
    }
    Some(text)
}

/// Takes the picture that Debrief asks for. Gives the request's text when there was one.
fn answer(shared: &Shared, stays: &mut Option<Vec<u8>>) -> Option<Vec<u8>> {
    let text = look(&beside(&shared.settings.out, request::SUFFIX), stays)?;
    let request = match request::read(&text) {
        Ok(request) => request,
        Err(RequestError::Unfinished) if text.len() < limits::REQUEST as usize => return None,
        // Nobody waits for ever: a request that can't be answered gives a picture of its own name, without holders.
        Err(why) => Request {
            label: why.to_string(),
            types: Vec::new(),
        },
    };
    if lock(&shared.pictures).len() >= limits::PICTURES {
        shared.pictures_not_kept.fetch_add(1, Relaxed);
        return Some(text);
    }
    let picture = memory::take_picture(shared, &request);
    lock(&shared.pictures).push(picture);
    Some(text)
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
    // On Windows that fails while somebody reads the old one.
    until(if last { PATIENCE } else { MOMENT }, || std::fs::rename(&unfinished, out))
}

/// All results as events.
fn records(shared: &Shared, last: bool) -> Vec<Record> {
    let threads: Vec<Arc<ThreadCounts>> = lock(&shared.threads).all.clone();
    let mut sums = crate::counts::Sums::of(threads.iter().map(Arc::as_ref));
    let pictures: Vec<Vec<Record>> = lock(&shared.pictures).clone();
    let mut all = vec![Record::Start(begin(shared))];
    {
        let melted = lock(&shared.melted).clone();
        let methods = lock(&shared.methods);
        for ((name, module), number) in methods.names.iter().zip(1..) {
            let Some(method) = Method::new(number) else { continue };
            let sum = sums.methods.remove(&method).unwrap_or_default();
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
    // Counts under a number that we never gave: shown, not dropped.
    all.extend(sums.methods.iter().map(|(&method, &sum)| {
        Record::Method(MethodRecord {
            method,
            name: Name::Unknown,
            module: None,
            sum,
            at_least: false,
        })
    }));
    all.extend(
        sums.callers
            .iter()
            .map(|(&(caller, method), &calls)| Record::Caller { caller, method, calls }),
    );
    let used: BTreeSet<ClassNumber> = (sums.allocations.keys().map(|k| k.1))
        .chain(pictures.iter().flatten().filter_map(|r| match r {
            Record::Alive(a) => Some(a.class),
            _ => None,
        }))
        .filter_map(|class| match class {
            Class::Known(number) => Some(number),
            Class::Unknown => None,
        })
        .collect();
    {
        let classes = lock(&shared.classes);
        let name = |class: ClassNumber| classes.names.get(class.place()).map_or(Name::Unknown, |c| c.0.clone());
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
    lost.allocations += own.allocations;
    lost.mismatches = own.mismatches;
    lost.names = all.iter().filter(|r| without_whole_name(r)).count() as u64;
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
        modules_unloaded: shared.unloaded.load(Relaxed),
    }));
    all
}

/// A method or type whose name .NET didn't say, or only in part.
fn without_whole_name(record: &Record) -> bool {
    match record {
        Record::Method(MethodRecord { name, .. }) | Record::Class { name, .. } => !name.whole(),
        _ => false,
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A virus scanner holds the file for the first three attempts.
    #[test]
    fn a_file_that_is_held_for_a_moment_is_no_fault() {
        let mut attempts = 0;
        let mut held_for = |n: u32, patience| {
            attempts = 0;
            let done = until(patience, || {
                attempts += 1;
                if attempts > n {
                    Ok(())
                } else {
                    Err(io::ErrorKind::PermissionDenied.into())
                }
            });
            (done.is_ok(), attempts)
        };
        assert_eq!(held_for(3, Duration::MAX), (true, 4));
        assert_eq!(held_for(3, Duration::ZERO), (false, 1), "without patience the first answer holds");
    }

    /// Somebody holds the request, so it can be read and not removed.
    #[test]
    fn a_request_that_stays_is_answered_once() {
        let folder = tempfile::tempdir().unwrap();
        let asked = folder.path().join("run.picture");
        std::fs::write(&asked, "one\nend\n").unwrap();
        #[cfg(windows)]
        let held = {
            use std::os::windows::fs::OpenOptionsExt;
            // Others may read it (1), and nobody may delete it.
            std::fs::OpenOptions::new().read(true).share_mode(1).open(&asked).unwrap()
        };
        #[cfg(unix)]
        let rights = |mode| {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(folder.path(), std::fs::Permissions::from_mode(mode)).unwrap();
        };
        #[cfg(unix)]
        rights(0o555);
        if remove(&asked, Duration::ZERO).is_ok() {
            // An administrator may remove everything.
            #[cfg(unix)]
            rights(0o755);
            paddock_testkit::not_measured!("this account may remove the file all the same");
        }
        let mut stays = None;
        let first = look(&asked, &mut stays);
        assert_eq!(first.as_deref(), Some(&b"one\nend\n"[..]));
        stays = first;
        assert_eq!((look(&asked, &mut stays), stays.is_some()), (None, true), "the same one again");
        // For a moment it can't even be opened. That is no reason to answer it again.
        #[cfg(unix)]
        {
            rights(0o000);
            assert_eq!(
                (look(&asked, &mut stays), stays.is_some()),
                (None, true),
                "held so that nobody can open it"
            );
        }
        #[cfg(windows)]
        drop(held);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let alone = std::fs::OpenOptions::new().read(true).share_mode(0).open(&asked).unwrap();
            assert_eq!(
                (look(&asked, &mut stays), stays.is_some()),
                (None, true),
                "held so that nobody can open it"
            );
            drop(alone);
        }
        #[cfg(unix)]
        rights(0o755);
        assert_eq!((look(&asked, &mut stays), stays.is_some()), (None, false), "now it can go");
        assert!(!asked.exists());
        std::fs::write(&asked, "one\nend\n").unwrap();
        assert!(look(&asked, &mut stays).is_some(), "the same text in a new request is answered");
    }

    #[test]
    fn a_file_that_is_gone_already_is_removed() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("run.picture");
        std::fs::write(&file, "x").unwrap();
        for _ in 0..2 {
            assert!(remove(&file, Duration::ZERO).is_ok() && !file.exists());
        }
        assert!(remove(folder.path(), Duration::ZERO).is_err(), "a folder isn't a request");
    }
}
