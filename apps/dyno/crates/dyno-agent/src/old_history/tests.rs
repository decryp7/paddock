//! Every history here is made up, in folders of the test. The real one of this computer is never opened (ER-14): the folders of a test know
//! no earlier Dyno but the one that the test gives them.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::rollup::{marks, roll_up};
use crate::store::UNUSUAL_SINCE_KEY;
use dyno_core::history::{HistoryPoint, Tier};
use dyno_core::intel_lists::{ListSource, UserList, UserLists};
use dyno_core::intel_sub::Schedule;
use dyno_core::old_history::{FileBecame, SwitchedOff, TakenFile};
use dyno_core::power::schedule::{Repeat, WakeSchedule};
use dyno_core::settings::Settings;
use dyno_core::time::{HOUR, MINUTE};
use paddock_testkit::TestCommand;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};

const NOW: Timestamp = Timestamp(100 * HOUR);
/// Names the folder that [`the_earlier_dyno_that_goes_on`] writes in.
const WRITES_IN: &str = "DYNO_TEST_OLD_FOLDER";

/// One row in each table, as SQL behind `INSERT INTO`.
const ONE_OF_EACH: [&str; 22] = [
    r#"points VALUES (1, 1000, '{"at":1000}')"#,
    "core_points VALUES (1, 1000, '[]')",
    "app_minutes VALUES (1000, 'Editor', 1.5, 7)",
    "disk_free VALUES ('d', 1000, 10, 5)",
    "events VALUES (1000, 'boot', 'Started')",
    "boots VALUES (1000, 1.5, 2.5)",
    "scores VALUES (1000, 90)",
    "power_events VALUES (1000, 'sleep')",
    "hardware_readings VALUES ('disk', 'd', 1000, '{}')",
    "throttle_episodes VALUES (1000, '{}')",
    "changes VALUES (1000, 'updated', 'Editor', '2')",
    "activity VALUES ('1000-1', 1000, '{}')",
    "alerts VALUES ('a', 1000, '{}')",
    "snapshots VALUES ('s', 1000, '{}', '{}')",
    "issues VALUES ('i', 1000, 'crash', '{}')",
    "baseline VALUES ('editor', 1000, '{}')",
    "baseline_startup VALUES ('editor', 1000)",
    // What the earlier Dyno writes for a planned wake.
    r#"wake_schedules VALUES (5, '{"id":5,"name":"Backup","minuteOfDay":420,"repeat":{"days":{"mask":31}},"stayAwakeMinutes":60,"wakeDevices":[1],"job":"backupCheck","enabled":true,"nextAt":9000,"lastRun":null}')"#,
    r#"alarms VALUES (3, 'lowDisk', 'lowDisk:d', 'active', 1000, '{"id":3,"rule":"lowDisk"}')"#,
    r#"alarm_events (alarm_id, at, kind, data) VALUES (3, 1000, 'raised', '{"alarm":{"id":3}}')"#,
    "recorder_snapshots (at, reason, bytes, data) VALUES (1000, '\"manual\"', 2, '{}')",
    "wol_devices VALUES (1, '{}')",
];

struct Try {
    folder: paddock_testkit::PrivateTemp,
}

impl Try {
    /// An earlier Dyno that has quit, with one row in each table.
    fn new() -> Try {
        let t = Try::without_history();
        let store = t.earlier();
        for row in ONE_OF_EACH {
            store.exec_for_test(&format!("INSERT INTO {row}"));
        }
        t
    }

    fn without_history() -> Try {
        let folder = paddock_testkit::private_tempdir().unwrap();
        // Letters that an address has to spell out.
        std::fs::create_dir_all(folder.path().join("ol d#%ü")).unwrap();
        Try { folder }
    }

    fn old(&self) -> PathBuf {
        self.folder.path().join("ol d#%ü")
    }

    fn earlier(&self) -> Store {
        Store::open(&self.old().join("dyno.db"), Timestamp(1)).unwrap().0
    }

    fn dirs(&self) -> Dirs {
        Dirs::at(self.folder.path().join("new"))
    }

    fn own(&self) -> Store {
        std::fs::create_dir_all(self.dirs().root()).unwrap();
        Store::open(&self.dirs().database(), Timestamp(1)).unwrap().0
    }

    fn take(&self, store: &Store) -> OldHistory {
        take_over(&self.old(), &self.dirs(), store, NOW)
    }

    /// Every file of the earlier Dyno: its bytes and when it was written.
    fn files(&self) -> BTreeMap<String, (Vec<u8>, std::time::SystemTime)> {
        let entries = std::fs::read_dir(self.old()).unwrap();
        entries
            .map(|entry| {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_str().unwrap().to_string();
                (
                    name,
                    (std::fs::read(&path).unwrap(), std::fs::metadata(&path).unwrap().modified().unwrap()),
                )
            })
            .collect()
    }

