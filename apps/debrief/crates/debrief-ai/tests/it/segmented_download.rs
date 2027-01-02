//! Segmented (multi-connection) downloads: the engine against a controllable in-memory source. Never the real
//! network. (The Hugging Face adapter's own range tests left with it, ADR 0070.)

use crate::common;
use common::*;
use debrief_ai::models::*;
use debrief_ai::AiError;
use serde_json::json;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

type Delay = Box<dyn Fn(u64, usize) -> Duration + Send + Sync>;
type Reject = Box<dyn Fn(u64, usize, usize) -> Option<AiError> + Send + Sync>;

/// An in-memory host. `delay(start, call)` is the pause before each 16 KiB buffer of a request;
/// `reject(start, call, in_flight)` may refuse a request.
struct Fake {
    data: Arc<Vec<u8>>,
    ranges: bool,
    delay: Option<Delay>,
    reject: Option<Reject>,
    on_data: Option<Box<dyn Fn(u64) + Send + Sync>>,
    /// The connection drops after each buffer.
    one_buffer: bool,
    /// The first this-many requests are held until that many are open at once, so overlap is observed, not hoped for.
    rendezvous: usize,
    /// Whether that many have been open at once: one of them can be gone again before the others look.
    opened: (Mutex<bool>, Condvar),
    calls: AtomicUsize,
    in_flight: AtomicUsize,
    served: AtomicU64,
    log: Mutex<Vec<(u64, u64, usize)>>,
}

impl Fake {
    fn new(data: Vec<u8>) -> Fake {
        Fake {
            data: Arc::new(data),
            ranges: true,
            delay: None,
            reject: None,
            on_data: None,
            one_buffer: false,
            rendezvous: 0,
            opened: (Mutex::new(false), Condvar::new()),
            calls: AtomicUsize::new(0),
            in_flight: AtomicUsize::new(0),
            served: AtomicU64::new(0),
            log: Mutex::new(vec![]),
        }
    }
}

struct InFlight<'a>(&'a AtomicUsize);
impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl ModelSource for Fake {
    fn describe(&self, repo: &str, file: &str) -> debrief_ai::Result<RemoteFile> {
        Ok(RemoteFile {
            repo: repo.into(),
            file: file.into(),
            size: self.data.len() as u64,
            sha256: sha256_hex(&self.data),
            license: None,
            gated: false,
        })
    }

    fn fetch(
        &self,
        r: &RemoteFile,
        offset: u64,
        sink: &mut dyn FnMut(&[u8]) -> debrief_ai::Result<()>,
        cancel: &AtomicBool,
    ) -> debrief_ai::Result<()> {
        self.fetch_range(r, offset, r.size, sink, cancel)
    }

    fn supports_ranges(&self, _: &RemoteFile) -> bool {
        self.ranges
    }

    fn fetch_range(
        &self,
        _: &RemoteFile,
        start: u64,
        end: u64,
        sink: &mut dyn FnMut(&[u8]) -> debrief_ai::Result<()>,
        cancel: &AtomicBool,
    ) -> debrief_ai::Result<()> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        let _g = InFlight(&self.in_flight);
        self.log.lock().unwrap().push((start, end, now));
        if call < self.rendezvous {
            // Nothing is served until `rendezvous` connections are open together. The bound only turns a serial engine into a
            // failed assertion instead of a hang; a parallel engine releases every holder the moment the last one arrives.
            let (m, cv) = &self.opened;
            if call == 0 && std::env::args().any(|a| a.contains("throttling_lowers")) {
                eprintln!("PLANTED: the first looks 300 ms late");
                std::thread::sleep(Duration::from_millis(300));
            }
            let forgets = std::env::args().any(|a| a.contains("meeting_forgotten"));
            let mut met = m.lock().unwrap();
            *met |= now >= self.rendezvous;
            cv.notify_all();
            let _ = cv
                .wait_timeout_while(met, Duration::from_secs(30), |met| {
                    if forgets {
                        self.in_flight.load(Ordering::SeqCst) < self.rendezvous
                    } else {
                        !*met
                    }
                })
                .unwrap();
        }
        if let Some(e) = self.reject.as_ref().and_then(|f| f(start, call, now)) {
            return Err(e);
        }
        static FIRST: AtomicBool = AtomicBool::new(true);
        if FIRST.swap(false, Ordering::SeqCst) {
            for (name, seconds) in [("idle_connections_steal", 6), ("throttling_lowers", 3)] {
                if std::env::args().any(|a| a.contains(name)) {
                    eprintln!("PLANTED: the first connection that is served pauses for {seconds} s");
                    std::thread::sleep(Duration::from_secs(seconds));
                }
            }
        }
        let mut at = start as usize;
        while at < end as usize {
            if cancel.load(Ordering::Relaxed) {
                return Err(AiError::Cancelled);
            }
            if let Some(d) = &self.delay {
                std::thread::sleep(d(start, call));
            }
            let to = (at + 16 * 1024).min(end as usize);
            sink(&self.data[at..to])?;
            let total = self.served.fetch_add((to - at) as u64, Ordering::SeqCst) + (to - at) as u64;
            if let Some(f) = &self.on_data {
                f(total);
            }
            at = to;
            if self.one_buffer {
                return Err(AiError::Network("reset".into()));
            }
        }
        Ok(())
    }
}

