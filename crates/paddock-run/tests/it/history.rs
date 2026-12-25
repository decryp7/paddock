//! How long rows ran: the file's limits, damage in it, and its move from an older folder.
use crate::helpers::*;
use paddock_run::history::{History, KEEP_PER_ROW, Line, MAX_LINES, trimmed};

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
        h.expected_secs("clippy apps/dyno").unwrap(),
        Some(3.0),
        "the 30 s run is older than the last three"
    );
    assert_eq!(
        h.expected_secs("nothing").unwrap(),
        None,
        "no history is not quick"
    );
    assert_eq!(h.len().unwrap(), 4);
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
        h.expected_secs("clippy apps/dyno").unwrap(),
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
    assert_eq!(h.len().unwrap(), MAX_LINES);
    assert_eq!(
        h.expected_secs("row-0").unwrap(),
        None,
        "the oldest went first"
    );
    assert_eq!(
        h.expected_secs("row-20").unwrap(),
        None,
        "21 lines had to go"
    );
    assert_eq!(h.expected_secs("row-21").unwrap(), Some(2.0));
    assert_eq!(
        h.expected_secs("last").unwrap(),
        Some(2.0),
        "the newest stays"
    );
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
    assert_eq!(h.expected_secs("x").unwrap(), None, "no file");
    std::fs::write(h.path(), "garbage\n1\t2\n\t\t\nx\ty\tz\n").unwrap();
    assert_eq!(h.expected_secs("z").unwrap(), None);
    std::fs::write(h.path(), vec![b'a'; 300 * 1024]).unwrap();
    let why = h.expected_secs("a").unwrap_err().to_string();
    assert!(why.contains("damaged or not ours"), "{why}");
    // It is not written anew with one line either: what it holds may be read another time.
    let why = h.record(&"b".into(), 5.0, 1).unwrap_err().to_string();
    assert!(why.contains("Next: remove it"), "{why}");
    assert_eq!(std::fs::metadata(h.path()).unwrap().len(), 300 * 1024);
    std::fs::remove_file(h.path()).unwrap();
    // A key with a tab or a line break cannot forge a line.
    h.record(&"a\tb\nc".into(), 5.0, 1).unwrap();
    assert_eq!(h.len().unwrap(), 1);
}

/// The state folder moved, and an older tree still writes to the earlier one: every line of it goes on here, none twice, and the earlier file
/// is left as it was.
#[test]
fn the_history_goes_on_from_the_earlier_folder_without_loss_and_adds_nothing_twice() {
    let rig = Rig::new();
    let old = rig.root().join("old");
    std::fs::create_dir_all(&old).unwrap();
    let file = old.join(paddock_run::history::EARLIER_FILE);
    let before =
        "1000\t400\tlockfile crates\n1001\t9000\tclippy crates\n1001\t9000\tclippy tools\n";
    std::fs::write(&file, before).unwrap();
    let mut cfg = rig.cfg();
    cfg.root = rig.root().join("new");
    cfg.earlier = vec![old.clone(), rig.root().join("never-there")];
    let h = History::of(&cfg);
    assert_eq!(
        h.expected_secs("lockfile crates").unwrap(),
        Some(0.4),
        "read before anything is written"
    );
    h.record(&"a".into(), 1.0, 1002).unwrap();
    h.record(&"b".into(), 1.0, 1003).unwrap();
    let own = |cfg: &paddock_run::config::Config| {
        std::fs::read_to_string(cfg.root.join(paddock_run::history::FILE)).unwrap()
    };
    assert_eq!(own(&cfg), format!("{before}1002\t1000\ta\n1003\t1000\tb\n"));
    // An older tree writes again: the line comes over, in its place.
    std::fs::write(&file, format!("{before}1002\t7000\tlate\n")).unwrap();
    h.record(&"c".into(), 1.0, 1004).unwrap();
    assert_eq!(h.len().unwrap(), 7);
    assert_eq!(own(&cfg).matches("\tlate\n").count(), 1);
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        format!("{before}1002\t7000\tlate\n")
    );
    // One that is there and cannot be read is not known, and not nothing. The new line is kept, and who writes it hears of the other file.
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let before = own(&cfg);
    let said = [
        h.expected_secs("a").unwrap_err(),
        h.len().unwrap_err(),
        h.record(&"d".into(), 1.0, 1005).unwrap_err(),
    ];
    for why in said.map(|why| why.to_string()) {
        assert!(why.contains(&file.display().to_string()), "{why}");
    }
    assert_eq!(own(&cfg), format!("{before}1005\t1000\td\n"));
    // Control: without the earlier folder a new one starts empty.
    cfg.root = rig.root().join("other");
    cfg.earlier.clear();
    assert!(History::of(&cfg).is_empty().unwrap());
}
