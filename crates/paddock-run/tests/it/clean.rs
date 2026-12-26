//! The clean-up of the run logs against a run in another process, on every system: the log of one that lives is held there by a lock (Unix) or
//! by how the file is open (Windows), and only a second process shows that.

use paddock_run::capture::{Keep, RunLog, clean, record_of, running};
use paddock_run::mask::Secrets;
use paddock_testkit::TestCommand;
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, SystemTime};

const RUNS: &str = "PADDOCK_DEVKIT_RUN_TEST_RUNS";

/// The other process: opens a log and holds it until its input ends, as it does when the test is over in any way.
#[test]
fn the_other_run() {
    let Some(runs) = std::env::var_os(RUNS) else {
        return;
    };
    let stamp = "20261201T000000.000Z";
    let keep = Keep::Masked(Secrets::default());
    let log = RunLog::create(
        "r-1",
        &PathBuf::from(runs),
        &"agent".into(),
        stamp,
        &"x".into(),
        keep,
    )
    .unwrap();
    std::fs::create_dir_all(record_of(log.path())).unwrap();
    println!("\nlog {}", log.path().display());
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
}

#[test]
fn a_log_stays_while_another_process_writes_it_and_goes_when_that_one_is_over() {
    let dir = tempfile::tempdir().unwrap();
    let mut child = TestCommand::new(std::env::current_exe().unwrap())
        .args(["--exact", "clean::the_other_run", "--nocapture"])
        .env(RUNS, dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let log = lines
        .find_map(|l| Some(PathBuf::from(l.unwrap().strip_prefix("log ")?)))
        .expect("the other process says where its log is");
    // clock: data — the time of day the sweep is told
    let later = SystemTime::now() + Duration::from_secs(15 * 24 * 60 * 60);
    let live = || {
        running(dir.path(), &mut HashSet::new())
            .unwrap()
            .found
            .len()
    };
    let cleaned = clean(dir.path(), later);
    assert_eq!((cleaned.logs, cleaned.folders), (0, 0), "{cleaned:?}");
    assert_eq!(cleaned.failed, []);
    assert!(log.try_exists().unwrap() && record_of(&log).try_exists().unwrap());
    assert_eq!(live(), 1);
    drop(child.stdin.take());
    lines.for_each(drop);
    assert!(child.wait().unwrap().success());
    assert_eq!(live(), 0);
    let cleaned = clean(dir.path(), later);
    assert_eq!((cleaned.logs, cleaned.folders), (1, 1), "{cleaned:?}");
    assert!(!log.try_exists().unwrap() && !record_of(&log).try_exists().unwrap());
}