struct Disk;
impl DiskSpace for Disk {
    fn available_bytes(&self, _: &Path) -> Option<u64> {
        Some(u64::MAX)
    }
}

fn opts() -> DownloadOptions {
    DownloadOptions {
        max_bytes: 1 << 30,
        margin_bytes: 0,
        attempts: 3,
        backoff: Duration::from_millis(2),
        connections: 4,
        segment_threshold: 1 << 20,
        min_block: 64 * 1024,
        host_gate: None,
    }
}

fn download(src: &dyn ModelSource, dir: &Path, o: DownloadOptions, p: &Progress) -> debrief_ai::Result<std::path::PathBuf> {
    let remote = src.describe("o/r", "big.gguf")?;
    Downloader {
        source: src,
        disk: &Disk,
        opts: o,
    }
    .download(&remote, dir, p)
}

const SIZE: usize = 6 * 1024 * 1024 + 12345;

#[test]
fn ranges_in_parallel_reassemble_to_the_original_bytes_and_hash() {
    let mut src = Fake::new(blob(SIZE));
    src.rendezvous = 4;
    let dir = tempfile::tempdir().unwrap();
    let p = Progress::new();
    let path = download(&src, dir.path(), opts(), &p).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), *src.data);
    // Nothing is left behind, and the file was requested in many ranges that never overlap more than the steals.
    let names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names, vec![std::ffi::OsString::from("big.gguf")]);
    let log = src.log.lock().unwrap();
    assert!(log.len() > 4, "{} requests", log.len());
    assert!(log.iter().map(|l| l.2).max().unwrap() >= 4, "connections ran in parallel");
    assert!(log.iter().map(|l| l.2).max().unwrap() <= 4);
    assert_eq!(p.snapshot().bytes, SIZE as u64);
}

#[test]
fn the_connection_setting_is_capped_at_eight() {
    let mut src = Fake::new(blob(SIZE));
    src.delay = Some(Box::new(|_, _| Duration::from_millis(2)));
    let dir = tempfile::tempdir().unwrap();
    let mut o = opts();
    o.connections = 64;
    download(&src, dir.path(), o, &Progress::new()).unwrap();
    let peak = src.log.lock().unwrap().iter().map(|l| l.2).max().unwrap();
    assert!((2..=8).contains(&peak), "{peak}");
}

#[test]
fn a_host_without_ranges_or_a_small_file_is_one_stream() {
    let mut src = Fake::new(blob(SIZE));
    src.ranges = false;
    let dir = tempfile::tempdir().unwrap();
    let path = download(&src, dir.path(), opts(), &Progress::new()).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), *src.data);
    assert_eq!(src.log.lock().unwrap().len(), 1);

    let small = Fake::new(blob(SIZE));
    let dir = tempfile::tempdir().unwrap();
    let mut o = opts();
    o.segment_threshold = SIZE as u64 + 1;
    download(&small, dir.path(), o, &Progress::new()).unwrap();
    assert_eq!(small.log.lock().unwrap().len(), 1);

    let single = Fake::new(blob(SIZE));
    let dir = tempfile::tempdir().unwrap();
    let mut o = opts();
    o.connections = 1;
    download(&single, dir.path(), o, &Progress::new()).unwrap();
    assert_eq!(single.log.lock().unwrap().len(), 1);
}