    /// Their names alone: on Windows nobody can read a file that the earlier Dyno is writing.
    fn names(&self) -> Vec<String> {
        let entries = std::fs::read_dir(self.old()).unwrap();
        let mut names: Vec<_> = entries.map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }
}

fn taken(answer: OldHistory) -> TakenOver {
    match answer {
        OldHistory::TakenOver(taken) => taken,
        other => panic!("{other:?}"),
    }
}

fn not_taken(answer: OldHistory) -> NotTaken {
    match answer {
        OldHistory::Failed(failed) => failed.why,
        other => panic!("{other:?}"),
    }
}

fn rows(store: &Store) -> BTreeMap<String, i64> {
    store.row_counts_for_test().into_iter().collect()
}

fn text(store: &Store, sql: &str) -> String {
    store.connection().query_row(sql, [], |row| row.get(0)).unwrap()
}

fn number(store: &Store, sql: &str) -> i64 {
    store.connection().query_row(sql, [], |row| row.get(0)).unwrap()
}

#[test]
fn measurements_and_notes_come_along_and_the_old_files_are_the_same_bytes_afterwards() {
    let t = Try::new();
    let before = t.files();
    assert_eq!(t.names(), ["dyno.db"]);
    let own = t.own();
    let taken = taken(t.take(&own));
    assert!(t.files() == before, "a file of the earlier Dyno changed");
    assert_eq!((taken.at, taken.until), (NOW, Some(Timestamp(1000))));
    assert_eq!((taken.missing.len(), taken.unknown.len()), (0, 0));
    assert_eq!((taken.wakes, taken.wol_devices), (1, 1));
    assert_eq!(taken.rows.len(), 20);
    assert!(taken.rows.iter().all(|table| table.rows == 1), "{:?}", taken.rows);
    let rows = rows(&own);
    for (table, count) in &rows {
        let stays = table == "wol_devices";
        if table != "meta" {
            assert_eq!(*count, i64::from(!stays), "{table}");
        }
    }
    assert_eq!(rows.len(), 23, "a table that is new needs a decision here");
    // Nothing stays attached.
    assert_eq!(number(&own, "SELECT COUNT(*) FROM pragma_database_list"), 1);
}

#[test]
fn it_is_copied_once() {
    let t = Try::new();
    let own = t.own();
    let first = taken(t.take(&own));
    t.earlier().exec_for_test("INSERT INTO scores VALUES (2000, 91)");
    let again = take_over(&t.old(), &t.dirs(), &own, Timestamp(NOW.0 + HOUR));
    assert_eq!(taken(again), first);
    assert_eq!(rows(&own)["scores"], 1);
    // Also when the earlier Dyno is gone by then.
    std::fs::remove_dir_all(t.old()).unwrap();
    assert_eq!(taken(t.take(&own)), first);
}

/// The other process of [`a_dyno_that_goes_on_writing_keeps_all_its_rows`]; alone it does nothing.
#[test]
fn the_earlier_dyno_that_goes_on() {
    let Some(folder) = std::env::var_os(WRITES_IN) else { return };
    static OVER: AtomicBool = AtomicBool::new(false);
    std::thread::spawn(|| {
        let _ = std::io::stdin().read_to_end(&mut Vec::new());
        OVER.store(true, Ordering::Relaxed);
    });
    let (store, _) = Store::open(&PathBuf::from(folder).join("dyno.db"), Timestamp(1)).unwrap();
    let mut written = 0;
    while !OVER.load(Ordering::Relaxed) {
        store.put_point(Tier::Raw, &point(written)).unwrap();
        written += 1;
        if written == 100 {
            println!("\nwriting");
        }
    }
    drop(store);
    println!("\nwritten {written}");
}

fn point(at: i64) -> HistoryPoint {
    HistoryPoint {
        at: Timestamp(at),
        ..Default::default()
    }
}

#[test]
fn a_dyno_that_goes_on_writing_keeps_all_its_rows() {
    let t = Try::without_history();
    let mut child = TestCommand::new(std::env::current_exe().unwrap())
        .args(["--exact", "old_history::tests::the_earlier_dyno_that_goes_on", "--nocapture"])
        .env(WRITES_IN, t.old())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines().map(Result::unwrap);
    lines.find(|line| line == "writing").expect("it writes");
    let own = t.own();
    let taken = taken(t.take(&own));
    assert_eq!(t.names(), ["dyno.db", "dyno.db-shm", "dyno.db-wal"]);
    drop(child.stdin.take());
    let written: i64 = lines
        .find_map(|line| line.strip_prefix("written ")?.parse().ok())
        .expect("it says how much it wrote");
    assert!(child.wait_with_output().unwrap().status.success());
    // One state of it: every row up to the newest, and none after.
    let copied = number(&own, "SELECT COUNT(*) FROM points");
    assert!((100..=written).contains(&copied), "{copied} of {written}");
    assert_eq!(taken.until, Some(Timestamp(copied - 1)));
    // It closed as always: our reading left nothing behind, and all its rows are there.
    assert_eq!(t.names(), ["dyno.db"]);
    assert_eq!(number(&t.earlier(), "SELECT COUNT(*) FROM points"), written);
}

