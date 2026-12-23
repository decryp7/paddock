//! How long rows ran: the file's limits, damage in it, and its move from an older folder.
use crate::helpers::*;
use paddock_throttle::history::{History, KEEP_PER_ROW, Line, MAX_LINES, trimmed};

#[test]
fn the_history_is_bounded_oldest_first_and_a_row_cannot_push_the_others_out() {
    let rig = Rig::new();
    let h = History::new(rig.root());
    // Control: under the limits everything is kept and the expectation is the slowest of the last three.
    for (i, secs) in [30.0, 1.0, 2.0, 3.0].into_iter().enumerate() {
        h.record(&"clippy apps/dyno".into(), secs, 1000 + i as u64)
            .unwrap();
    }
    assert_eq!(
        h.expected_secs("clippy apps/dyno"),
        Some(3.0),
        "the 30 s run is older than the last three"
    );
    assert_eq!(h.expected_secs("nothing"), None, "no history is not quick");
    assert_eq!(h.len(), 4);
    // One row recorded more often than it keeps holds only its newest lines.
    for i in 0..(KEEP_PER_ROW as u64 + 2) {
        h.record(&"busy".into(), 1.0, 2000 + i).unwrap();
    }
    let kept = std::fs::read_to_string(h.path())
        .unwrap()
        .lines()
        .filter(|l| l.ends_with("\tbusy"))
        .count();
    assert_eq!(kept, KEEP_PER_ROW);
    assert_eq!(
        h.expected_secs("clippy apps/dyno"),
        Some(3.0),
        "the busy row did not push the others out"
    );
    // The file over its limit: one record on a file of MAX_LINES + 20 lines leaves MAX_LINES, the oldest gone (the file is seeded in one
    // write; the same rule is walked line by line in `trimmed_keeps_the_newest_per_row_and_overall_oldest_first`).
    let seed: String = (0..(MAX_LINES + 20))
        .map(|i| format!("{}\t2000\trow-{i}\n", 3000 + i))
        .collect();
    std::fs::write(h.path(), seed).unwrap();
    h.record(&"last".into(), 2.0, 9000).unwrap();
    assert_eq!(h.len(), MAX_LINES);
    assert_eq!(h.expected_secs("row-0"), None, "the oldest went first");
    assert_eq!(h.expected_secs("row-20"), None, "21 lines had to go");
    assert_eq!(h.expected_secs("row-21"), Some(2.0));
    assert_eq!(h.expected_secs("last"), Some(2.0), "the newest stays");
    assert!(std::fs::metadata(h.path()).unwrap().len() < 256 * 1024);
}

/// The bounds themselves, on the pure function: no file, so many lines cost nothing (the real-file test above records through the OS a few
/// times only; a Windows runner took over 60 s for the 1,600 atomic rewrites this used to make, run 9373).
#[test]
fn trimmed_keeps_the_newest_per_row_and_overall_oldest_first() {
    // A row far over its limit keeps its newest KEEP_PER_ROW; the other rows are untouched.
    let mut lines: Vec<Line> = vec![(1, 30_000, "clippy".into())];
    lines.extend((0..50).map(|i| (100 + i, 1000, "busy".to_string())));
    let kept = trimmed(lines);
    assert_eq!(kept.iter().filter(|l| l.2 == "busy").count(), KEEP_PER_ROW);
    assert!(
        kept.iter().any(|l| l.2 == "clippy"),
        "a busy row does not push another out"
    );
    assert_eq!(
        kept.iter().filter(|l| l.2 == "busy").map(|l| l.0).min(),
        Some(100 + 50 - KEEP_PER_ROW as u64),
        "the newest of the busy row stay"
    );
    // Many rows: MAX_LINES stay, the oldest go first, the newest stays.
    let lines: Vec<Line> = (0..(MAX_LINES * 3) as u64)
        .map(|i| (3000 + i, 2000, format!("row-{i}")))
        .collect();
    let kept = trimmed(lines);
    assert_eq!(kept.len(), MAX_LINES);
    assert_eq!(
        kept.first().map(|l| l.2.as_str()),
        Some(format!("row-{}", MAX_LINES * 2).as_str())
    );
    assert_eq!(
        kept.last().map(|l| l.2.clone()),
        Some(format!("row-{}", MAX_LINES * 3 - 1))
    );
}