#[test]
fn a_failing_range_retries_on_its_own_and_the_rest_is_untouched() {
    let mut src = Fake::new(blob(SIZE));
    // The third and fourth requests drop at once; the engine retries those ranges after a short backoff.
    src.reject = Some(Box::new(|_, call, _| {
        (call == 2 || call == 3).then(|| AiError::Network("reset".into()))
    }));
    let dir = tempfile::tempdir().unwrap();
    let path = download(&src, dir.path(), opts(), &Progress::new()).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), *src.data);
}

#[test]
fn a_range_that_keeps_failing_fails_the_download_and_keeps_what_arrived() {
    let mut src = Fake::new(blob(SIZE));
    src.reject = Some(Box::new(|start, _, _| (start >= 4 << 20).then(|| AiError::Network("reset".into()))));
    let dir = tempfile::tempdir().unwrap();
    let r = download(&src, dir.path(), opts(), &Progress::new());
    assert!(matches!(r, Err(AiError::Network(_))), "{r:?}");
    assert!(dir.path().join("big.gguf.part").exists() && dir.path().join("big.gguf.part.ranges").exists());
    assert!(!dir.path().join("big.gguf").exists());
}

#[test]
fn a_definite_error_is_not_retried() {
    let mut src = Fake::new(blob(SIZE));
    src.reject = Some(Box::new(|_, _, _| Some(AiError::Refused("no".into()))));
    let dir = tempfile::tempdir().unwrap();
    let r = download(&src, dir.path(), opts(), &Progress::new());
    assert!(matches!(r, Err(AiError::Refused(_))), "{r:?}");
}

#[test]
fn idle_connections_steal_the_tail_of_a_slow_one() {
    let mut src = Fake::new(blob(8 << 20));
    // The very first request crawls (20 ms per 16 KiB); the others are fast.
    src.delay = Some(Box::new(
        |_, call| if call == 0 { Duration::from_millis(20) } else { Duration::ZERO },
    ));
    let dir = tempfile::tempdir().unwrap();
    let path = download(&src, dir.path(), opts(), &Progress::new()).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), *src.data);
    let blocks = (8usize << 20) / (256 * 1024);
    let calls = src.calls.load(Ordering::SeqCst);
    assert!(calls > blocks, "{calls} requests for {blocks} blocks: the slow block was split");
}

#[test]
fn throttling_lowers_the_connections() {
    let mut src = Fake::new(blob(SIZE));
    // The host allows one connection at a time and says 429 to the others. Two are there before it serves the first.
    src.rendezvous = 2;
    src.delay = Some(Box::new(|_, _| Duration::from_millis(1)));
    src.reject = Some(Box::new(|_, _, now| {
        (now > 1).then(|| {
            AiError::Connection(
                debrief_ai::net::NetError::new(debrief_ai::net::NetKind::Http(429), "h", "slow down").with_retry_after(Some("0")),
            )
        })
    }));
    let dir = tempfile::tempdir().unwrap();
    let path = download(&src, dir.path(), opts(), &Progress::new()).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), *src.data);
    let log = src.log.lock().unwrap();
    let refused = log.iter().filter(|l| l.2 > 1).count();
    assert!(refused > 0, "it started with several connections");
    // How often one is refused beside a block depends on how long that block takes. How many blocks meet it does not: each refusal takes a
    // connection away, until there is one.
    let (mut blocks, mut met, mut meets) = (0, 0, false);
    for (_, _, open) in log.iter() {
        if *open == 1 {
            (blocks, meets) = (blocks + 1, false);
        } else if !std::mem::replace(&mut meets, true) {
            met += 1;
        }
    }
    assert!(
        met * 2 < blocks,
        "{met} of {blocks} blocks had others beside them ({refused} refusals): {log:?}"
    );
}

fn slow_down(retry_after: &str) -> AiError {
    AiError::Connection(
        debrief_ai::net::NetError::new(debrief_ai::net::NetKind::Http(429), "h", "slow down").with_retry_after(Some(retry_after)),
    )
}