/// A folder as a hard stop leaves it: the newest rows are only in the file with the changes.
fn stopped_hard() -> Try {
    let running = Try::new();
    let store = running.earlier();
    store.exec_for_test("INSERT INTO scores VALUES (2000, 91)");
    let t = Try::without_history();
    for (name, (bytes, _)) in running.files() {
        std::fs::write(t.old().join(name), bytes).unwrap();
    }
    assert_eq!(t.names(), ["dyno.db", "dyno.db-shm", "dyno.db-wal"]);
    t
}

#[test]
fn what_a_dyno_that_was_stopped_hard_wrote_last_comes_along() {
    let t = stopped_hard();
    let before = t.files();
    let own = t.own();
    taken(t.take(&own));
    assert_eq!(rows(&own)["scores"], 2);
    assert!(t.files() == before, "a file of the earlier Dyno changed");
}

#[test]
fn changes_that_only_the_earlier_dyno_can_read_are_not_left_out_in_silence() {
    let t = stopped_hard();
    std::fs::remove_file(t.old().join("dyno.db-shm")).unwrap();
    let before = t.files();
    let own = t.own();
    assert_eq!(not_taken(t.take(&own)), NotTaken::NotFinished);
    assert!(t.files() == before);
    assert_eq!(rows(&own)["points"], 0);
}

/// The file is read without locks when nobody has it open, so a Dyno that starts and quits meanwhile is seen by a second look.
#[test]
fn a_file_that_changed_while_it_was_read_is_not_kept() {
    let t = Try::new();
    let database = t.old().join("dyno.db");
    let before = look(&database).unwrap();
    // Enough rows that the file grows, whatever the clock of the file system tells.
    let more = "INSERT INTO scores WITH RECURSIVE n(i) AS (SELECT 2000 UNION ALL SELECT i + 1 FROM n WHERE i < 9000) SELECT i, 1 FROM n";
    t.earlier().exec_for_test(more);
    let own = t.own();
    assert_eq!(copy_as(before, &database, &own, NOW, &TakenFiles::default()).unwrap(), None);
    assert_eq!((rows(&own)["scores"], own.meta(DONE).unwrap()), (0, None));
    // The next try sees one state.
    taken(t.take(&own));
    assert_eq!(rows(&own)["scores"], 7002);
}

/// A stop between the two deletes at the end of the earlier Dyno, or somebody who deleted the file.
#[test]
fn a_shared_file_alone_gets_no_second_one_beside_it() {
    let t = Try::new();
    std::fs::write(t.old().join("dyno.db-shm"), [0; 32768]).unwrap();
    let before = t.files();
    taken(t.take(&t.own()));
    assert!(t.files() == before, "{:?}", t.names());
}

/// Nothing there may be written, and nothing has to be.
#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_written_is_enough() {
    use std::os::unix::fs::PermissionsExt;
    for t in [Try::new(), stopped_hard()] {
        let rights = |path: &Path, mode| std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        for name in t.names() {
            rights(&t.old().join(name), 0o400);
        }
        rights(&t.old(), 0o500);
        let answer = t.take(&t.own());
        rights(&t.old(), 0o700);
        taken(answer);
    }
}

#[test]
fn an_old_file_that_is_damaged_stays_where_it_is() {
    for from in [0, 4096] {
        let t = Try::new();
        let file = t.old().join("dyno.db");
        let mut bytes = std::fs::read(&file).unwrap();
        assert!(bytes.len() > 8192);
        bytes[from..].fill(0x5a);
        std::fs::write(&file, bytes).unwrap();
        let before = t.files();
        let own = t.own();
        let answer = t.take(&own);
        assert!(matches!(not_taken(answer), NotTaken::Damaged(_)), "{from}");
        assert!(t.files() == before);
        assert!(rows(&own).iter().all(|(table, rows)| *rows == 0 || table == "meta"));
        assert_eq!(own.meta(DONE).unwrap(), None);
    }
}

#[test]
fn a_newer_old_file_is_refused_with_its_number() {
    let t = Try::new();
    t.earlier().set_meta("schema", "7").unwrap();
    let own = t.own();
    assert_eq!(not_taken(t.take(&own)), NotTaken::Newer(7));
    assert_eq!(rows(&own)["points"], 0);
}