#[test]
fn the_history_reads_damage_as_no_history_and_never_as_quick() {
    let rig = Rig::new();
    let h = History::new(rig.root());
    assert_eq!(h.expected_secs("x"), None, "no file");
    std::fs::write(h.path(), "garbage\n1\t2\n\t\t\nx\ty\tz\n").unwrap();
    assert_eq!(h.expected_secs("z"), None);
    std::fs::write(h.path(), vec![b'a'; 300 * 1024]).unwrap();
    assert_eq!(
        h.expected_secs("a"),
        None,
        "a file over the read limit is not ours"
    );
    // A key with a tab or a line break cannot forge a line.
    h.record(&"a\tb\nc".into(), 5.0, 1).unwrap();
    assert_eq!(h.len(), 1);
}

/// The lock folder (and the history in it) moves where a reboot does not clear it (./dev sets `THROTTLE_DIR=<dev-targets>/throttle`; it was
/// /private/tmp, and every reboot lost the history, so no row was ever quick, 2026-11-25), and the old folder's file is read once: the
/// first record copies its lines over, and the new file is read from then on.
// Unix only: the default folder is derived from HOME and the old folder is a Unix path (LEGACY_ROOT); on Windows the same rules read
// USERPROFILE and the test would model a different host (the tool's tests ran on Unix only before the core moved into this crate).
#[cfg(unix)]
#[test]
fn the_history_moves_with_the_lock_folder_and_reads_the_old_file_once() {
    let rig = Rig::new();
    let old = History::new(rig.root());
    old.record(&"lockfile crates".into(), 0.4, 1000).unwrap();
    let new_dir = rig.root().join("kept");
    let h = History::moved(&new_dir, rig.root());
    assert_eq!(
        h.path(),
        new_dir.join(paddock_throttle::history::FILE).as_path()
    );
    assert_eq!(
        h.expected_secs("lockfile crates"),
        Some(0.4),
        "the old file is read while the new one does not exist"
    );
    h.record(&"clippy crates".into(), 90.0, 1001).unwrap();
    let text = std::fs::read_to_string(h.path()).unwrap();
    assert!(
        text.contains("\tlockfile crates") && text.contains("\tclippy crates"),
        "the old lines came over once: {text}"
    );
    // From now on the old file is not read: a line added there later is not seen.
    old.record(&"only in the old file".into(), 1.0, 1002)
        .unwrap();
    assert_eq!(h.expected_secs("only in the old file"), None);
    // Control: a folder that did not move reads only its own file.
    assert_eq!(
        History::moved(rig.root(), rig.root()).expected_secs("only in the old file"),
        Some(1.0)
    );
    // The lock folder is THROTTLE_DIR; THROTTLE_MOVED_FROM names the old one, and without it only a folder with a history is read (a test's
    // or a CI job's throttle never reads the machine's old folder: Host::none() has none).
    let host = paddock_throttle::places::Host::none();
    let vars = |k: &str| match k {
        "THROTTLE_DIR" => Some(new_dir.display().to_string()),
        "THROTTLE_MOVED_FROM" => Some(rig.root().display().to_string()),
        _ => None,
    };
    let (c, _) = paddock_throttle::config::Config::from_env(&vars, &host);
    assert_eq!(
        (c.root.as_path(), c.moved_from.as_deref()),
        (new_dir.as_path(), Some(rig.root()))
    );
    let (c, _) = paddock_throttle::config::Config::from_env(&|_| None, &host);
    assert_eq!(c.moved_from, None);
    // The old folders throttle names itself (ER-22: no caller repeats them): `<dev-targets>/throttle`, then the legacy folder, when they hold a history.
    let legacy = std::path::Path::new(paddock_throttle::places::LEGACY_ROOT);
    let has = |d: &std::path::Path| d == legacy;
    let with_old = paddock_throttle::places::Host {
        has_history: &has,
        ..paddock_throttle::places::Host::none()
    };
    let default_dir = |k: &str| (k == "HOME").then(|| new_dir.display().to_string());
    let (c, _) = paddock_throttle::config::Config::from_env(&default_dir, &with_old);
    assert_eq!(c.moved_from.as_deref(), Some(legacy));
    let (c, _) = paddock_throttle::config::Config::from_env(&default_dir, &host);
    assert_eq!(
        c.moved_from, None,
        "no old folder with a history on this machine: nothing to read"
    );
    let only_dir = |k: &str| (k == "THROTTLE_DIR").then(|| new_dir.display().to_string());
    assert_eq!(
        paddock_throttle::config::Config::from_env(&only_dir, &with_old)
            .0
            .moved_from,
        None,
        "a folder named in the environment reads no old folder of the machine"
    );
}
