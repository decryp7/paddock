//! The store worker end to end: the real worker binary under the supervisor, the ports over it, the
//! memory budgets of ADR 0014 (worker ≤ 768 MB importing, ≤ 300 MB idle and querying; the app side flat)
//! and a crash that the next call recovers from by reopening the store.
//!
//! `DEBRIEF_BENCH_COPIES=<n>` imports n copies of the samples for a larger run (use `--release`).
//! `DEBRIEF_BENCH_TRACE=1` also prints the worker's memory every 50 ms with the import phase and the index progress, so
//! a peak over a budget can be placed in a phase.
//! `DEBRIEF_BENCH_PARSE_THREADS=<n>` gives the worker n parse threads (`StoreTuning::parse_threads`) instead of its
//! default (cores - 1, at most 8) in normal mode, so a machine with fewer cores can measure what the CI runner (8) uses.

use debrief_core::api::FacetRequest;
use debrief_core::batch::SourceId;
use debrief_core::ports::timeline::{BarsOf, LaneOrder, LanesRequest};
use debrief_core::ports::{Analysis, Ingest, Projects, Query, ReadQuery, Search, SearchRequest, StoreError};
use debrief_core::ql::QueryControl;
use debrief_core::Profile;
use debrief_ipc::waiting::Sooner;
use debrief_store_worker::{MemoryMode, StoreTuning, StoreWorker, WorkerConfig};
use paddock_proc::Progress;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const IMPORT_BUDGET_MB: u64 = 768;
/// The import budget in low memory mode (ADR 0014, user decision).
const LOW_MEMORY_IMPORT_BUDGET_MB: u64 = 400;
/// Idle and querying budget (ADR 0014). macOS reports a larger resident size for the same work: its RSS counts the
/// resident pages of libduckdb and the system allocator keeps freed pages (no `malloc_trim`), so the worker idles about
/// 100 MB higher there and queries about 150 MB higher (measured on 1.0.1 and later: idle 304-401 MB, querying 364-522 MB
/// against 300 MB on Linux CI). That is the platform, not a regression; Linux and Windows keep the 300 MB budget.
///
/// Linux 320 MB since the names catalogue (merge fa135656, human names): measured natively on Linux arm64 the worker
/// queried at 266-288 MB before it and 295-307 MB after (v1.0.1: 273-284 MB; 1.1.0: 300-307 MB), and the CI runner
/// at 301-303 MB. The feature's cost, not a leak; the budget follows it (decision to confirm: ADR 0014's budget).
///
/// macOS 630 MB since 1.1.1: interleaved runs on the macOS host runner (each build run back to back with the branch)
/// queried at 451-482 MB on v1.0.1 (mean 467) and 503-533 MB on 1.1.1 (mean 521); under a busy machine 1.1.1 reached
/// 552 MB locally and 570 MB on CI. Bisecting found no single commit (each step within the ±30 MB noise) and A/B tests
/// of the suspects (streaming import, fingerprints, index pool, walkers, dispatcher) found nothing retained: the cost
/// of 1.1's features. The budget is that maximum plus 10%; docs/notes/release-1.1.1-open.md keeps the follow-up.
const QUERY_BUDGET_MB: u64 = if cfg!(target_os = "macos") { 630 } else { 320 };
/// Growth of the app process allowed while it drives an import and queries (it holds no events).
const CLIENT_GROWTH_MB: u64 = 64;

/// A fresh folder under the system temp folder, removed on drop.
pub(super) struct TempDir(pub(super) PathBuf);

