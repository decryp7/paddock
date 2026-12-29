use super::*;
use devkit_next::{Finding, Kind, Pause};
use std::cell::Cell;
use std::path::PathBuf;

const NOW: i64 = 1_798_423_200;
const MIN: i64 = 60;
const EARLIER: i64 = NOW - 10;
const LATER: i64 = NOW - 9;

const WHOLE: Machine = Machine {
    person: Duration::ZERO,
    ..REAL
};

impl Folder {
    /// A folder whose processes all run, for the tests of the watcher.
    pub(crate) fn for_test(dir: &Path) -> Folder {
        Folder {
            dir: dir.to_path_buf(),
            machine: Machine {
                presence: |_| Presence::Running,
                ..WHOLE
            },
        }
    }

    /// Another program writes something else into the place.
    pub(crate) fn damage_for_test(&self) {
        std::fs::write(self.dir.join(PLACE), "{").unwrap();
    }
}

fn folder_in(dir: &tempfile::TempDir, machine: Machine) -> Folder {
    let dir = dir.path().join("next");
    std::fs::create_dir_all(&dir).unwrap();
    Folder { dir, machine }
}

/// This program, which runs.
fn me() -> Process {
    let id = ProcessId::of(std::process::id()).unwrap();
    Process {
        pid: id.pid(),
        started: id.started().as_micros(),
    }
}

/// The program that had this one's number before.
fn gone() -> Process {
    let me = me();
    Process {
        started: me.started - 3_600_000_000,
        ..me
    }
}

fn asker(session: &str, process: Process) -> Asker {
    Asker {
        session: session.into(),
        process,
        at: Some(LATER),
        may: Fact::Is(true),
    }
}

/// "tide" in this program is watched, and paused.
fn held() -> Place {
    Place {
        session: "tide".into(),
        process: me(),
        since: NOW - 900,
        last: EARLIER,
        watcher: None,
        paused: Some(Pause::Limit),
        failed: None,
        jobs: None,
    }
}

fn turn() -> Event {
    Event::TurnEnded {
        helpers: Fact::Is(1),
        jobs: Some(0),
        watcher: me(),
    }
}

fn change(folder: &Folder, asker: &Asker, event: Event) -> Result<Answer, String> {
    folder.change(asker, event, &|| NOW, &mut |_| ())
}

fn may() -> Result<(), String> {
    Ok(())
}

fn red() -> Judged {
    let kind = Kind::Red { entry: 7, run: 50 };
    Judged {
        findings: vec![Finding { kind, since: None }],
        ..Judged::default()
    }
}