#[test]
fn a_file_without_the_number_of_its_form_is_refused() {
    for sql in [
        "DELETE FROM meta",
        "DROP TABLE meta",
        "UPDATE meta SET value = 'x' WHERE key = 'schema'",
        "ALTER TABLE scores RENAME COLUMN score TO points",
        "DROP TABLE alarms",
    ] {
        let t = Try::new();
        t.earlier().exec_for_test(sql);
        let own = t.own();
        let answer = t.take(&own);
        assert!(matches!(not_taken(answer), NotTaken::OtherForm(_)), "{sql}");
        assert_eq!(rows(&own)["points"], 0);
    }
}

/// Version 1.0.0 has three tables less than 1.1.0.
#[test]
fn a_table_that_the_earlier_dyno_did_not_have_is_named() {
    let t = Try::new();
    t.earlier()
        .exec_for_test("DROP TABLE power_events; DROP TABLE wol_devices; DROP TABLE wake_schedules");
    let taken = taken(t.take(&t.own()));
    assert_eq!(taken.missing, ["power_events"]);
    assert_eq!(taken.rows.len(), 19);
    assert_eq!((taken.wakes, taken.wol_devices), (0, 0));
}

#[test]
fn a_table_that_is_new_is_not_taken_by_itself() {
    let t = Try::new();
    t.earlier()
        .exec_for_test("CREATE TABLE passwords (word TEXT); INSERT INTO passwords VALUES ('x')");
    let own = t.own();
    assert_eq!(taken(t.take(&own)).unknown, ["passwords"]);
    assert!(!rows(&own).contains_key("passwords"));
}

#[test]
fn a_stop_in_the_middle_leaves_nothing() {
    let t = Try::new();
    for row in ONE_OF_EACH.iter().take(21) {
        let table = row.split(' ').next().unwrap();
        let own = Store::memory().unwrap();
        // What became of the files is noted before, and stays.
        let rows = |own| {
            let mut rows = rows(own);
            rows.remove("meta");
            rows
        };
        let before = rows(&own);
        own.exec_for_test(&format!(
            "CREATE TEMP TRIGGER cut AFTER INSERT ON main.{table} BEGIN SELECT RAISE(ABORT, 'cut'); END"
        ));
        let answer = t.take(&own);
        assert!(matches!(&answer, OldHistory::Failed(_)), "{table}: {answer:?}");
        assert_eq!((rows(&own), own.meta(DONE).unwrap()), (before, None), "{table}");
        // The next start copies all of it.
        own.exec_for_test("DROP TRIGGER cut");
        assert_eq!(taken(t.take(&own)).rows.len(), 20);
    }
}

#[test]
fn the_sums_go_on_where_they_were() {
    let t = Try::without_history();
    let store = t.earlier();
    // Three minutes, each with a point every 5 seconds; the first two are summed up.
    for i in 0..36 {
        store.put_point(Tier::Raw, &point(HOUR + i * 5000)).unwrap();
    }
    for minutes in [1, 2] {
        roll_up(&store, Timestamp(HOUR + minutes * MINUTE)).unwrap();
    }
    drop(store);
    let own = t.own();
    taken(t.take(&own));
    for mark in marks() {
        assert!(own.meta(&mark).unwrap().is_some(), "{mark}");
    }
    // Three minutes pass before the next sum: without the mark only the last of them would be summed up.
    roll_up(&own, Timestamp(HOUR + 5 * MINUTE)).unwrap();
    let minutes = own.points(Tier::Minute, Timestamp(0), NOW).unwrap();
    let at: Vec<_> = minutes.iter().map(|p| (p.at.0 - HOUR) / MINUTE).collect();
    assert_eq!(at, [0, 1, 2]);
}

/// Dyno has learned for a while already, and knows it.
#[test]
fn the_time_of_learning_comes_along_and_the_rest_of_the_marks_stays() {
    let t = Try::new();
    let since = [crate::store::FIRST_SEEN_KEY, UNUSUAL_SINCE_KEY, crate::extras::KEY_SINCE];
    for key in since {
        t.earlier().set_meta(key, "500").unwrap();
    }
    for key in ["changes.software", "changes.startup"] {
        t.earlier().set_meta(key, "[]").unwrap();
    }
    for (own_since, expected) in [(None, "500"), (Some("900"), "500"), (Some("100"), "100")] {
        let own = Store::memory().unwrap();
        for key in since {
            if let Some(own_since) = own_since {
                own.set_meta(key, own_since).unwrap();
            }
        }
        taken(t.take(&own));
        for key in since {
            assert_eq!(own.meta(key).unwrap().as_deref(), Some(expected), "{key}");
        }
        assert_eq!(rows(&own)["meta"], 4, "the note that it is done, and these three");
    }
}