impl TempDir {
    pub(super) fn new(tag: &str) -> TempDir {
        let p = tempfile::Builder::new()
            .prefix(&format!("debrief-worker-{tag}-"))
            .tempdir()
            .unwrap()
            .keep();
        TempDir(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The folders of `/samples` the built-in importers read (as in debrief-store-duck's tests).
pub(super) fn log_samples() -> Vec<PathBuf> {
    const SKIP: &[&str] = &[
        "profiling",
        "configs",
        "share",
        "live",
        "windows",
        "web",
        "linux",
        "otel",
        "profiles",
        "real-libraries",
        "encodings",
    ];
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples");
    let mut v: Vec<PathBuf> = std::fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir() && !p.file_name().is_some_and(|n| SKIP.iter().any(|s| n == *s)))
        .collect();
    v.sort();
    v
}

pub(super) fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

/// The real memory of `pid` (rule 26: not the resident size, which counts pages the allocator freed).
fn rss_of(pid: u32) -> u64 {
    paddock_proc::process_memory(pid).unwrap_or(0)
}

fn own_rss() -> u64 {
    rss_of(std::process::id())
}

/// Polls a process' RSS and keeps the peak of the current phase.
struct Sampler {
    peak: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    pid: u32,
}

impl Sampler {
    fn start(pid: u32) -> Sampler {
        let peak = Arc::new(AtomicU64::new(rss_of(pid)));
        let stop = Arc::new(AtomicBool::new(false));
        let (p, s) = (peak.clone(), stop.clone());
        std::thread::spawn(move || {
            while !s.load(Ordering::Relaxed) {
                p.fetch_max(rss_of(pid), Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        Sampler { peak, stop, pid }
    }

    fn take_mb(&self) -> u64 {
        let now = rss_of(self.pid);
        self.peak.swap(now, Ordering::Relaxed).max(now) >> 20
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn worker() -> StoreWorker {
    worker_in(MemoryMode::Normal)
}

#[cfg(unix)]
thread_local! {
    /// The private temp folders of this test's workers, removed when the test's thread ends (also on a panic).
    static WORKER_TMP: std::cell::RefCell<Vec<debrief_ipc::testing::Confined>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A worker config whose processes (and the plugin processes they start) make every temp file and endpoint folder in a
/// folder this test owns. A test that kills the worker cannot rely on it removing the private folders it made for its
/// plugins' sockets (`debrief-plugin-*`, made before the handshake); they go with the folder instead of staying in a
/// shared one (see `debrief_ipc::testing`).
#[cfg(unix)]
pub(super) fn confined(exe: &str) -> WorkerConfig {
    let mut cfg = WorkerConfig::for_tests(exe);
    let dir = debrief_ipc::testing::confined_tmp();
    cfg.env.extend(dir.env());
    WORKER_TMP.with(|t| t.borrow_mut().push(dir));
    cfg
}

/// Elsewhere (Windows) the worker's endpoint is a named pipe, not a folder, so nothing is left to confine.
#[cfg(not(unix))]
fn confined(exe: &str) -> WorkerConfig {
    WorkerConfig::for_tests(exe)
}

fn worker_in(mode: MemoryMode) -> StoreWorker {
    let mut cfg = confined(env!("CARGO_BIN_EXE_debrief-store-worker"));
    cfg.memory_mode = mode;
    // Normal mode only: low memory mode keeps its own, smaller parse pool.
    if mode == MemoryMode::Normal {
        cfg.tuning.parse_threads = bench_parse_threads();
    }
    StoreWorker::new(cfg).unwrap()
}

/// The parse threads `DEBRIEF_BENCH_PARSE_THREADS` asks for, if any.
fn bench_parse_threads() -> Option<usize> {
    std::env::var("DEBRIEF_BENCH_PARSE_THREADS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|n| *n > 0)
}

/// Regression (macOS CI temp-leak check): the confined folder was inside macOS' long temp folder, so the endpoints of the
/// killed worker's plugins (socket path over 96 bytes) fell back to `/tmp`, where nothing cleaned them up. It must be a
/// folder every endpoint prefix fits in, and it is removed when the test's thread ends.
#[cfg(unix)]
#[test]
fn a_workers_temp_folder_fits_every_endpoint_and_is_removed_with_its_test() {
    use debrief_ipc::endpoint::{fits, prefix};
    let (path, env) = std::thread::spawn(|| {
        let cfg = confined("/x/worker");
        let path = PathBuf::from(&cfg.env.iter().find(|(k, _)| k == "TMPDIR").unwrap().1);
        assert!(path.is_dir());
        for p in [prefix::DEFAULT, prefix::PLUGIN, prefix::PLUGIN_TEST, prefix::STORE] {
            assert!(fits(&path, p), "{p} does not fit in {path:?}");
        }
        (path, cfg.env)
    })
    .join()
    .unwrap();
    assert!(env.iter().any(|(k, v)| k == "XDG_RUNTIME_DIR" && Path::new(v) == path));
    assert!(!path.exists(), "the folder is removed when the test's thread ends");
}

#[test]
fn imports_and_queries_within_the_budgets() {
    imports_and_queries_within(MemoryMode::Normal, IMPORT_BUDGET_MB);
}

/// Low memory mode (a setting, off by default): the worker starts in it and imports within 400 MB.
#[test]
fn low_memory_mode_imports_within_its_budget() {
    imports_and_queries_within(MemoryMode::Low, LOW_MEMORY_IMPORT_BUDGET_MB);
}

fn imports_and_queries_within(mode: MemoryMode, import_budget_mb: u64) {
    let copies: usize = std::env::var("DEBRIEF_BENCH_COPIES").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    let data = TempDir::new("data");
    let paths: Vec<PathBuf> = if copies <= 1 {
        log_samples()
    } else {
        (0..copies)
            .map(|i| {
                let d = data.0.join(format!("copy{i}"));
                for p in log_samples() {
                    copy_dir(&p, &d.join(p.file_name().unwrap()));
                }
                d
            })
            .collect()
    };
    let dir = TempDir::new("store");
    let client_before = own_rss() >> 20;
    let w = worker_in(mode);
    let store = w.open_store(&dir.0, Profile::default_profile(), true, None).unwrap();
    let pid = w.status().pid.unwrap();
    assert_eq!(
        w.worker_status().unwrap().memory_mode,
        mode,
        "the worker started in the mode asked for"
    );
    let trace = std::env::var_os("DEBRIEF_BENCH_TRACE").is_some();
    let sampler = Sampler::start(pid);
    let started = Instant::now();
    let session = store.open(&paths).unwrap();
    while !session.is_finished() {
        let p = session.progress();
        // "Finding" counts the files found so far on a scale of its own (`total` is unknown, 0): only the phases
        // that read files have a total to stay within.
        assert!(
            p.phase == debrief_core::workspace::ImportPhase::Finding || p.done <= p.total,
            "{p:?}"
        );
        if trace {
            let ix = store.index_status().ok();
            eprintln!(
                "TRACE {:>6} ms {:>5} MB {:?} {:?} files {}/{} index {:?}",
                started.elapsed().as_millis(),
                rss_of(pid) >> 20,
                p.phase,
                p.stage,
                p.done,
                p.total,
                ix.map(|i| (i.indexed, i.total))
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let report = session.wait().unwrap();
    let elapsed = started.elapsed().as_secs_f64();
    let import_peak = sampler.take_mb();
    let indexed = Instant::now();
    loop {
        let ix = store.index_status().unwrap();
        if trace {
            eprintln!(
                "TRACE {:>6} ms {:>5} MB indexing {}/{}",
                started.elapsed().as_millis(),
                rss_of(pid) >> 20,
                ix.indexed,
                ix.total
            );
        }
        if ix.ready || indexed.elapsed() >= Duration::from_secs(600) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // The names catalogue is built in the background after the index (one source per turn: about 100 s for 20
    // copies on CI's class of machine). Idle means that work is done too: measured while it still ran, idle and the
    // query peak were a snapshot of how far it had got (and hid what it left behind).
    let catalogued = Instant::now();
    while !store.catalogue(&Default::default()).unwrap().built {
        assert!(
            catalogued.elapsed() < Duration::from_secs(600),
            "the catalogue was not built within 600 s"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let catalogue_s = catalogued.elapsed().as_secs_f64();
    let index_peak = sampler.take_mb();
    std::thread::sleep(Duration::from_millis(300));
    let idle = rss_of(pid) >> 20;
    sampler.take_mb();
    // Printed before the queries, so a failing query still reports the import.
    eprintln!(
        "worker: import {} events in {elapsed:.2} s ({:.0}/s); peak RSS importing {import_peak} MB, indexing and cataloguing ({catalogue_s:.1} s) {index_peak} MB, idle {idle} MB ({mode:?} mode; {} cores, parse threads {}{})",
        report.events,
        report.events as f64 / elapsed,
        std::thread::available_parallelism().map_or(1, |n| n.get()),
        match (mode, bench_parse_threads()) {
            (MemoryMode::Normal, Some(n)) => format!("{n} (DEBRIEF_BENCH_PARSE_THREADS)"),
            _ => format!("{} (default)", debrief_core::ingest::default_threads()),
        },
        if mode == MemoryMode::Low { ", low memory mode caps them at 4" } else { "" }
    );
    // Queries.
    let summary = store.summary().unwrap();
    assert_eq!(summary.total, report.events);
    let page = store.read(&ReadQuery::first(Default::default(), 200)).unwrap();
    assert_eq!(page.rows.len(), 200);
    let asked = LanesRequest::first(Default::default(), LaneOrder::Events, 100).unwrap();
    let lanes = store.timeline_lanes(&asked).unwrap();
    let asked = lanes.bars(Default::default(), BarsOf::Together, 400).unwrap();
    assert!(!store.timeline_bars(&asked).unwrap().rows[0].bars.is_empty());
    let f = store
        .facet(&FacetRequest {
            query: Default::default(),
            field: "@level".into(),
            limit: 10,
            search: String::new(),
        })
        .unwrap();
    assert!(!f.values.parts().0.is_empty());
    let hits = store
        .search(&SearchRequest {
            text: "timeout".into(),
            limit: 10,
        })
        .unwrap();
    assert!(!hits.parts().0.is_empty());
    assert!(matches!(
        debrief_core::limits::found(&hits),
        debrief_core::ports::Total::Exact { .. }
    ));
    let query_peak = sampler.take_mb();
    let client_after = own_rss() >> 20;
    eprintln!(
        "worker: imported {} events in {elapsed:.2} s ({:.0}/s); peak RSS importing {import_peak} MB, indexing {index_peak} MB, idle {idle} MB, querying {query_peak} MB; client RSS {client_before} -> {client_after} MB",
        report.events,
        report.events as f64 / elapsed
    );
    assert!(
        import_peak.max(index_peak) <= import_budget_mb,
        "importing: {import_peak}/{index_peak} MB"
    );
    assert!(idle <= QUERY_BUDGET_MB, "idle: {idle} MB");
    assert!(query_peak <= QUERY_BUDGET_MB, "querying: {query_peak} MB");
    assert!(
        client_after.saturating_sub(client_before) <= CLIENT_GROWTH_MB,
        "the app side grew from {client_before} to {client_after} MB"
    );
}

#[test]
fn errors_pass_through_and_a_crash_is_recovered() {
    let logs = TempDir::new("crash-logs");
    std::fs::write(
        logs.0.join("a.log"),
        "2026-10-14 10:00:00 INFO first\n2026-10-14 10:00:01 ERROR second\n",
    )
    .unwrap();
    let dir = TempDir::new("crash-store");
    let w = worker();
    let store = w.open_store(&dir.0, Profile::default_profile(), true, None).unwrap();
    store.open(std::slice::from_ref(&logs.0)).unwrap().wait().unwrap();
    assert_eq!(store.summary().unwrap().total, 2);
    // Typed errors come back as they were.
    assert!(matches!(store.remove_source(SourceId(999)), Err(StoreError::NotFound(_))));
    let bad_regex = ReadQuery::first(
        debrief_core::ports::Filter {
            text: "(".into(),
            regex: true,
            ..Default::default()
        },
        500,
    );
    assert!(
        matches!(store.read(&bad_regex), Err(StoreError::Invalid(_))),
        "{:?}",
        store.read(&bad_regex)
    );
    // The worker dies: the next call fails (retryable) or already runs on a new worker; then all is back.
    let pid = w.status().pid.unwrap();
    end_by_identity(pid);
    std::thread::sleep(Duration::from_millis(200));
    match store.summary() {
        Ok(s) => assert_eq!(s.total, 2),
        Err(e) => assert!(e.is_retryable(), "{e}"),
    }
    let back = store.summary().unwrap();
    assert_eq!(back.total, 2, "the restarted worker reopened the store");
    assert_ne!(w.status().pid, Some(pid));
    assert!(w.status().restarts >= 1);
    // A second store in the same worker.
    let other = TempDir::new("crash-other");
    let second = w.open_store(&other.0, Profile::default_profile(), true, None).unwrap();
    assert_eq!(second.summary().unwrap().total, 0);
    assert_eq!(w.worker_status().unwrap().stores, 2);
    w.shutdown();
}

#[test]
fn a_project_exported_through_the_worker_opens_without_its_logs() {
    let logs = TempDir::new("project-logs");
    std::fs::write(
        logs.0.join("a.log"),
        "2026-10-14 10:00:00 INFO first
2026-10-14 10:00:01 ERROR second
2026-10-14 10:00:02 WARN third
",
    )
    .unwrap();
    let home = TempDir::new("project-home");
    let dir = home.0.join("incident.debrief");
    let w = worker();
    let store = w.open_store(&dir, Profile::default_profile(), true, None).unwrap();
    store.open(std::slice::from_ref(&logs.0)).unwrap().wait().unwrap();
    let manifest = debrief_core::package::ProjectManifest {
        name: "Incident".into(),
        ..Default::default()
    };
    let saved = store.save_project(&manifest).unwrap();
    assert_eq!(saved.roots.len(), 1, "the opened folder is remembered for refresh");
    let archive = home.0.join("incident.debriefz");
    assert!(store.export_project(&saved, &archive).unwrap() > 0);
    store.close();
    drop(logs);
    // The archive opens in a new folder, without the log files.
    let unpacked = TempDir::new("project-open");
    let (opened, m) = w.open_project(&archive, &unpacked.0, Profile::default_profile(), None).unwrap();
    assert_eq!(m.name, "Incident");
    assert!(opened.store_dir().starts_with(std::fs::canonicalize(&unpacked.0).unwrap()));
    assert_eq!(opened.summary().unwrap().total, 3);
    // The folder opens in place too.
    let (in_place, _) = w.open_project(&dir, &unpacked.0, Profile::default_profile(), None).unwrap();
    assert_eq!(in_place.summary().unwrap().total, 3);
    // Something that is not a project is refused with a message.
    let bogus = home.0.join("bogus.debriefz");
    std::fs::write(&bogus, b"not a zip").unwrap();
    assert!(matches!(
        w.open_project(&bogus, &unpacked.0, Profile::default_profile(), None),
        Err(StoreError::Invalid(_))
    ));
    w.shutdown();
}

#[test]
fn a_worker_that_starts_again_removes_the_unfinished_export_of_the_killed_one() {
    let (home, store_dir, out) = (TempDir::new("part-home"), TempDir::new("part-store"), TempDir::new("part-out"));
    let line = "2026-10-14 10:00:00 INFO a request was handled\n";
    std::fs::write(home.0.join("app.log"), line.repeat(400_000)).unwrap();
    let mut cfg = confined(env!("CARGO_BIN_EXE_debrief-store-worker"));
    cfg.part_notes = Some(home.0.join("notes"));
    let w = StoreWorker::new(cfg).unwrap();
    let store = w.open_store(&store_dir.0, Profile::default_profile(), true, None).unwrap();
    store.open(&[home.0.join("app.log")]).unwrap().wait().unwrap();
    let request = debrief_core::api::ExportRequest {
        query: Default::default(),
        format: "csv".into(),
        path: out.0.join("events.csv").to_string_lossy().into_owned(),
        descending: false,
        redact: false,
        overwrite: false,
    };
    let unfinished = || -> Vec<PathBuf> {
        let all = std::fs::read_dir(&out.0).unwrap().map(|e| e.unwrap().path());
        all.filter(|p| p.extension().is_some_and(|e| e == "part")).collect()
    };
    std::thread::scope(|s| {
        let export = s.spawn(|| store.export(&request).is_ok());
        paddock_testkit::wait_until("the export to begin", || !unfinished().is_empty() || export.is_finished());
        kill_and_wait(&w);
        export.join().unwrap()
    });
    if unfinished().is_empty() {
        paddock_testkit::not_measured!("the export was over before the worker was killed", "give it more events");
    }
    assert_eq!(store.summary().unwrap().total, 400_000, "a new worker answers");
    paddock_testkit::wait_until("the unfinished export to go", || unfinished().is_empty());
    w.shutdown();
}

/// Ends the worker `pid` as a crash would: by identity (pid plus start time), verified to be a child of this test process, so
/// a pid handed on to another process is never signalled (rule 53, ER-14).
fn end_by_identity(pid: u32) {
    let id = paddock_testkit_start::recorded::child_of_this_test(pid).expect_running("the worker");
    assert_eq!(paddock_proc::end(id), paddock_proc::Ending::Ended);
}

/// Kills the worker process (as a crash would).
fn kill(w: &StoreWorker) -> u32 {
    let pid = w.status().pid.unwrap();
    end_by_identity(pid);
    pid
}

/// Kills the worker and returns once it has ended. The signal is asynchronous: until the process is gone it can still
/// answer a call (a busy machine stretches that window), so a test that asks "which worker answers now?" waits here.
/// `waitid` with `WNOWAIT` blocks until the child (the worker is this process's child) has exited and leaves it
/// unreaped, so the supervisor still collects its exit status; `ECHILD` means the supervisor reaped it already.
fn kill_and_wait(w: &StoreWorker) {
    let pid = kill(w);
    #[cfg(unix)]
    {
        let id = libc::id_t::try_from(pid).unwrap();
        // SAFETY: a zeroed siginfo_t is a valid out-parameter for waitid.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        loop {
            // SAFETY: plain system call on our own child with a valid out-pointer.
            let r = unsafe { libc::waitid(libc::P_PID, id, &mut info, libc::WEXITED | libc::WNOWAIT) };
            if r == 0 {
                break;
            }
            let e = std::io::Error::last_os_error();
            match e.raw_os_error() {
                Some(libc::EINTR) => continue,
                // Already reaped (the supervisor noticed the exit first): it is gone either way.
                Some(libc::ECHILD) => break,
                _ => panic!("waitid on the worker failed: {e}"),
            }
        }
    }
    #[cfg(not(unix))]
    let _ = pid;
}

/// Which files were not read is known after the worker was started again. Else a text would be "not in the logs" that stands in one of them.
#[test]
fn a_worker_that_starts_again_still_knows_which_files_were_not_read() {
    let logs = TempDir::new("unread-logs");
    std::fs::write(logs.0.join("a.log"), "2026-10-14 10:00:00 INFO a\n").unwrap();
    std::fs::write(logs.0.join("b.bin"), [0u8, 159, 146, 150, 0, 1, 2, 3]).unwrap();
    let dir = TempDir::new("unread-store");
    let w = worker();
    let store = w.open_store(&dir.0, Profile::default_profile(), true, None).unwrap();
    store.open(std::slice::from_ref(&logs.0)).unwrap().wait().unwrap();
    let unread = store.summary().unwrap().unrecognized;
    assert_eq!(unread.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(), ["b.bin"]);
    kill_and_wait(&w);
    // The first call says that the worker is gone, and the next one starts it.
    let again = match store.summary() {
        Ok(s) => s,
        Err(e) => {
            assert!(e.is_retryable(), "{e}");
            store.summary().unwrap()
        }
    };
    assert_eq!(again.unrecognized, unread);
    match debrief_core::ports::in_logs::in_logs(&store, "nothing of this") {
        debrief_core::ports::in_logs::InLogs::NotKnown(why) => assert!(why.contains("files that were not read: 1"), "{why}"),
        other => panic!("{other:?}"),
    }
    w.shutdown();
}

#[test]
fn a_worker_killed_mid_import_or_mid_query_fails_the_call_and_recovers() {
    let logs = TempDir::new("killed-logs");
    for (i, from) in log_samples().iter().enumerate() {
        copy_dir(from, &logs.0.join(format!("s{i}")));
    }
    let dir = TempDir::new("killed-store");
    let w = worker();
    let store = w.open_store(&dir.0, Profile::default_profile(), true, None).unwrap();
    // Mid-import: the import job fails (retryable), it never hangs.
    let session = store.open(std::slice::from_ref(&logs.0)).unwrap();
    // Kill once the import is under way (or already over): a condition on the session, not a guessed time.
    paddock_testkit::wait_until("the import to start", || session.is_finished() || session.progress().running);
    let pid = kill(&w);
    match session.wait() {
        Ok(_) => {} // finished before the kill landed
        Err(e) => assert!(e.is_retryable(), "{e}"),
    }
    // The store reopens on the new worker, with whatever the import had committed (or nothing).
    let deadline = Instant::now() + Duration::from_secs(30);
    let summary = loop {
        match store.summary() {
            Ok(s) => break s,
            Err(e) if e.is_retryable() && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => panic!("{e}"),
        }
    };
    assert_ne!(w.status().pid, Some(pid));
    // Importing again completes.
    store.open(std::slice::from_ref(&logs.0)).unwrap().wait().unwrap();
    let total = store.summary().unwrap().total;
    assert!(total > 10_000 && total >= summary.total, "{total}");
    // Mid-query: a long analysis on another thread fails (retryable) or finishes; the next call works.
    let s2 = store.clone();
    let running = std::thread::spawn(move || {
        s2.patterns(&debrief_core::api::QueryRequest { query: Default::default() })
            .map(|_| ())
    });
    std::thread::sleep(Duration::from_millis(30));
    kill(&w);
    match running.join().unwrap() {
        Ok(()) => {}
        Err(e) => assert!(e.is_retryable(), "{e}"),
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match store.summary() {
            Ok(s) => {
                assert_eq!(s.total, total, "nothing lost");
                break;
            }
            Err(e) if e.is_retryable() && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => panic!("{e}"),
        }
    }
    w.shutdown();
}

/// Waits for the import, also of a store whose worker has just been ended: then the first call says so, and the next one starts it.
fn reads_again(store: &debrief_store_worker::RemoteStore) {
    let session = match store.reload() {
        Ok(s) => s,
        Err(e) => {
            assert!(e.is_retryable(), "{e}");
            store.reload().unwrap()
        }
    };
    session.wait().unwrap();
}

/// The files of the store, by name.
fn names(store: &debrief_store_worker::RemoteStore) -> Vec<String> {
    let sources = store.summary().unwrap().sources;
    let mut names: Vec<String> = sources
        .iter()
        .map(|s| Path::new(&s.path).file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// A folder with `a.log` and `b.log`, opened, and `b.log` removed from it.
fn one_of_two_removed(w: &StoreWorker, dir: &Path, logs: &Path) -> debrief_store_worker::RemoteStore {
    for name in ["a.log", "b.log"] {
        std::fs::write(logs.join(name), format!("2026-10-14 10:00:00 INFO {name}\n")).unwrap();
    }
    let store = w.open_store(dir, Profile::default_profile(), true, None).unwrap();
    store.open(&[logs.to_path_buf()]).unwrap().wait().unwrap();
    assert_eq!(names(&store), ["a.log", "b.log"]);
    let sources = store.summary().unwrap().sources;
    let b = sources.iter().find(|s| s.path.ends_with("b.log")).unwrap().id;
    store.remove_source(SourceId(b)).unwrap();
    store
}

#[test]
fn a_store_whose_worker_broke_off_still_knows_its_folder_and_what_was_removed_from_it() {
    let (dir, logs) = (TempDir::new("broke-off"), TempDir::new("broke-off-logs"));
    let w = worker();
    let store = one_of_two_removed(&w, &dir.0, &logs.0);
    kill_and_wait(&w);
    std::fs::write(logs.0.join("c.log"), "2026-10-14 10:00:01 INFO c.log\n").unwrap();
    reads_again(&store);
    assert_eq!(names(&store), ["a.log", "c.log"], "the new file, and not the removed one");
    w.shutdown();
}

#[test]
fn a_folder_is_read_again_by_the_next_worker_when_the_first_one_broke_off() {
    let (dir, logs) = (TempDir::new("right-after"), TempDir::new("right-after-logs"));
    std::fs::write(logs.0.join("a.log"), "2026-10-14 10:00:00 INFO a.log\n").unwrap();
    let w = worker();
    let store = w.open_store(&dir.0, Profile::default_profile(), true, None).unwrap();
    let _session = store.open(std::slice::from_ref(&logs.0)).unwrap();
    kill_and_wait(&w);
    reads_again(&store);
    assert_eq!(names(&store), ["a.log"]);
    w.shutdown();
}

#[test]
fn a_store_that_is_opened_again_gets_its_lists_back() {
    use debrief_core::ports::OpenedFiles;
    let (dir, logs) = (TempDir::new("again"), TempDir::new("again-logs"));
    let first = worker();
    drop(one_of_two_removed(&first, &dir.0, &logs.0));
    first.shutdown();
    std::fs::write(logs.0.join("c.log"), "2026-10-14 10:00:01 INFO c.log\n").unwrap();
    let folder = std::fs::canonicalize(&logs.0).unwrap();
    let files = OpenedFiles {
        removed: vec![folder.join("b.log")],
        roots: vec![folder],
        ..OpenedFiles::default()
    };
    let second = worker();
    let store = second.reopen_store(&dir.0, Profile::default_profile(), None, files).unwrap();
    reads_again(&store);
    assert_eq!(names(&store), ["a.log", "c.log"]);
    // And it still has them when this worker breaks off.
    kill_and_wait(&second);
    std::fs::write(logs.0.join("d.log"), "2026-10-14 10:00:02 INFO d.log\n").unwrap();
    reads_again(&store);
    assert_eq!(names(&store), ["a.log", "c.log", "d.log"]);
    second.shutdown();
}

/// A person chose the time window. A worker that starts again reads no other time than before.
#[test]
fn a_store_that_is_opened_again_reads_the_same_time() {
    let (dir, logs) = (TempDir::new("window-again"), TempDir::new("window-again-logs"));
    let log = |name: &str| {
        std::fs::write(
            logs.0.join(name),
            format!("2026-10-14 10:00:00 INFO {name}\n2026-10-15 10:00:00 INFO {name}\n"),
        )
    };
    let w = worker();
    let store = w.open_store(&dir.0, Profile::default_profile(), true, None).unwrap();
    // 15 October 2026, 00:00 UTC.
    let window = debrief_core::ingest::ImportWindow::new(Some(1_792_022_400_000), None);
    store.set_import_window(&window.unwrap().unwrap()).unwrap();
    log("a.log").unwrap();
    store.open(std::slice::from_ref(&logs.0)).unwrap().wait().unwrap();
    assert_eq!(store.summary().unwrap().total, 1);
    kill_and_wait(&w);
    log("b.log").unwrap();
    reads_again(&store);
    assert_eq!((names(&store).len(), store.summary().unwrap().total), (2, 2));
    w.shutdown();
}

#[test]
fn a_store_that_was_cleared_does_not_get_its_old_files_back() {
    let (dir, logs) = (TempDir::new("cleared"), TempDir::new("cleared-logs"));
    let w = worker();
    let store = one_of_two_removed(&w, &dir.0, &logs.0);
    store.clear().unwrap();
    kill_and_wait(&w);
    reads_again(&store);
    assert_eq!(names(&store), [] as [&str; 0]);
    w.shutdown();
}

#[test]
fn a_store_open_in_another_worker_is_locked_with_a_typed_error() {
    let dir = TempDir::new("locked-store");
    let first = worker();
    let _held = first.open_store(&dir.0, Profile::default_profile(), true, None).unwrap();
    let second = worker();
    let failure = second
        .open_store(&dir.0, Profile::default_profile(), false, None)
        .err()
        .expect("the catalog is locked");
    assert!(matches!(&failure, StoreError::Locked(_)), "{failure:?}");
    assert!(failure.is_retryable());
    second.shutdown();
    first.shutdown();
}

/// Settings ▸ Performance (ADR 0031): the worker starts with the tuning it is given, and a change reaches its next
/// start (here after a crash) without a new client.
#[test]
fn the_worker_starts_with_its_tuning_and_the_next_start_takes_a_changed_one() {
    let mut cfg = confined(env!("CARGO_BIN_EXE_debrief-store-worker"));
    let first = StoreTuning {
        parse_threads: Some(2),
        duck_threads: Some(3),
        memory_limit_mb: Some(160),
        ..StoreTuning::default()
    };
    cfg.tuning = first.clone();
    let w = StoreWorker::new(cfg).unwrap();
    let dir = TempDir::new("tuning");
    let store = w.open_store(&dir.0, Profile::default_profile(), true, None).unwrap();
    assert_eq!(w.worker_status().unwrap().tuning, first);
    let second = StoreTuning {
        duck_threads: Some(1),
        allocator_background_threads: Some(false),
        ..StoreTuning::default()
    };
    let mut launch = w.launch_settings();
    assert_eq!(launch.tuning, first);
    launch.tuning = second.clone();
    launch.memory_mode = MemoryMode::Low;
    w.set_launch(launch);
    assert_eq!(w.worker_status().unwrap().tuning, first, "a running worker keeps its values");
    // Only once the killed worker is gone: before that it may still answer with its old values.
    kill_and_wait(&w);
    // The first call finds the worker dead (unless something noticed before); the next one starts it again, with the
    // new values, and the store reopens.
    let status = match w.worker_status() {
        Ok(s) => s,
        Err(_) => w.worker_status().expect("the worker starts again"),
    };
    assert_eq!((status.tuning, status.memory_mode), (second, MemoryMode::Low));
    assert_eq!(store.summary().unwrap().total, 0);
}

/// The Store pane over the worker (ADR 0030): reports, memory with the worker's process, maintenance, and SQL
/// console runs that are refused, answered and cancelled across the process boundary.
#[test]
fn the_store_pane_reaches_the_worker() {
    use debrief_core::ports::{Console, Inspect, Maintain, MaintenanceAction, SegmentsRequest, SqlPageRequest, SqlRequest};
    let dir = TempDir::new("pane");
    let w = worker();
    let store = w.open_store(&dir.0, Profile::default_profile(), true, None).unwrap();
    let samples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/serilog-clef");
    let report = store.open(&[samples]).unwrap().wait().unwrap();
    let overview = store.store_overview().unwrap();
    assert_eq!(overview.events, report.events as u64);
    let segments = store.store_segments(&SegmentsRequest::default()).unwrap();
    assert!(segments.is_complete());
    assert_eq!(segments.parts().0.len() as u64, overview.segments);
    assert!(!store.store_fields().unwrap().fields.parts().0.is_empty());
    assert_eq!(store.store_index().unwrap().events, overview.events);
    let memory = store.store_memory().unwrap();
    let worker = memory.worker.expect("the worker fills in its process");
    assert_eq!(Some(worker.pid), w.status().pid);
    assert!(worker.rss_bytes > 0 && !worker.low_memory);
    assert!(store
        .maintain(MaintenanceAction::ClearCachedAnalyses)
        .unwrap()
        .message
        .starts_with("Cleared"));
    let sql = |text: &str| SqlRequest {
        sql: text.into(),
        ..SqlRequest::default()
    };
    let n = store.sql_run(&sql("SELECT count(*) FROM events")).unwrap();
    assert_eq!(n.rows.parts().0[0][0], report.events as u64);
    assert!(matches!(store.sql_run(&sql("ATTACH 'x' AS y")), Err(StoreError::Query(_))));
    let many = store.sql_run(&sql("SELECT * FROM range(2000)")).unwrap();
    let page = store
        .sql_page(&SqlPageRequest {
            result: many.result,
            offset: 1500,
        })
        .unwrap();
    assert_eq!(page.parts().0.len(), 500);
    let control = debrief_core::ql::QueryControl::new();
    let c = control.clone();
    let cancel = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        c.cancel();
    });
    let started = Instant::now();
    let out = control.scope(|| store.sql_run(&sql("SELECT count(*) FROM range(1000000000000) a WHERE a.range % 7 = 3")));
    cancel.join().unwrap();
    assert!(matches!(out, Err(StoreError::Cancelled)), "{out:?}");
    assert!(started.elapsed() < Duration::from_secs(20));
    assert_eq!(
        store.sql_run(&sql("SELECT 7")).unwrap().rows.parts().0[0][0],
        7,
        "the console works after a cancel"
    );
}

/// Warming up starts the worker before any store call (the app's first query does not wait for the start), once.
#[test]
fn warm_up_starts_the_worker_before_the_first_call() {
    use debrief_ipc::supervisor::ChildState;
    let w = worker();
    assert_eq!(w.status().state, ChildState::Stopped, "a new worker starts on demand");
    w.warm_up().unwrap();
    let status = w.status();
    assert_eq!(status.state, ChildState::Running);
    let pid = status.pid;
    w.warm_up().unwrap();
    assert_eq!(w.status().pid, pid, "a running worker is kept");
    let dir = TempDir::new("store");
    w.open_store(&dir.0, Profile::default_profile(), true, None).unwrap();
    assert_eq!(w.status().pid, pid, "the first store call uses the warmed-up worker");
    w.shutdown();
}

/// A worker that cannot start says why, without panicking.
#[test]
fn warm_up_reports_a_worker_that_cannot_start() {
    let w = StoreWorker::new(WorkerConfig::new("/nonexistent/debrief-store-worker", None)).unwrap();
    assert!(w.warm_up().is_err());
}

/// What the worker computes counts as work, so the call waits for as long as it takes: nothing moves but its processor time. (That
/// computing has no limit is in the tables beside `waiting::moved` and `worker_patience`. In Debrief a worker may stand still for twice
/// `paddock_proc::STALL`, which are 10 minutes; only tests set less, with a switch.)
#[cfg(debug_assertions)] // the hold is not compiled into a release build
#[test]
fn a_long_statement_is_waited_for() {
    let (w, store, dir) = held("long");
    let worker = paddock_proc::ProcessId::of(w.status().pid.unwrap()).expect("the worker runs");
    std::fs::write(dir.0.join("query"), "computes").unwrap();
    let (tx, ended) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(QueryControl::new().scope(|| store.overview(&anything())).map(drop));
    });
    reaches("query", &dir, &ended);
    let used = || Progress {
        io_bytes: 0,
        ..paddock_proc::tree_progress(worker).expect("the worker runs")
    };
    let (mut looked, mut before) = (Instant::now(), used());
    wait_beside(&ended, "a look sees that the worker computes", || {
        if looked.elapsed() < ONE_LOOK {
            return false;
        }
        let (now, passed) = (used(), looked.elapsed());
        let works = debrief_ipc::waiting::moved(before, now, passed);
        (looked, before) = (Instant::now(), now);
        works
    });
    std::fs::remove_file(dir.0.join("query")).unwrap();
    let answer = ended
        .recv_timeout(paddock_testkit::HANG_GUARD)
        .expect("the call ends with its work");
    assert!(answer.is_ok(), "{answer:?}");
    assert_eq!(worker.presence(), paddock_proc::Presence::Running);
}

/// As often as Debrief looks at a worker.
#[cfg(debug_assertions)]
const ONE_LOOK: Duration = Duration::from_secs(1);

/// The project's file is a pipe that nobody writes to, so the worker waits for it and does nothing at all. It is ended, and the next call
/// gets a fresh one.
#[cfg(unix)]
#[test]
fn a_worker_that_stands_still_is_ended() {
    let (w, store, dir, sooner) = impatient("still");
    let pid = w.status().pid.unwrap();
    let worker = paddock_proc::ProcessId::of(pid).expect("the worker runs");
    let pipe = dir.0.join("project.zip");
    let made = paddock_proc::command("mkfifo").arg(&pipe).status().unwrap();
    assert!(made.success());
    sooner.set(STANDS_STILL);
    let error = w
        .open_project(&pipe, &dir.0.join("opened"), Profile::default_profile(), None)
        .err()
        .expect("nothing was opened")
        .to_string();
    assert!(error.contains("it was ended, because it stood still for "), "{error}");
    paddock_testkit::wait_until("the worker has ended", || worker.presence() == paddock_proc::Presence::Gone);
    sooner.set(None);
    let next = store.summary().unwrap();
    assert_eq!(next.total, 0);
    assert_ne!(w.status().pid, Some(pid));
}

/// A query hangs, while the threads beside it go on looking for its progress and for a Cancel. The worker is ended all the same.
#[cfg(debug_assertions)] // the hold is not compiled into a release build
#[test]
fn a_query_that_stands_still_is_ended_although_its_threads_look_around() {
    let (w, store, dir, sooner) = impatient("hangs");
    let pid = w.status().pid.unwrap();
    std::fs::write(dir.0.join("query"), "").unwrap();
    let (tx, ended) = std::sync::mpsc::channel();
    let asks = store.clone();
    std::thread::spawn(move || {
        let _ = tx.send(QueryControl::new().scope(|| asks.overview(&anything())).map(drop));
    });
    reaches("query", &dir, &ended);
    sooner.set(STANDS_STILL);
    let error = ended.recv_timeout(paddock_testkit::HANG_GUARD).expect("the call is given up");
    sooner.set(None);
    let error = error.unwrap_err().to_string();
    assert!(error.contains("it was ended, because it stood still for "), "{error}");
    std::fs::remove_file(dir.0.join("query")).unwrap();
    assert!(QueryControl::new().scope(|| store.overview(&anything())).is_ok());
    assert_ne!(w.status().pid, Some(pid));
}

/// What the threads beside a hanging query use in half a minute, in a worker that nobody gives up: in no look what counts as work.
#[cfg(debug_assertions)]
#[test]
fn the_threads_beside_a_query_use_less_than_what_counts_as_work() {
    let (w, store, dir) = held("ticks");
    let worker = paddock_proc::ProcessId::of(w.status().pid.unwrap()).expect("the worker runs");
    std::fs::write(dir.0.join("query"), "").unwrap();
    let control = QueryControl::new();
    let asks = control.clone();
    let (tx, ended) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(asks.scope(|| store.overview(&anything())).map(drop));
    });
    reaches("query", &dir, &ended);
    let used = || paddock_proc::tree_progress(worker).expect("the worker runs");
    // What the worker still does because it has just started is no part of it: the half minute begins
    // again with a look that saw work.
    let (mut looked, mut before) = (Instant::now(), used());
    let (mut looks, mut sum, mut largest, mut above) = (0, 0, 0, Vec::new());
    paddock_testkit::wait_until("the worker did nothing for half a minute", || {
        if looked.elapsed() >= ONE_LOOK {
            let (now, passed) = (used(), looked.elapsed());
            let step = now.cpu_micros - before.cpu_micros;
            if debrief_ipc::waiting::moved(Progress { io_bytes: 0, ..before }, Progress { io_bytes: 0, ..now }, passed) {
                above.push(step);
                (looks, sum, largest) = (0, 0, 0);
            } else {
                (looks, sum, largest) = (looks + 1, sum + step, largest.max(step));
            }
            (looked, before) = (Instant::now(), now);
        }
        looks >= 30
    });
    w.shutdown();
    let answer = ended
        .recv_timeout(paddock_testkit::HANG_GUARD)
        .expect("the call ends with its worker");
    assert!(answer.is_err(), "{answer:?}");
    if sum == 0 {
        paddock_testkit::not_measured!("the system counted no processor time for the threads beside a query");
    }
    println!("the threads beside a query used {sum} microseconds in {looks} seconds, {largest} at most in one look; looks that counted as work before that: {above:?}");
}

/// The worker starts again and hangs while it opens the store of a query. The Cancel of the query ends the wait.
#[cfg(debug_assertions)]
#[test]
fn a_cancel_is_heard_while_the_worker_opens_the_store() {
    let (w, store, dir) = held("opens");
    w.shutdown();
    std::fs::write(dir.0.join("open"), "").unwrap();
    let control = QueryControl::new();
    let (tx, ended) = std::sync::mpsc::channel();
    let asks = control.clone();
    std::thread::spawn(move || {
        let _ = tx.send(store.run_query_with(&anything(), &asks).map(drop));
    });
    reaches("open", &dir, &ended);
    control.cancel();
    let answer = ended
        .recv_timeout(paddock_testkit::HANG_GUARD)
        .expect("the query ends after its Cancel");
    assert_eq!(answer, Err(StoreError::Cancelled));
}

/// A store that closes while its import runs in the worker cancels it first: nothing is imported, and the worker has the store free again.
#[cfg(debug_assertions)]
#[test]
fn an_import_ends_when_its_store_closes() {
    let (w, store, dir) = held("closes");
    let logs = TempDir::new("closes-logs");
    let log = logs.0.join("app.log");
    std::fs::write(&log, "2026-10-14 09:00:00 [INF] one event\n").unwrap();
    let (order, held) = (dir.0.join("import"), dir.0.join("import-held"));
    std::fs::write(&order, "computes").unwrap();
    let session = store.open(&[log]).unwrap();
    paddock_testkit::wait_until("the import begins", || held.exists());
    store.close();
    std::fs::remove_file(&order).unwrap();
    // Whoever opens the folder now gets the same store for as long as the import has it.
    let again = w.open_store(&dir.0, Profile::default_profile(), false, None).unwrap();
    let busy = || matches!(again.remove_source(SourceId(u32::MAX)), Err(StoreError::Busy(_)));
    let imported = paddock_testkit::wait_for("the import to end", || (!busy()).then(|| again.summary().unwrap().total));
    assert_eq!(imported, 0, "the import was cancelled before its first file");
    drop(session);
}

/// The worker has come to `place` and is held there (`hold_for_tests`).
#[cfg(debug_assertions)]
fn reaches(place: &str, dir: &TempDir, call: &std::sync::mpsc::Receiver<Result<(), StoreError>>) {
    wait_beside(call, &format!("the worker is held at {place}"), || {
        dir.0.join(format!("{place}-held")).exists()
    });
}

/// Waits for `what` while `call` goes on. A call that ends before says so at once, with its answer.
#[cfg(debug_assertions)]
fn wait_beside(call: &std::sync::mpsc::Receiver<Result<(), StoreError>>, what: &str, mut seen: impl FnMut() -> bool) {
    paddock_testkit::wait_until(what, || {
        if let Ok(answer) = call.try_recv() {
            panic!("waiting for \"{what}\", but the call has ended: {answer:?}");
        }
        seen()
    });
}

fn anything() -> debrief_core::api::QueryRequest {
    debrief_core::api::QueryRequest {
        query: debrief_core::query::Query::default(),
    }
}

/// The switch for [`held`]'s worker, and how long it may stand still once the test has used it. That time is the matter itself: the worker
/// has to be ended when it is over. While a worker starts and opens its store, Debrief's own patience holds.
fn impatient(tag: &str) -> (StoreWorker, debrief_store_worker::RemoteStore, TempDir, Sooner) {
    let sooner = Sooner::new();
    let (w, store, dir) = held_with(tag, Some(sooner));
    (w, store, dir, sooner)
}

// conformance: expiry-under-test — the worker that stands still runs out of it
const STANDS_STILL: Option<Duration> = Some(Duration::from_secs(2));

/// An empty store in a worker that may stand still for as long as in Debrief. The test can make it stand still by a file in the store's
/// folder (`hold_for_tests`).
fn held(tag: &str) -> (StoreWorker, debrief_store_worker::RemoteStore, TempDir) {
    held_with(tag, None)
}

fn held_with(tag: &str, sooner: Option<Sooner>) -> (StoreWorker, debrief_store_worker::RemoteStore, TempDir) {
    let mut cfg = confined(env!("CARGO_BIN_EXE_debrief-store-worker"));
    cfg.patience.sooner = sooner;
    let dir = TempDir::new(tag);
    cfg.env.push(("DEBRIEF_HOLD".into(), dir.0.display().to_string()));
    let w = StoreWorker::new(cfg).unwrap();
    let store = w.open_store(&dir.0, Profile::default_profile(), true, None).unwrap();
    (w, store, dir)
}