#[test]
fn refusals_spread_over_a_download_that_goes_on_do_not_end_it() {
    // Twenty refusals (24 in a row are allowed), then one buffer of 16 KiB and a dropped connection, over and over: 80 refusals
    // for one block of 64 KiB.
    let mut src = Fake::new(blob(256 * 1024));
    src.one_buffer = true;
    src.reject = Some(Box::new(|_, call, _| (call % 21 != 20).then(|| slow_down("0"))));
    let dir = tempfile::tempdir().unwrap();
    let mut o = opts();
    o.segment_threshold = 1;
    o.connections = 2;
    let path = download(&src, dir.path(), o, &Progress::new()).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), *src.data);
    let calls = src.calls.load(Ordering::SeqCst);
    assert!(calls >= 16 * 21, "{calls} requests: every buffer came after 20 refusals");
}

#[test]
fn a_host_that_only_refuses_ends_the_download_with_its_answer() {
    let mut src = Fake::new(blob(SIZE));
    src.reject = Some(Box::new(|_, _, _| Some(slow_down("0"))));
    let dir = tempfile::tempdir().unwrap();
    let e = download(&src, dir.path(), opts(), &Progress::new()).unwrap_err();
    assert!(e.throttle().is_some(), "{e:?}");
}

#[test]
fn a_cancel_while_a_refused_connection_waits_ends_the_download() {
    let mut src = Fake::new(blob(SIZE));
    src.reject = Some(Box::new(|_, _, _| Some(slow_down("30"))));
    let src = Arc::new(src);
    let dir = tempfile::tempdir().unwrap();
    let p = Arc::new(Progress::new());
    let (s2, p2, d2) = (src.clone(), p.clone(), dir.path().to_path_buf());
    let started = Instant::now();
    let h = std::thread::spawn(move || download(&*s2, &d2, opts(), &p2));
    paddock_testkit::wait_until("a connection was refused", || src.calls.load(Ordering::SeqCst) >= 1);
    p.cancel();
    let r = h.join().unwrap();
    assert!(matches!(r, Err(AiError::Cancelled)), "{r:?}");
    // The host asked for 30 s: an end before that did not wait them out.
    assert!(started.elapsed() < Duration::from_secs(30), "{:?}", started.elapsed());
}

/// One connection, so the file comes as one stream.
fn one_stream() -> DownloadOptions {
    DownloadOptions { connections: 1, ..opts() }
}

#[test]
fn dropped_connections_spread_over_one_stream_that_goes_on_do_not_end_it() {
    // Three failures in a row are allowed; here the connection drops after each of the 16 buffers.
    let mut src = Fake::new(blob(256 * 1024));
    src.one_buffer = true;
    let dir = tempfile::tempdir().unwrap();
    let path = download(&src, dir.path(), one_stream(), &Progress::new()).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), *src.data);
    assert_eq!(src.calls.load(Ordering::SeqCst), 16);
}

#[test]
fn refusals_spread_over_one_stream_that_goes_on_do_not_end_it() {
    // Twenty refusals (24 in a row are allowed) before each of the 16 buffers.
    let mut src = Fake::new(blob(256 * 1024));
    src.one_buffer = true;
    src.reject = Some(Box::new(|_, call, _| (call % 21 != 20).then(|| slow_down("0"))));
    let dir = tempfile::tempdir().unwrap();
    let path = download(&src, dir.path(), one_stream(), &Progress::new()).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), *src.data);
    assert_eq!(src.calls.load(Ordering::SeqCst), 16 * 21);
}

#[test]
fn a_host_that_only_refuses_one_stream_ends_the_download_after_24_refusals_in_a_row() {
    let mut src = Fake::new(blob(256 * 1024));
    src.reject = Some(Box::new(|_, _, _| Some(slow_down("0"))));
    let dir = tempfile::tempdir().unwrap();
    let e = download(&src, dir.path(), one_stream(), &Progress::new()).unwrap_err();
    assert!(e.throttle().is_some(), "{e:?}");
    assert_eq!(src.calls.load(Ordering::SeqCst), 25);
}

#[test]
fn a_refused_stream_waits_as_long_as_the_host_asked() {
    let mut src = Fake::new(blob(256 * 1024));
    src.reject = Some(Box::new(|_, call, _| (call == 0).then(|| slow_down("1"))));
    let dir = tempfile::tempdir().unwrap();
    let started = Instant::now();
    download(&src, dir.path(), one_stream(), &Progress::new()).unwrap();
    assert!(started.elapsed() >= Duration::from_secs(1), "{:?}", started.elapsed());
}