/// The first starts could not copy, so this Dyno has a history of its own by now.
#[test]
fn a_later_try_takes_only_what_is_older_than_the_own_history() {
    let t = Try::new();
    let old = t.earlier();
    // The earlier Dyno went on: this row and this mark are from the time that both measured.
    old.exec_for_test("INSERT INTO app_minutes VALUES (6000, 'Editor', 1, 1); INSERT INTO meta VALUES ('rollup.60000', '7')");
    // A second alarm, for a condition that this Dyno has raised too.
    old.exec_for_test(r#"INSERT INTO alarms VALUES (4, 'lowDisk', 'lowDisk:e', 'active', 1001, '{"id":4}')"#);
    old.exec_for_test("INSERT INTO alarm_events (alarm_id, at, kind, data) VALUES (4, 1001, 'raised', '{\"alarm\":{\"id\":4}}')");
    // The alarm of this event is gone already.
    old.exec_for_test("INSERT INTO alarm_events (alarm_id, at, kind, data) VALUES (1, 900, 'raised', 'not json')");
    drop(old);
    let own = t.own();
    own.put_point(Tier::Raw, &point(5000)).unwrap();
    own.exec_for_test(
        r#"INSERT INTO app_minutes VALUES (6000, 'Editor', 2, 2);
        INSERT INTO alarms VALUES (3, 'lowDisk', 'lowDisk:e', 'active', 6000, '{"id":3}');
        INSERT INTO alarm_events (alarm_id, at, kind, data) VALUES (3, 6000, 'raised', 'own');
        INSERT INTO recorder_snapshots (at, reason, bytes, data) VALUES (6000, '"manual"', 2, 'own')"#,
    );
    assert_eq!(taken(t.take(&own)).until, Some(Timestamp(1000)));
    let list = |sql: &str| text(&own, &format!("SELECT group_concat(x, ' ') FROM ({sql})"));
    assert_eq!(
        list("SELECT at || ':' || memory AS x FROM app_minutes ORDER BY at"),
        "1000:7 6000:2"
    );
    // The numbers don't meet, in the row and in its text, and the condition that both raised stands once.
    assert_eq!(
        list("SELECT id || ':' || key || ':' || json_extract(data, '$.id') AS x FROM alarms ORDER BY id"),
        "3:lowDisk:e:3 6:lowDisk:d:6"
    );
    assert_eq!(
        list("SELECT alarm_id || ':' || data AS x FROM alarm_events ORDER BY seq"),
        r#"6:{"alarm":{"id":6}} 4:not json 3:own"#
    );
    // The own one is still the newest.
    assert_eq!(list("SELECT data AS x FROM recorder_snapshots ORDER BY id"), "{} own");
    assert_eq!(own.meta("rollup.60000").unwrap(), None);
}

const EVERYTHING_OFF: [SwitchedOff; 4] = [
    SwitchedOff::StartAtLogin,
    SwitchedOff::SleepWhenIdle,
    SwitchedOff::SleepAtATime,
    SwitchedOff::PlannedWakes,
];

/// The user goes on planning wakes here, so the numbers of both must not meet.
#[test]
fn planned_wakes_come_along_switched_off_and_without_a_time_or_a_device() {
    let t = Try::new();
    let own = t.own();
    let mut here = WakeSchedule {
        name: "Here".into(),
        ..Default::default()
    };
    own.put_wake_schedule(&mut here).unwrap();
    assert_eq!(taken(t.take(&own)).wakes, 1);
    let came = WakeSchedule {
        id: 2,
        name: "Backup".into(),
        minute_of_day: 420,
        repeat: Repeat::Days { mask: 31 },
        stay_awake_minutes: Some(60),
        wake_devices: Vec::new(),
        job: None,
        enabled: false,
        next_at: None,
        last_run: None,
    };
    assert_eq!(own.wake_schedules().unwrap(), [here, came]);
}

#[test]
fn an_alarm_that_was_silenced_stays_silent() {
    for (earlier, here, both, count) in [
        (Some(r#"["a","b"]"#), &[][..], &["a", "b"][..], 2),
        (Some(r#"["a","b"]"#), &["c", "b"], &["c", "b", "a"], 2),
        (None, &["c"], &["c"], 0),
        // The earlier Dyno reads this as none, too.
        (Some("junk"), &["c"], &["c"], 0),
    ] {
        let t = Try::new();
        if let Some(earlier) = earlier {
            t.earlier().set_meta("alarm.mutedRules", earlier).unwrap();
        }
        let own = t.own();
        let here: Vec<_> = here.iter().map(|rule| rule.to_string()).collect();
        own.set_muted_rules(&here).unwrap();
        assert_eq!(taken(t.take(&own)).muted, count, "{earlier:?}");
        assert_eq!(own.muted_rules().unwrap(), both, "{earlier:?}");
    }
}

/// The way that the package expects most: stopped hard, so the first start can only take the files.
#[test]
fn a_second_try_still_says_what_became_of_the_files() {
    let t = stopped_hard();
    let shared = t.old().join("dyno.db-shm");
    let set_away = t.folder.path().join("shm");
    std::fs::rename(&shared, &set_away).unwrap();
    let settings = Settings {
        launch_at_login: true,
        ..Default::default()
    };
    crate::files::save(&t.old().join("settings.json"), &settings).unwrap();
    std::fs::write(t.old().join("benchmarks.json"), "{damaged").unwrap();
    std::fs::write(
        t.old().join("intel-lists.json"),
        r#"{"version":1,"lists":[{"id":"list-1","name":"n","enabled":true,"source":{"url":{"url":"https://lists.example/a?key=x","schedule":"manual"}},"text":""}]}"#,
    )
    .unwrap();
    let own = t.own();
    let OldHistory::Failed(first) = t.take(&own) else { panic!() };
    assert_eq!(first.why, NotTaken::NotFinished);
    assert_eq!(
        (first.files.switched_off.as_slice(), first.files.lists_without_key),
        (&EVERYTHING_OFF[..1], 1)
    );
    // The user has results of his own by now.
    std::fs::write(t.dirs().benchmarks(), "{}").unwrap();
    std::fs::rename(&set_away, &shared).unwrap();
    let second = taken(t.take(&own)).files;
    assert_eq!(second, first.files);
    assert!(
        matches!(
            &second.files[1],
            TakenFile {
                became: FileBecame::Unusable(_),
                ..
            }
        ),
        "{second:?}"
    );
    assert_eq!(own.meta(FILES).unwrap(), None);
}

/// The earlier Dyno puts a file that it can't read aside and begins an empty one.
#[test]
fn an_empty_history_beside_a_damaged_one_does_not_count() {
    let t = Try::without_history();
    std::fs::write(t.old().join("dyno.db"), "damaged").unwrap();
    let (earlier, note) = Store::open(&t.old().join("dyno.db"), Timestamp(7)).unwrap();
    assert!(note.is_some());
    let own = t.own();
    for _ in 0..2 {
        assert_eq!(not_taken(t.take(&own)), NotTaken::SetAside(vec!["dyno.damaged-7".into()]));
    }
    // It has measured again since: that comes along, and the other one is named.
    earlier.put_point(Tier::Raw, &point(900)).unwrap();
    let taken = taken(t.take(&own));
    assert_eq!(
        (taken.until, taken.set_aside),
        (Some(Timestamp(900)), vec!["dyno.damaged-7".into()])
    );
}

/// A backup that the user puts back is taken at the next start.
#[test]
fn a_history_that_could_not_be_read_is_tried_again() {
    let t = Try::new();
    let database = t.old().join("dyno.db");
    let good = std::fs::read(&database).unwrap();
    std::fs::write(&database, "damaged").unwrap();
    let own = t.own();
    assert!(matches!(not_taken(t.take(&own)), NotTaken::Damaged(_)));
    std::fs::write(&database, good).unwrap();
    taken(t.take(&own));
    assert_eq!(rows(&own)["points"], 1);
}

/// The first start failed and the earlier Dyno went on: it saw its programs again, later than this Dyno began.
#[test]
fn a_program_that_the_earlier_dyno_knows_is_not_new() {
    let t = Try::new();
    t.earlier().exec_for_test(
        "UPDATE baseline SET last_seen = 9000; UPDATE baseline_startup SET at = 9000; INSERT INTO baseline VALUES ('both', 1, 'old')",
    );
    let own = t.own();
    own.put_point(Tier::Raw, &point(5000)).unwrap();
    own.exec_for_test("INSERT INTO baseline VALUES ('both', 6000, 'own')");
    taken(t.take(&own));
    assert_eq!(
        text(
            &own,
            "SELECT group_concat(key || ':' || data, ' ') FROM (SELECT * FROM baseline ORDER BY key)"
        ),
        "both:own editor:{}"
    );
    assert_eq!(rows(&own)["baseline_startup"], 1);
}

#[test]
fn what_was_seen_is_noted_for_the_next_start() {
    let t = Try::new();
    let own = t.own();
    let mut answer = t.take(&own);
    assert!(!answer.to_tell().is_empty());
    assert_eq!(seen(&own, &mut answer), Ok(true));
    assert!(answer.to_tell().is_empty());
    assert_eq!(t.take(&own), answer);
    assert_eq!(seen(&own, &mut OldHistory::NoOldDyno), Ok(false));
}

/// The whole way, as at a user's first start: the agent looks before it reads its settings, and the window gets the answer.
#[test]
fn an_agent_starts_with_the_settings_of_the_earlier_dyno() {
    use dyno_core::protocol::{Reply, Request};
    let t = Try::new();
    let mut settings = Settings::default();
    settings.notifications = !settings.notifications;
    crate::files::save(&t.old().join("settings.json"), &settings).unwrap();
    let conn = crate::handlers::Conn {
        detail: Default::default(),
    };
    let start = || {
        let fake = dyno_platform::fake::Fake::new();
        let dirs = t.dirs().with_earlier(t.old());
        crate::agent::Shared::build(dirs, fake.platform(), Box::new(fake.clone()), Box::new(|_| Ok(()))).unwrap()
    };
    let (shared, _sensors, _processes) = start();
    let ask = |shared: &_, request| match crate::handlers::handle(shared, &conn, request, Default::default()) {
        Ok(Reply::OldHistory(answer)) => *answer,
        other => panic!("{other:?}"),
    };
    assert!(!ask(&shared, Request::OldHistory).to_tell().is_empty());
    match crate::handlers::handle(&shared, &conn, Request::Settings, Default::default()) {
        Ok(Reply::Settings(in_force)) => assert_eq!(in_force.notifications, settings.notifications),
        other => panic!("{other:?}"),
    }
    assert!(ask(&shared, Request::OldHistorySeen).to_tell().is_empty());
    drop(shared);
    assert!(ask(&start().0, Request::OldHistory).to_tell().is_empty());
}

/// The earlier Dyno's quiet hours could hold back critical alarms too (roadmap 1968).
#[test]
fn critical_alarms_are_heard_whatever_the_earlier_dyno_was_told() {
    for (quiet, told) in [
        (r#"{"enabled":true,"criticalBypass":false}"#, true),
        (r#"{"enabled":true,"criticalBypass":true}"#, false),
        (r#"{"enabled":true}"#, false),
    ] {
        let t = Try::new();
        std::fs::write(t.old().join("settings.json"), format!(r#"{{"alarms":{{"quiet":{quiet}}}}}"#)).unwrap();
        let taken = taken(t.take(&t.own()));
        assert_eq!(taken.files.critical_heard, told, "{quiet}");
        let own = std::fs::read_to_string(t.dirs().settings()).unwrap();
        assert!(own.contains(r#""startMinute""#) && !own.contains("criticalBypass"), "{own}");
        let says = OldHistory::TakenOver(taken).to_tell();
        assert_eq!(
            says.iter().any(|b| b.what.starts_with("Critical alarms are always announced")),
            told
        );
    }
}

#[test]
fn the_settings_and_the_benchmarks_come_along_and_nothing_starts_by_itself() {
    let t = Try::new();
    let mut settings = Settings {
        launch_at_login: true,
        notifications: false,
        ..Default::default()
    };
    settings.power.idle.enabled = true;
    settings.power.timed.enabled = true;
    settings.power.wake.enabled = true;
    crate::files::save(&t.old().join("settings.json"), &settings).unwrap();
    crate::files::save(&t.old().join("benchmarks.json"), &dyno_core::bench::BenchHistory::default()).unwrap();
    let before = t.files();
    let own_store = t.own();
    let taken = taken(t.take(&own_store));
    let became: Vec<_> = taken.files.files.iter().map(|file| (file.name.as_str(), &file.became)).collect();
    let expected = [
        ("settings.json", &FileBecame::Copied),
        ("benchmarks.json", &FileBecame::Copied),
        ("intel-lists.json", &FileBecame::NotThere),
    ];
    assert_eq!(became, expected);
    assert_eq!(taken.files.switched_off, EVERYTHING_OFF);
    assert!(t.files() == before);
    let (own, warning) = crate::files::load(&t.dirs().settings(), dyno_core::settings::parse);
    assert_eq!(warning, None);
    let mut quiet = settings.normalised();
    quiet.launch_at_login = false;
    quiet.power.idle.enabled = false;
    quiet.power.timed.enabled = false;
    quiet.power.wake.enabled = false;
    assert_eq!(own.unwrap(), quiet);
    assert!(t.dirs().benchmarks().metadata().unwrap().is_file());
}

#[test]
fn settings_that_cannot_be_used_are_named_and_the_own_ones_stay() {
    let became = |t: &Try| {
        let files = taken(t.take(&t.own())).files.files;
        files.into_iter().find(|file| file.name == "settings.json").unwrap().became
    };
    assert_eq!(became(&Try::new()), FileBecame::NotThere);

    let t = Try::new();
    let old = t.old().join("settings.json");
    std::fs::write(&old, "{damaged").unwrap();
    assert!(matches!(became(&t), FileBecame::Unusable(why) if why.contains("damaged")));

    let t = Try::new();
    std::fs::write(t.old().join("settings.json"), "{damaged").unwrap();
    std::fs::write(t.old().join("settings.json.bak"), "{}").unwrap();
    assert_eq!(became(&t), FileBecame::Copied);

    let t = Try::new();
    std::fs::write(t.old().join("settings.json"), " ".repeat(crate::files::MAX_BYTES as usize + 1)).unwrap();
    assert!(matches!(became(&t), FileBecame::Unusable(why) if why.contains("too large")));

    let t = Try::new();
    std::fs::write(t.old().join("settings.json"), "{}").unwrap();
    std::fs::create_dir_all(t.dirs().root()).unwrap();
    std::fs::write(t.dirs().settings(), "own").unwrap();
    assert_eq!(became(&t), FileBecame::OwnKept);
    assert_eq!(std::fs::read(t.dirs().settings()).unwrap(), b"own");
}

#[test]
fn no_earlier_dyno_is_an_answer() {
    let t = Try::without_history();
    assert_eq!(t.take(&t.own()), OldHistory::NoOldDyno);
    std::fs::remove_dir(t.old()).unwrap();
    assert_eq!(t.take(&t.own()), OldHistory::NoOldDyno);
}

#[test]
fn the_lists_of_addresses_come_along_without_a_key_and_the_plugins_are_counted() {
    let t = Try::new();
    let list = |id: &str, url: &str| UserList {
        id: id.into(),
        name: id.into(),
        enabled: true,
        source: ListSource::Url {
            url: url.into(),
            schedule: Schedule::Manual,
        },
        text: String::new(),
    };
    let lists = UserLists {
        lists: vec![
            list("list-1", "https://lists.example/v4.txt"),
            list("list-2", "https://lists.example/v4.txt?key=mine"),
        ],
        allow: "192.0.2.1".into(),
        ..Default::default()
    };
    crate::files::save(&t.old().join("intel-lists.json"), &lists).unwrap();
    for plugin in ["one", "two"] {
        std::fs::create_dir_all(t.old().join("plugins").join(plugin)).unwrap();
        std::fs::write(t.old().join("plugins").join(plugin).join("plugin.toml"), "").unwrap();
    }
    std::fs::create_dir(t.old().join("plugins/empty")).unwrap();
    std::fs::write(t.old().join("plugins/note.txt"), "").unwrap();
    let taken = taken(t.take(&t.own()));
    assert_eq!((taken.files.lists_without_key, taken.files.plugins), (1, Some(2)));
    assert_eq!(taken.files.plugins_go_to, t.dirs().plugins().display().to_string());
    let mut expected = lists;
    expected.lists[1] = list("list-2", "https://lists.example/v4.txt");
    expected.lists[1].enabled = false;
    assert_eq!(crate::intel_centre::load_lists(&t.dirs()), expected);
    let own = std::fs::read_dir(t.dirs().root()).unwrap();
    for file in own.map(|entry| entry.unwrap().path()) {
        let bytes = std::fs::read(&file).unwrap();
        assert!(!bytes.windows(4).any(|part| part == b"mine"), "{}", file.display());
        assert!(!file.ends_with("plugins"));
    }
}

/// A file stands where the plugins' folder should be.
#[test]
fn plugins_that_cannot_be_counted_are_not_none() {
    let t = Try::new();
    std::fs::write(t.old().join("plugins"), "").unwrap();
    assert_eq!(taken(t.take(&t.own())).files.plugins, None);
}

/// A file stands where the folder should be. Windows says "not found" for that.
#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_read_is_not_known() {
    let t = Try::without_history();
    std::fs::remove_dir(t.old()).unwrap();
    std::fs::write(t.old(), "").unwrap();
    assert!(matches!(t.take(&t.own()), OldHistory::NotKnown { .. }));
}

/// An agent of a test or of a developer has a folder that was named for it, and leaves this user's history alone (ER-14).
#[test]
fn an_agent_on_a_named_folder_looks_nowhere() {
    let t = Try::without_history();
    assert_eq!(at_start(&t.dirs(), &t.own(), NOW), OldHistory::NotLooked);
}

#[test]
fn a_note_that_cannot_be_read_is_not_an_empty_one() {
    let t = Try::new();
    let own = t.own();
    own.set_meta(DONE, "junk").unwrap();
    assert!(matches!(not_taken(t.take(&own)), NotTaken::Other(_)));
    assert_eq!(rows(&own)["points"], 0);
}

/// A folder stands where the settings should be, so the system's words alone would not say what can't be read.
#[test]
fn a_file_that_cannot_be_read_is_named() {
    let t = Try::new();
    std::fs::create_dir(t.old().join("settings.json")).unwrap();
    let NotTaken::Other(why) = not_taken(t.take(&t.own())) else {
        panic!()
    };
    assert!(why.starts_with("its file settings.json can't be copied ("), "{why}");
}
