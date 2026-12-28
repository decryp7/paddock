use super::*;
use devkit_next::{Finding, Kind, Pause};

const NOW: i64 = 1_798_423_200;
const MIN: i64 = 60;

fn folder(dir: &tempfile::TempDir) -> Folder {
    Folder {
        dir: dir.path().join("next"),
    }
}

fn running(pid: u32) -> Process {
    let id = ProcessId::of(pid).unwrap();
    Process {
        pid,
        started: id.started().as_micros(),
    }
}

/// This program, which runs.
fn me() -> Process {
    running(std::process::id())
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
        may: Fact::Is(true),
    }
}

fn red() -> Judged {
    let kind = Kind::Red { entry: 7, run: 50 };
    Judged {
        findings: vec![Finding { kind, since: None }],
        ..Judged::default()
    }
}

/// The holder is judged by the system, and what changed is there for the next program.
#[test]
fn the_place_goes_to_somebody_else_when_its_process_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    let folder = folder(&dir);
    assert_eq!(folder.place(), Ok(None));
    // It ran before this program got its number.
    assert_eq!(folder.change(&asker("tide", gone()), Event::Here, NOW), Ok(Answer::Mine));
    assert_eq!(folder.change(&asker("neap", me()), Event::Asked, NOW + 5), Ok(Answer::Mine));
    let held = folder.place().unwrap().unwrap();
    assert_eq!((held.session.as_str(), held.process, held.since), ("neap", me(), NOW + 5));
    let before = std::fs::read(folder.dir.join(PLACE)).unwrap();
    let other = asker("tide", gone());
    assert_eq!(folder.change(&other, Event::Asked, NOW + 9), Ok(Answer::Others));
    assert_eq!(std::fs::read(folder.dir.join(PLACE)).unwrap(), before);
    // The same process. On Linux two programs can read its start a moment differently.
    let mut near = me();
    near.started += if cfg!(target_os = "linux") { 1_000 } else { 0 };
    let paused = folder.change(&asker("neap", near), Event::Paused(Pause::Limit), NOW + 9);
    assert_eq!(paused, Ok(Answer::Mine));
    let held = folder.place().unwrap().unwrap();
    assert_eq!((held.process, held.paused), (me(), Some(Pause::Limit)));
}

/// Two that ask at once: one gets the place, and the other sees it.
#[test]
fn a_change_waits_for_the_one_before_it() {
    let dir = tempfile::tempdir().unwrap();
    let folder = folder(&dir);
    std::fs::create_dir_all(&folder.dir).unwrap();
    let lock = folder.dir.join("place.lock");
    let held = LockWait::new(&lock, "a test").take(&mut |_| ()).unwrap();
    std::thread::scope(|s| {
        let second = s.spawn(|| folder.change(&asker("neap", gone()), Event::Asked, NOW));
        // Written by whoever holds the lock, however late the second one comes.
        let first = Place {
            session: "tide".into(),
            process: me(),
            since: NOW,
            watcher: None,
            paused: None,
            jobs: None,
        };
        folder.write(PLACE, &first.render().unwrap()).unwrap();
        drop(held);
        assert_eq!(second.join().unwrap(), Ok(Answer::Others));
    });
}

#[test]
fn a_damaged_file_is_put_aside_and_named_and_one_of_another_version_stays() {
    let dir = tempfile::tempdir().unwrap();
    let folder = folder(&dir);
    std::fs::create_dir_all(&folder.dir).unwrap();
    let (place, record) = (folder.dir.join(PLACE), folder.dir.join(RECORD));
    let judge = || folder.watch().unwrap().unwrap().look(&red(), CheckIn::Off, NOW, NOW);
    for (path, name) in [(&place, PLACE), (&record, RECORD)] {
        for text in ["{", "", "\u{0}"] {
            std::fs::write(path, text).unwrap();
            if name == PLACE {
                assert!(folder.place().unwrap_err().contains("damaged"));
                let took = folder.change(&asker("tide", me()), Event::Here, NOW);
                assert_eq!(took, Ok(Answer::Mine));
            } else {
                assert_eq!(judge().1, None);
            }
            assert_eq!(std::fs::read_to_string(folder.damaged(name)).unwrap(), text);
        }
        let newer = r#"{"format": 2}"#;
        std::fs::write(path, newer).unwrap();
        let why = match name {
            PLACE => folder.change(&asker("tide", me()), Event::Here, NOW).unwrap_err(),
            _ => judge().1.unwrap(),
        };
        assert!(why.contains("another version"), "{why}");
        assert_eq!(std::fs::read_to_string(path).unwrap(), newer);
    }
    assert_eq!(folder.aside(), Ok(vec![folder.damaged(PLACE), folder.damaged(RECORD)]));
    // A whole one that is as long as a file may be, and one that is longer.
    std::fs::remove_file(&place).unwrap();
    folder.change(&asker("tide", me()), Event::Here, NOW).unwrap();
    let mut long = std::fs::read(&place).unwrap();
    long.resize(MOST as usize, b' ');
    std::fs::write(&place, &long).unwrap();
    assert!(folder.place().unwrap().is_some());
    long.push(b' ');
    std::fs::write(&place, long).unwrap();
    assert!(folder.place().unwrap_err().contains("damaged"));
}

/// The record goes on from one watcher to the next, and only one watches at a time.
#[test]
fn the_next_watcher_knows_what_was_said() {
    let dir = tempfile::tempdir().unwrap();
    let folder = folder(&dir);
    let said = |watch: &Watch<'_>, minute: i64| {
        let (due, why) = watch.look(&red(), CheckIn::Off, NOW, NOW + minute * MIN);
        assert_eq!(why, None);
        due.findings.len()
    };
    let first = folder.watch().unwrap().unwrap();
    assert!(folder.watch().unwrap().is_none());
    assert_eq!([said(&first, 0), said(&first, 5)], [0, 1]);
    drop(first);
    let second = folder.watch().unwrap().unwrap();
    assert_eq!([said(&second, 6), said(&second, 124), said(&second, 125)], [0, 0, 1]);
}

/// Then a finding could be said again and again, so only the check-in is left, and somebody hears why.
#[test]
fn without_a_record_only_the_check_in_is_left() {
    let dir = tempfile::tempdir().unwrap();
    let folder = folder(&dir);
    let every = CheckIn::parse("30m").unwrap();
    let watch = folder.watch().unwrap().unwrap();
    watch.look(&red(), every, NOW, NOW);
    // Neither read nor written.
    let record = folder.dir.join(RECORD);
    std::fs::rename(&record, dir.path().join("moved")).unwrap();
    std::fs::create_dir(&record).unwrap();
    for minute in [5, 31] {
        let (due, why) = watch.look(&red(), every, NOW, NOW + minute * MIN);
        assert_eq!((due.findings.len(), due.check_in), (0, minute == 31), "{minute}");
        assert!(why.unwrap().contains(RECORD));
    }
}