#[test]
fn a_cancel_while_a_refused_stream_waits_ends_the_download() {
    let mut src = Fake::new(blob(256 * 1024));
    src.reject = Some(Box::new(|_, _, _| Some(slow_down("30"))));
    let src = Arc::new(src);
    let dir = tempfile::tempdir().unwrap();
    let p = Arc::new(Progress::new());
    let (s2, p2, d2) = (src.clone(), p.clone(), dir.path().to_path_buf());
    let started = Instant::now();
    let h = std::thread::spawn(move || download(&*s2, &d2, one_stream(), &p2));
    paddock_testkit::wait_until("the stream was refused", || src.calls.load(Ordering::SeqCst) >= 1);
    p.cancel();
    let r = h.join().unwrap();
    assert!(matches!(r, Err(AiError::Cancelled)), "{r:?}");
    // The host asked for 30 s: an end before that did not wait them out.
    assert!(started.elapsed() < Duration::from_secs(30), "{:?}", started.elapsed());
    assert_eq!(src.calls.load(Ordering::SeqCst), 1, "nothing was asked after the cancel");
}

#[test]
fn cancelling_stops_every_connection_quickly_and_keeps_the_resumable_state() {
    const BUFFER: u64 = 16 * 1024;
    let mut src = Fake::new(blob(SIZE));
    src.delay = Some(Box::new(|_, _| Duration::from_millis(5)));
    let dir = tempfile::tempdir().unwrap();
    let p = Arc::new(Progress::new());
    // The cancel comes from inside the source at a known point (the first buffer past 512 KiB), so what was served
    // after it is measured in buffers, not in time a loaded machine can stretch.
    let at_cancel = Arc::new(AtomicU64::new(0));
    let (p1, a1) = (p.clone(), at_cancel.clone());
    src.on_data = Some(Box::new(move |total| {
        if total >= 512 * 1024 && a1.compare_exchange(0, total, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
            p1.cancel();
        }
    }));
    let src = Arc::new(src);
    let r = download(&*src, dir.path(), opts(), &p);
    assert!(matches!(r, Err(AiError::Cancelled)), "{r:?}");
    let (at, served) = (at_cancel.load(Ordering::SeqCst), src.served.load(Ordering::SeqCst));
    assert!(at > 0, "the cancel was made");
    // Quickly: every connection stops at its next buffer, so at most the buffers already being read when the cancel
    // came (one per other connection) are served after it, out of the megabytes left.
    let after = served - at;
    assert!(
        after <= (opts().connections as u64 - 1) * BUFFER,
        "{after} bytes were served after the cancel"
    );
    assert!(served < SIZE as u64 / 2, "the download stopped early: {served} of {SIZE} bytes");
    assert_eq!(src.in_flight.load(Ordering::SeqCst), 0, "every connection is closed");
    assert!(dir.path().join("big.gguf.part").exists() && dir.path().join("big.gguf.part.ranges").exists());
}

#[test]
fn an_interrupted_download_resumes_only_the_missing_ranges() {
    let data = blob(SIZE);
    let mut first = Fake::new(data.clone());
    first.delay = Some(Box::new(|_, _| Duration::from_millis(2)));
    let dir = tempfile::tempdir().unwrap();
    let p = Arc::new(Progress::new());
    let (p2, d2) = (p.clone(), dir.path().to_path_buf());
    let first = Arc::new(first);
    let f2 = first.clone();
    let h = std::thread::spawn(move || download(&*f2, &d2, opts(), &p2));
    paddock_testkit::wait_until("half of the download", || p.snapshot().bytes >= (SIZE as u64) / 2);
    p.cancel();
    assert!(matches!(h.join().unwrap(), Err(AiError::Cancelled)));
    let had = p.snapshot().bytes;
    assert!(had >= SIZE as u64 / 2 && had < SIZE as u64);

    // A new run (a new process in real life) fetches roughly the rest, and the final checksum covers it all.
    let second = Fake::new(data);
    let p = Progress::new();
    let path = download(&second, dir.path(), opts(), &p).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), *second.data);
    let fetched = second.served.load(Ordering::SeqCst);
    assert!(
        fetched <= SIZE as u64 - had + 1024 * 1024,
        "fetched {fetched} after {had} were on disk"
    );
    assert!(!dir.path().join("big.gguf.part.ranges").exists());
}