/// Each state of the file with each event. The holder is "tide" in this program; the other one is "neap" in another process.
///
/// `M` the place is the asker's, `O` another's, `F` free, `-` overtaken, `x` it may not, `?` not known, `!` an error, which has to say why. After
/// anything but `M` the file is as it was before. Three times: the asker may be watched, may not, and nobody knows.
#[test]
fn every_event_in_every_state_of_the_file() {
    #[derive(Clone, Copy, PartialEq)]
    enum State {
        Missing,
        Holds(&'static str, i64),
        Text(&'static str, &'static str),
        Folder,
        Locked,
        Unwritable,
        DamagedUnwritable,
        Unseen,
    }
    use State::*;
    let month = LATER + 30 * 86_400;
    // The events: the holder's turn ends, another's turn ends, the holder pauses, another asks, another wants it, the holder's turn fails.
    let rows = [
        (Missing, ["MMFMMF", "xxFxxF", "??F??F"]),
        (Holds("in time", EARLIER), ["MOMOMM", "MOMOxM", "MOMO?M"]),
        (Holds("something later was told", LATER + 1), ["-O-O--"; 3]),
        (Holds("the clock was ahead", month), ["MOMOMM", "MOMOxM", "MOMO?M"]),
        (Text("damaged", "{"), ["!!!!M!", "!!!!x!", "!!!!?!"]),
        (Text("empty", ""), ["!!!!M!", "!!!!x!", "!!!!?!"]),
        (Text("older", r#"{"format":0}"#), ["MMFMMF", "xxFxxF", "??F??F"]),
        (Text("newer", r#"{"format":2}"#), ["!!!!!!"; 3]),
        (Folder, ["!!!!!!"; 3]),
        // The end of a turn and a pause wait until the lock is free.
        (Locked, ["MOM!!M"; 3]),
        (Unwritable, ["!O!O!!", "!O!Ox!", "!O!O?!"]),
        (DamagedUnwritable, ["!!!!!!", "!!!!x!", "!!!!?!"]),
        (Unseen, ["M?M?MM", "M?M?xM", "M?M??M"]),
    ];
    let may = [Fact::Is(true), Fact::Is(false), Fact::NotKnown("claude gave no list")];
    let rows = rows
        .iter()
        .flat_map(|(state, columns)| may.iter().zip(columns).map(|(may, expected)| (*state, may, *expected)));
    let events = [
        ("tide", turn()),
        ("neap", turn()),
        ("tide", Event::Paused(Pause::Stopped)),
        ("neap", Event::Asked),
        ("neap", Event::Here),
        ("tide", Event::Failed),
    ];
    for (state, may, expected) in rows {
        for ((session, event), expected) in events.iter().zip(expected.chars()) {
            let dir = tempfile::tempdir().unwrap();
            let folder = folder_in(
                &dir,
                Machine {
                    presence: if state == Unseen { |_| Presence::Unknown } else { REAL.presence },
                    write: if matches!(state, Unwritable | DamagedUnwritable) {
                        |_, _| Err("full".into())
                    } else {
                        REAL.write
                    },
                    ..WHOLE
                },
            );
            let file = folder.dir.join(PLACE);
            let name = match state {
                Missing => "missing",
                Holds(name, _) | Text(name, _) => name,
                Folder => "a folder",
                Locked => "locked",
                Unwritable => "can't be written",
                DamagedUnwritable => "damaged, and can't be written",
                Unseen => "nobody knows whether the holder runs",
            };
            let before = match state {
                Missing | Folder => None,
                Text(_, text) => Some(text.to_string()),
                DamagedUnwritable => Some("{".into()),
                Holds(_, last) => Some(Place { last, ..held() }.render().unwrap()),
                Locked | Unwritable | Unseen => Some(held().render().unwrap()),
            };
            if let Some(text) = &before {
                std::fs::write(&file, text).unwrap();
            }
            if state == Folder {
                std::fs::create_dir(&file).unwrap();
            }
            let process = if *session == "tide" { me() } else { gone() };
            let who = Asker {
                may: may.clone(),
                ..asker(session, process)
            };
            let what = format!("{name}: {session} {event:?} {may:?}");
            let answer = if state == Locked {
                let lock = folder.dir.join("place.lock");
                let lock = LockWait::new(&lock, "a test").take(&mut |_| ()).unwrap();
                std::thread::scope(|s| {
                    let (tx, rx) = std::sync::mpsc::channel();
                    let waits = s.spawn({
                        let (folder, who, event) = (&folder, &who, event.clone());
                        move || {
                            let done = folder.change(who, event, &|| NOW, &mut |said| tx.send(said.to_string()).unwrap());
                            drop(tx);
                            done
                        }
                    });
                    // It says whom it waits for, or it has given up. Only then does the lock get free.
                    let said = rx.recv();
                    assert!(said.is_ok() || expected == '!', "{what}");
                    drop(lock);
                    waits.join().unwrap()
                })
            } else {
                change(&folder, &who, event.clone())
            };
            let found = match &answer {
                Ok(Answer::Mine) => 'M',
                Ok(Answer::Others) => 'O',
                Ok(Answer::Free) => 'F',
                Ok(Answer::Overtaken) => '-',
                Ok(Answer::NotKnown(_)) => '?',
                Ok(Answer::MayNot) => 'x',
                Err(why) => {
                    assert!(why.len() > 20, "{what}: {why}");
                    '!'
                }
            };
            assert_eq!(found, expected, "{what}: {answer:?}");
            if expected == 'M' {
                let after = folder.place().unwrap().unwrap();
                assert_eq!((after.session.as_str(), after.process), (*session, process), "{what}");
            } else if let Some(before) = before {
                assert_eq!(std::fs::read_to_string(&file).unwrap(), before, "{what}");
            }
            let aside = matches!(name, "damaged" | "empty") && expected == 'M';
            let expected = if aside {
                vec![folder.dir.join("place.json.damaged")]
            } else {
                vec![]
            };
            assert_eq!(folder.aside(), Ok(expected), "{what}");
        }
    }
}

/// Whoever waits for the lock may read what happened after the wait began. That is no time in the future.
#[test]
fn the_time_is_read_when_the_wait_is_over() {
    let dir = tempfile::tempdir().unwrap();
    let folder = folder_in(&dir, WHOLE);
    let lock = folder.dir.join("place.lock");
    let lock = LockWait::new(&lock, "a test").take(&mut |_| ()).unwrap();
    let now = std::sync::atomic::AtomicI64::new(NOW);
    std::thread::scope(|s| {
        let (tx, rx) = std::sync::mpsc::channel();
        let (folder, now) = (&folder, &now);
        let late = s.spawn(move || {
            let now = || now.load(std::sync::atomic::Ordering::SeqCst);
            folder.change(&asker("tide", me()), turn(), &now, &mut |said| tx.send(said.to_string()).unwrap())
        });
        rx.recv().unwrap();
        // Two minutes later the person pressed Esc, which is told first.
        let paused = Place {
            last: NOW + 2 * MIN,
            paused: Some(Pause::Stopped),
            ..held()
        };
        folder.write(PLACE, &paused.render().unwrap()).unwrap();
        now.store(NOW + 3 * MIN, std::sync::atomic::Ordering::SeqCst);
        drop(lock);
        assert_eq!(late.join().unwrap(), Ok(Answer::Overtaken));
        assert_eq!(folder.place(), Ok(Some(paused)));
    });
}

/// The table asks for the presence through the folder, and this is what each answer means.
#[test]
fn only_a_certain_end_frees_the_place() {
    assert_eq!(runs(Presence::Running), Fact::Is(true));
    assert_eq!(runs(Presence::Gone), Fact::Is(false));
    assert!(runs(Presence::Unknown).not_known().is_some());
}

/// The holder is judged by the system, and what changed is there for the next program.
#[test]
fn the_place_goes_to_somebody_else_when_its_process_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    let folder = folder_in(&dir, WHOLE);
    assert_eq!(folder.place(), Ok(None));
    // It ran before this program got its number.
    assert_eq!(change(&folder, &asker("tide", gone()), Event::Here), Ok(Answer::Mine));
    assert_eq!(change(&folder, &asker("neap", me()), Event::Asked), Ok(Answer::Mine));
    let held = folder.place().unwrap().unwrap();
    assert_eq!((held.session.as_str(), held.process, held.since), ("neap", me(), NOW));
    // The same process. On Linux two programs can read its start a moment differently.
    let mut near = me();
    near.started += if cfg!(target_os = "linux") { 1_000 } else { 0 };
    let paused = change(&folder, &asker("neap", near), Event::Paused(Pause::Limit));
    assert_eq!(paused, Ok(Answer::Mine));
    let held = folder.place().unwrap().unwrap();
    assert_eq!((held.process, held.paused), (me(), Some(Pause::Limit)));
}

/// Two that ask at once: one gets the place, and the other sees it.
#[test]
fn a_change_waits_for_the_one_before_it() {
    let dir = tempfile::tempdir().unwrap();
    let folder = folder_in(&dir, WHOLE);
    let lock = folder.dir.join("place.lock");
    let lock = LockWait::new(&lock, "a test").take(&mut |_| ()).unwrap();
    std::thread::scope(|s| {
        let second = s.spawn(|| change(&folder, &asker("neap", gone()), turn()));
        // Written by whoever holds the lock, however late the second one comes.
        folder.write(PLACE, &held().render().unwrap()).unwrap();
        drop(lock);
        assert_eq!(second.join().unwrap(), Ok(Answer::Others));
    });
}

#[test]
fn a_whole_file_that_is_too_long_is_damaged() {
    let dir = tempfile::tempdir().unwrap();
    let folder = folder_in(&dir, WHOLE);
    let mut long = held().render().unwrap().into_bytes();
    long.resize(MOST as usize, b' ');
    std::fs::write(folder.dir.join(PLACE), &long).unwrap();
    assert!(folder.place().unwrap().is_some());
    long.push(b' ');
    std::fs::write(folder.dir.join(PLACE), long).unwrap();
    assert!(folder.place().unwrap_err().contains("damaged"));
}

/// The record goes on from one watcher to the next, and only one watches at a time.
#[test]
fn the_next_watcher_knows_what_was_said() {
    let dir = tempfile::tempdir().unwrap();
    let folder = folder_in(&dir, WHOLE);
    let said = |watch: &Watch<'_>, minute: i64| {
        let (outcome, wrong) = watch.look(&red(), CheckIn::Off, NOW, NOW + minute * MIN, &may);
        assert_eq!(wrong, None);
        matches!(outcome, Outcome::Say(due) if due.findings.len() == 1)
    };
    let first = folder.watch().unwrap().unwrap();
    assert!(folder.watch().unwrap().is_none());
    assert_eq!([said(&first, 0), said(&first, 5)], [false, true]);
    drop(first);
    let second = folder.watch().unwrap().unwrap();
    assert_eq!([said(&second, 6), said(&second, 124), said(&second, 125)], [false, false, true]);
}

/// Somebody asks whether the session may be woken only when something is due, and before it stands as said. What begins while a question is open
/// is counted from then.
#[test]
fn what_may_not_be_said_now_is_due_again() {
    let dir = tempfile::tempdir().unwrap();
    let folder = folder_in(&dir, WHOLE);
    let watch = folder.watch().unwrap().unwrap();
    let asked = Cell::new(0);
    let look = |minute: i64, open: bool| {
        let may = || {
            asked.set(asked.get() + 1);
            if open { Err("a question is open".to_string()) } else { Ok(()) }
        };
        let mut judged = red();
        if minute >= 6 {
            let kind = Kind::Red { entry: 8, run: 51 };
            judged.findings.push(Finding { kind, since: None });
        }
        watch.look(&judged, CheckIn::Off, NOW, NOW + minute * MIN, &may).0
    };
    assert_eq!((look(0, true), asked.get()), (Outcome::Nothing, 0));
    for minute in [5, 6, 7] {
        let Outcome::NotNow(due, why) = look(minute, true) else {
            panic!("{minute}");
        };
        assert_eq!((due.findings.len(), why.as_str()), (1, "a question is open"));
    }
    let Outcome::Say(due) = look(11, false) else {
        panic!("nothing is said");
    };
    assert_eq!(due.findings.len(), 2);
    assert_eq!((look(12, false), asked.get()), (Outcome::Nothing, 4));
}

/// Without a record a finding could be said every minute, so only the check-in is left, and somebody hears why. One damage costs one waking.
#[test]
fn what_is_left_when_the_record_cannot_be_used() {
    let every = CheckIn::parse("30m").unwrap();
    // The record, whether it can be written, whether the red run is said at 5 minutes and what is wrong then
    let rows: [(Option<&str>, bool, bool, &str); 6] = [
        (None, true, true, ""),
        (Some(r#"{"format":0}"#), true, true, "older"),
        (Some("{"), true, true, "damaged"),
        (Some(r#"{"format":2}"#), true, false, "newer"),
        (Some("a folder"), true, false, RECORD),
        (None, false, false, "full"),
    ];
    for (text, writes, says, expected) in rows {
        let dir = tempfile::tempdir().unwrap();
        let write = if writes {
            REAL.write
        } else {
            |_: &Path, _: &str| Err("full".into())
        };
        let folder = folder_in(&dir, Machine { write, ..WHOLE });
        let file: PathBuf = folder.dir.join(RECORD);
        match text {
            Some("a folder") => std::fs::create_dir(&file).unwrap(),
            Some(text) => std::fs::write(&file, text).unwrap(),
            None => {}
        }
        let watch = folder.watch().unwrap().unwrap();
        let look = |minute: i64| watch.look(&red(), every, NOW, NOW + minute * MIN, &may);
        let first = look(0).1.unwrap_or_default();
        assert!(first.contains(expected) && first.is_empty() == expected.is_empty(), "{first}");
        for minute in [5, 6, 31] {
            let (outcome, wrong) = look(minute);
            assert_eq!(wrong.is_some(), !says, "{text:?} {minute}");
            let due = match outcome {
                Outcome::Say(due) => due,
                Outcome::Nothing => Due::default(),
                other => panic!("{other:?}"),
            };
            let findings = usize::from(says && minute == 5);
            assert_eq!((due.findings.len(), due.check_in), (findings, minute == 31), "{text:?} {minute}");
        }
        // Damaged once more, while the first one lies beside it.
        if text == Some("{") {
            std::fs::write(&file, "}").unwrap();
            let (outcome, wrong) = look(60);
            let Outcome::Say(due) = outcome else {
                panic!("the check-in is left");
            };
            assert!(due.findings.is_empty() && due.check_in);
            assert!(wrong.unwrap().contains("second time"));
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "}");
        }
    }
}

/// In a worktree `.git` is a file, and nobody may take a look below it for "nobody is watched".
#[test]
fn a_git_that_fails_is_no_folder() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("tree");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join(".git"), "gitdir: /nowhere/at/all\n").unwrap();
    // The test's own state folder stands in the environment and would answer for git.
    let said = crate::git::common_dir(&root);
    assert!(!said.unwrap_err().is_empty());
}

/// Both logs together stay small, and nothing of the last half goes away.
#[test]
fn a_long_log_makes_room_and_an_entry_is_one_line() {
    let dir = tempfile::tempdir().unwrap();
    let folder = folder_in(&dir, WHOLE);
    let (log, old) = (folder.dir.join("log.txt"), folder.dir.join("log.txt.old"));
    let lines = |path: &Path| std::fs::read_to_string(path).unwrap().lines().count();
    std::fs::write(&old, "from last month\n").unwrap();
    // 500 KiB.
    std::fs::write(&log, format!("{}\n", "x".repeat(511_999))).unwrap();
    folder.log(NOW, "begins\nto watch").unwrap();
    assert_eq!((lines(&log), lines(&old)), (2, 1));
    let last = folder.last_line(None).unwrap().unwrap();
    assert!(last.ends_with("] begins | to watch"), "{last}");
    folder.log(NOW, "ends").unwrap();
    assert_eq!((lines(&log), lines(&old)), (1, 2));
    assert!(std::fs::read_to_string(&old).unwrap().starts_with('x'));
}

#[test]
fn the_last_line_is_one_that_says_something() {
    let stopped =
        "dev: building\n./dev: line 4: 70480 Terminated: 15          ( cd x; if true; then\n    sleep 3; sleep 20;\nfi; sleep 5 )\n";
    let rows = [
        ("", None),
        ("\n)\n", None),
        (stopped, Some("./dev: line 4: 70480 Terminated: 15          ( cd x; if true; then")),
        ("dev: building\n    try 1: rustc\n", Some("dev: building")),
        // Cut in the middle.
        ("dev: building\nerror: could not co", Some("error: could not co")),
        ("all is wel", Some("all is wel")),
    ];
    let dir = tempfile::tempdir().unwrap();
    let folder = folder_in(&dir, WHOLE);
    assert_eq!(folder.heard(), Ok(None));
    for (text, line) in rows {
        std::fs::write(folder.dir.join("hook.err"), text).unwrap();
        assert_eq!(folder.heard(), Ok(line.map(str::to_string)), "{text}");
    }
}