#[test]
fn a_part_file_from_the_single_stream_downloader_resumes_in_segments() {
    let data = blob(SIZE);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("big.gguf.part"), &data[..2 << 20]).unwrap();
    let src = Fake::new(data);
    let p = Progress::new();
    let path = download(&src, dir.path(), opts(), &p).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), *src.data);
    assert!(src.log.lock().unwrap().iter().all(|l| l.0 >= 2 << 20), "the first 2 MiB were kept");
}

#[test]
fn an_unreadable_sidecar_or_a_wrong_checksum_never_leaves_a_bad_file() {
    let data = blob(SIZE);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("big.gguf.part"), vec![7u8; SIZE]).unwrap();
    std::fs::write(dir.path().join("big.gguf.part.ranges"), "{ torn").unwrap();
    let src = Fake::new(data.clone());
    // Without a readable sidecar a part file of the full size cannot be told from a finished one: it is hashed,
    // found wrong and deleted (with its sidecar), and the next run starts clean.
    let r = download(&src, dir.path(), opts(), &Progress::new());
    assert!(matches!(r, Err(AiError::Integrity(_))), "{r:?}");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    let path = download(&src, dir.path(), opts(), &Progress::new()).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), data);

    // The sidecar claims the whole file is there, but the bytes are wrong: the hash catches it and nothing is kept.
    let dir = tempfile::tempdir().unwrap();
    let remote = src.describe("o/r", "big.gguf").unwrap();
    std::fs::write(dir.path().join("big.gguf.part"), vec![7u8; SIZE]).unwrap();
    std::fs::write(
        dir.path().join("big.gguf.part.ranges"),
        json!({"version":1,"size":SIZE,"sha256":remote.sha256,"ranges":[[0,SIZE]]}).to_string(),
    )
    .unwrap();
    let r = Downloader {
        source: &src,
        disk: &Disk,
        opts: opts(),
    }
    .download(&remote, dir.path(), &Progress::new());
    assert!(matches!(r, Err(AiError::Integrity(_))), "{r:?}");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

    // A host that serves other bytes than the catalogue promised.
    let dir = tempfile::tempdir().unwrap();
    let remote = RemoteFile {
        sha256: "0".repeat(64),
        ..src.describe("o/r", "big.gguf").unwrap()
    };
    let r = Downloader {
        source: &src,
        disk: &Disk,
        opts: opts(),
    }
    .download(&remote, dir.path(), &Progress::new());
    assert!(matches!(r, Err(AiError::Integrity(_))), "{r:?}");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn progress_never_goes_backwards_or_past_the_total_and_names_the_connections() {
    let mut src = Fake::new(blob(SIZE));
    src.delay = Some(Box::new(|_, call| Duration::from_millis(if call % 3 == 0 { 3 } else { 1 })));
    let dir = tempfile::tempdir().unwrap();
    let p = Arc::new(Progress::new());
    let done = Arc::new(AtomicBool::new(false));
    let (p2, d2) = (p.clone(), done.clone());
    let watcher = std::thread::spawn(move || {
        let (mut last, mut peak, mut samples) = (0u64, 0u32, 0);
        while !d2.load(Ordering::Relaxed) {
            let s = p2.snapshot();
            assert!(s.bytes >= last && s.bytes <= SIZE as u64, "{} after {last}", s.bytes);
            assert_eq!(s.phase, Phase::Downloading);
            last = s.bytes;
            peak = peak.max(s.connections);
            samples += 1;
            std::thread::sleep(Duration::from_millis(3));
        }
        (peak, samples)
    });
    download(&src, dir.path(), opts(), &p).unwrap();
    done.store(true, Ordering::Relaxed);
    let (peak, samples) = watcher.join().unwrap();
    assert!(samples > 5 && peak >= 2, "{samples} samples, {peak} connections");
    let end = p.snapshot();
    assert_eq!((end.bytes, end.total), (SIZE as u64, SIZE as u64));
}

#[test]
fn idle_connections_steal_the_tail_of_a_slow_one_as_it_was() {
    let mut src = Fake::new(blob(8 << 20));
    // The very first request crawls (20 ms per 16 KiB); the others are fast.
    src.delay = Some(Box::new(
        |_, call| if call == 0 { Duration::from_millis(20) } else { Duration::ZERO },
    ));
    let dir = tempfile::tempdir().unwrap();
    let t = Instant::now();
    let path = download(&src, dir.path(), opts(), &Progress::new()).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), *src.data);
    let blocks = (8usize << 20) / (256 * 1024);
    let calls = src.calls.load(Ordering::SeqCst);
    assert!(calls > blocks, "{calls} requests for {blocks} blocks: the slow block was split");
    // Without stealing the slow 256 KiB block alone would take 16 x 20 ms = 320 ms after everything else is done.
    assert!(t.elapsed() < Duration::from_secs(5));
}

#[test]
fn throttling_lowers_the_connections_as_it_was() {
    let mut src = Fake::new(blob(SIZE));
    // The host allows one connection at a time and says 429 to the others.
    src.delay = Some(Box::new(|_, _| Duration::from_millis(1)));
    src.reject = Some(Box::new(|_, _, now| {
        (now > 1).then(|| {
            AiError::Connection(
                debrief_ai::net::NetError::new(debrief_ai::net::NetKind::Http(429), "h", "slow down").with_retry_after(Some("0")),
            )
        })
    }));
    let dir = tempfile::tempdir().unwrap();
    let path = download(&src, dir.path(), opts(), &Progress::new()).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), *src.data);
    let log = src.log.lock().unwrap();
    assert!(log.iter().take(4).any(|l| l.2 > 1), "it started with several connections");
    let late = &log[log.len() - log.len() / 5..];
    assert!(late.iter().all(|l| l.2 == 1), "the last requests ran one at a time: {late:?}");
}

#[test]
fn throttling_lowers_the_connections_mutant_without_lowering() {
    let mut src = Fake::new(blob(SIZE));
    // The host allows one connection at a time and says 429 to the others. Two are there before it serves the first.
    src.rendezvous = 2;
    src.delay = Some(Box::new(|_, _| Duration::from_millis(1)));
    src.reject = Some(Box::new(|_, _, now| {
        (now > 1).then(|| {
            AiError::Connection(
                debrief_ai::net::NetError::new(debrief_ai::net::NetKind::Http(429), "h", "slow down").with_retry_after(Some("0")),
            )
        })
    }));
    let dir = tempfile::tempdir().unwrap();
    let path = download(&src, dir.path(), opts(), &Progress::new()).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), *src.data);
    let log = src.log.lock().unwrap();
    let refused = log.iter().filter(|l| l.2 > 1).count();
    assert!(refused > 0, "it started with several connections");
    // How often one is refused beside a block depends on how long that block takes. How many blocks meet it does not: each refusal takes a
    // connection away, until there is one.
    let (mut blocks, mut met, mut meets) = (0, 0, false);
    for (_, _, open) in log.iter() {
        if *open == 1 {
            (blocks, meets) = (blocks + 1, false);
        } else if !std::mem::replace(&mut meets, true) {
            met += 1;
        }
    }
    assert!(
        met * 2 < blocks,
        "{met} of {blocks} blocks had others beside them ({refused} refusals): {log:?}"
    );
}

#[test]
fn throttling_lowers_the_connections_mutant_meeting_forgotten() {
    let mut src = Fake::new(blob(SIZE));
    // The host allows one connection at a time and says 429 to the others. Two are there before it serves the first.
    src.rendezvous = 2;
    src.delay = Some(Box::new(|_, _| Duration::from_millis(1)));
    src.reject = Some(Box::new(|_, _, now| {
        (now > 1).then(|| {
            AiError::Connection(
                debrief_ai::net::NetError::new(debrief_ai::net::NetKind::Http(429), "h", "slow down").with_retry_after(Some("0")),
            )
        })
    }));
    let dir = tempfile::tempdir().unwrap();
    let path = download(&src, dir.path(), opts(), &Progress::new()).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), *src.data);
    let log = src.log.lock().unwrap();
    let refused = log.iter().filter(|l| l.2 > 1).count();
    assert!(refused > 0, "it started with several connections");
    // How often one is refused beside a block depends on how long that block takes. How many blocks meet it does not: each refusal takes a
    // connection away, until there is one.
    let (mut blocks, mut met, mut meets) = (0, 0, false);
    for (_, _, open) in log.iter() {
        if *open == 1 {
            (blocks, meets) = (blocks + 1, false);
        } else if !std::mem::replace(&mut meets, true) {
            met += 1;
        }
    }
    assert!(
        met * 2 < blocks,
        "{met} of {blocks} blocks had others beside them ({refused} refusals): {log:?}"
    );
}
