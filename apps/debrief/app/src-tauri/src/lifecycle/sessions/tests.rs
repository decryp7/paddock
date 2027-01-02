use super::*;
use crate::lifecycle::keep::tests::{run, session};
use crate::test_support::TempDir;

fn name_of(file: &Path) -> String {
    ProjectFile::load(file).unwrap().name
}

/// The names of the sessions that this start opens.
fn opens(life: &Lifecycle) -> Vec<String> {
    life.open_last().iter().map(|(_, file)| name_of(file)).collect()
}

/// The names of the sessions that Debrief lists, each with the reason.
fn lists(life: &Lifecycle) -> Vec<(String, NotOpened)> {
    let sessions = life.sessions.as_ref().unwrap();
    let listed = life.listed().unwrap().into_iter();
    listed.map(|(number, why)| (name_of(&sessions.file(number)), why)).collect()
}

fn save(life: &Lifecycle, label: &str, name: &str) {
    life.save_session(label, &session(name, None), Holds::Work).unwrap();
}

/// Opens the only session of this start in `label`.
fn restoring<'a>(life: &'a Lifecycle, label: &str) -> Restoring<'a> {
    let (_, file) = life.open_last().remove(0);
    life.restoring(label, &file).unwrap().expect("a session")
}

fn safe_run(data: &Path, scope: InstanceScope, pid: u32) -> Lifecycle {
    // Every process that is asked about runs, so no instance's folder is left over.
    Lifecycle::begin_with(Some(data.to_path_buf()), true, scope, pid, &|_| Look::Started(1_000))
}

#[test]
fn every_start_opens_what_is_there_however_the_last_one_ended() {
    for ends in [true, false] {
        let d = TempDir::new("sessions-start");
        let first = run(&d.0, 1);
        for (label, name) in [(MAIN, "one"), ("w-2", "two")] {
            save(&first, label, "earlier");
            save(&first, label, name);
        }
        for pid in 2..5 {
            if ends {
                first.end();
            }
            let life = run(&d.0, pid);
            assert_eq!(opens(&life), ["one", "two"], "ends: {ends}, start {pid}");
            assert_eq!(lists(&life), []);
        }
    }
}

/// What the next start does with a session, by how far this one came with it.
#[test]
fn a_session_that_was_not_opened_completely_is_listed_at_the_next_start() {
    #[derive(Debug, Clone, Copy)]
    enum Came {
        NotToIt,
        ToTheMiddle,
        ToItsWork,
        ToItsWorkAndAnEnd,
        Well,
    }
    use Came::*;
    for (came, by_itself) in [
        (NotToIt, true),
        (ToTheMiddle, false),
        (ToItsWork, false),
        (ToItsWorkAndAnEnd, true),
        (Well, true),
    ] {
        let d = TempDir::new("sessions-cut-off");
        save(&run(&d.0, 1), "w-2", "the work");
        let life = run(&d.0, 2);
        match came {
            NotToIt => {}
            ToTheMiddle => std::mem::forget(restoring(&life, MAIN)),
            ToItsWork => restoring(&life, MAIN).done(),
            ToItsWorkAndAnEnd => {
                restoring(&life, MAIN).done();
                life.end();
            }
            Well => {
                restoring(&life, MAIN).done();
                life.opened_well(MAIN);
            }
        }
        let next = run(&d.0, 3);
        let (opened, listed) = if by_itself {
            (vec!["the work".to_string()], vec![])
        } else {
            (vec![], vec![("the work".to_string(), NotOpened::NotCompletely)])
        };
        assert_eq!((opens(&next), lists(&next)), (opened, listed), "{came:?}");
        // It is listed until the person decides.
        assert_eq!(lists(&run(&d.0, 4)).is_empty(), by_itself, "{came:?}");
    }
}

#[test]
fn a_session_that_failed_to_open_stays_as_it_was_and_new_work_gets_a_number_of_its_own() {
    let d = TempDir::new("sessions-failed");
    save(&run(&d.0, 1), MAIN, "the work");
    let life = run(&d.0, 2);
    let (number, file) = life.open_last().remove(0);
    let before = std::fs::read(&file).unwrap();
    let opening = restoring(&life, MAIN);
    save(&life, MAIN, "half of it");
    drop(opening);
    assert_eq!(life.listed().unwrap(), [(number, NotOpened::NotCompletely)]);
    save(&life, MAIN, "new work");
    assert_eq!(std::fs::read(&file).unwrap(), before);
    let next = run(&d.0, 3);
    assert_eq!(opens(&next), ["new work"]);
    assert_eq!(lists(&next), [("the work".to_string(), NotOpened::NotCompletely)]);
    // The person opens it from the list.
    life.restoring(MAIN, &file).unwrap().unwrap();
}

/// A folder in the place of the file: writing there fails on every system, for an administrator too.
#[test]
fn a_session_is_not_opened_when_that_cannot_be_written_down() {
    let d = TempDir::new("sessions-not-noted");
    save(&run(&d.0, 1), MAIN, "the work");
    let life = run(&d.0, 2);
    let (number, file) = life.open_last().remove(0);
    std::fs::create_dir_all(file.with_file_name(OPENING).join("in the way")).unwrap();
    let Err(said) = life.restoring(MAIN, &file) else {
        panic!("it opens");
    };
    assert!(said.to_string().contains("could not write in its folder"), "{said}");
    assert!(matches!(&life.listed().unwrap()[..], [(listed, NotOpened::NotNoted(_))] if *listed == number));
}

#[test]
fn two_windows_never_have_the_same_session() {
    let d = TempDir::new("sessions-twice");
    save(&run(&d.0, 1), MAIN, "the work");
    let life = run(&d.0, 2);
    let (_, file) = life.open_last().remove(0);
    let opening = restoring(&life, "w-2");
    assert!(life.restoring("w-3", &file).is_err(), "while it is opened");
    opening.done();
    assert!(life.restoring("w-3", &file).is_err(), "when it is open");
    save(&life, "w-2", "more work");
    assert_eq!(name_of(&file), "more work", "saved where it was");
}

#[test]
fn safe_mode_opens_nothing_by_itself() {
    let d = TempDir::new("sessions-safe");
    save(&run(&d.0, 1), MAIN, "the work");
    let life = safe_run(&d.0, InstanceScope::Main, 2);
    assert_eq!(opens(&life), [""; 0]);
    assert_eq!(lists(&life), [("the work".to_string(), NotOpened::SafeMode)]);
    assert_eq!(opens(&run(&d.0, 3)), ["the work"], "the next start opens it");
}

#[test]
fn an_empty_window_has_no_folder_until_it_holds_work() {
    let d = TempDir::new("sessions-empty");
    let life = run(&d.0, 1);
    life.save_session(MAIN, &session("empty", None), Holds::Nothing).unwrap();
    assert!(!d.0.join(SESSIONS_DIR).try_exists().unwrap());
    save(&life, MAIN, "work");
    life.save_session(MAIN, &session("empty again", None), Holds::Nothing).unwrap();
    assert_eq!(opens(&run(&d.0, 2)), ["empty again"]);
}

#[test]
fn the_work_of_a_closed_window_goes_and_no_late_save_brings_it_back() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("sessions-closed");
    let life = run(&d.0, 1);
    save(&life, MAIN, "stays");
    save(&life, "w-2", "goes");
    life.close_session("w-2").unwrap();
    save(&life, "w-2", "late");
    life.close_session("w-3").unwrap();
    assert_eq!(opens(&run(&d.0, 2)), ["stays"]);
    // What stays open after "Close everything" gets a new number for its next work.
    life.close_session(MAIN).unwrap();
    life.begins_anew(MAIN);
    assert_eq!(opens(&run(&d.0, 3)), [""; 0]);
    save(&life, MAIN, "new");
    assert_eq!(opens(&run(&d.0, 4)), ["new"]);
}

/// The window hears that its work is still there, and stays. On Windows an open file does the same as the folder in the way here.
#[test]
fn work_that_cannot_be_removed_stays_whole_and_goes_on_being_saved() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("sessions-in-the-way");
    let life = run(&d.0, 1);
    save(&life, "w-2", "the work");
    std::fs::create_dir_all(d.0.join(SESSIONS_DIR).join("1.going").join("in the way")).unwrap();
    life.close_session("w-2").unwrap_err();
    save(&life, "w-2", "more work");
    assert_eq!(opens(&run(&d.0, 2)), ["more work"]);
}

#[test]
fn a_start_removes_what_an_earlier_one_began_to_remove() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("sessions-going");
    save(&run(&d.0, 1), MAIN, "stays");
    let sessions = d.0.join(SESSIONS_DIR);
    for left in ["7.going", "main.going"] {
        std::fs::create_dir_all(sessions.join(left)).unwrap();
        std::fs::write(sessions.join(left).join(SESSION_FILE), "{}").unwrap();
    }
    assert_eq!(opens(&run(&d.0, 2)), ["stays"]);
    assert!(!sessions.join("7.going").try_exists().unwrap());
    assert!(sessions.join("main.going").try_exists().unwrap(), "no folder of Debrief's");
}

/// Only numbers as Debrief writes them are its folders. Nobody reads, changes or removes the others.
#[test]
fn a_folder_with_another_name_is_no_session() {
    let d = TempDir::new("sessions-names");
    let others = ["main", "007", "+1", "-1", "1.5", "1 ", "99999999999999999999999"];
    let saved = |folder: &str| d.0.join(SESSIONS_DIR).join(folder).join(SESSION_FILE);
    for name in others {
        // Windows takes the blank at the end away.
        if cfg!(windows) && name.ends_with(' ') {
            continue;
        }
        std::fs::create_dir_all(saved(name).parent().unwrap()).unwrap();
        session(name, None).save(&saved(name)).unwrap();
    }
    // A number without a session, and a file in the place of a folder.
    std::fs::create_dir_all(saved("4").parent().unwrap()).unwrap();
    std::fs::write(saved("5").parent().unwrap(), "").unwrap();
    let life = run(&d.0, 1);
    assert_eq!((opens(&life), lists(&life)), (vec![], vec![]));
    save(&life, MAIN, "new");
    assert_eq!(name_of(&saved("6")), "new", "no number is taken twice");
    assert_eq!(name_of(&saved("main")), "main");
    assert!(!life.is_session(&saved("main")) && life.is_session(&saved("6")));
}

#[test]
fn two_processes_never_take_the_same_number() {
    let d = TempDir::new("sessions-beside");
    let (one, two) = (run(&d.0, 1), run(&d.0, 2));
    save(&one, MAIN, "one");
    save(&two, MAIN, "two");
    save(&one, MAIN, "one");
    assert_eq!(opens(&run(&d.0, 3)), ["one", "two"]);
}

/// A file in the place of the folder: nobody takes that for "there is none".
#[test]
fn while_the_sessions_cannot_be_listed_none_is_opened_saved_or_removed() {
    let d = TempDir::new("sessions-unlisted");
    save(&run(&d.0, 1), MAIN, "the work");
    let (sessions, away) = (d.0.join(SESSIONS_DIR), d.0.join("away"));
    std::fs::rename(&sessions, &away).unwrap();
    std::fs::write(&sessions, "").unwrap();
    let life = run(&d.0, 2);
    assert_eq!(opens(&life), [""; 0]);
    let said = life.listed().unwrap_err().to_string();
    assert!(said.contains(SESSIONS_DIR) && said.contains("Check the rights"), "{said}");
    life.save_session(MAIN, &session("new", None), Holds::Work).unwrap_err();
    assert!(life.session_folders().is_err() && life.session_sources(&|_| false).is_err());
    std::fs::remove_file(&sessions).unwrap();
    std::fs::rename(&away, &sessions).unwrap();
    assert_eq!(opens(&run(&d.0, 3)), ["the work"]);
}

/// What the window had before is replaced by the session that it opened, once all of that is there.
#[test]
fn an_opened_session_takes_the_place_of_the_window_s_work() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("sessions-replaced");
    save(&run(&d.0, 1), MAIN, "opened");
    let life = run(&d.0, 2);
    save(&life, "w-2", "before");
    let opening = restoring(&life, "w-2");
    assert_eq!(opens(&run(&d.0, 3)), ["before"], "until then it stays");
    opening.done();
    life.opened_well("w-2");
    assert_eq!(opens(&run(&d.0, 4)), ["opened"]);
}

#[test]
fn a_window_that_goes_while_it_opens_a_session_leaves_it() {
    let d = TempDir::new("sessions-left");
    save(&run(&d.0, 1), MAIN, "the work");
    let life = run(&d.0, 2);
    let opening = restoring(&life, "w-2");
    life.close_session("w-2").unwrap();
    opening.done();
    assert_eq!(lists(&life), [("the work".to_string(), NotOpened::NotCompletely)]);
}

/// A second copy ends with a restart: its folder goes, and the main one opens its work.
#[test]
fn a_separate_instance_hands_its_work_to_the_main_one() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("sessions-hand-over");
    save(&run(&d.0, 1), MAIN, "the main one's");
    let separate = safe_run(&d.0, InstanceScope::Separate, 20);
    assert_eq!(
        (opens(&separate), lists(&separate)),
        (vec![], vec![]),
        "the main one's are not its own"
    );
    save(&separate, MAIN, "one");
    save(&separate, "w-2", "two");
    separate.hand_over().unwrap();
    // The start failed, the person went on and tries again.
    save(&separate, MAIN, "one, later");
    separate.hand_over().unwrap();
    separate.end();
    assert!(!d.0.join(INSTANCES_DIR).join("20").try_exists().unwrap());
    let main = run(&d.0, 2);
    assert_eq!(opens(&main), ["the main one's", "one, later", "two"]);
    main.hand_over().unwrap();
    assert_eq!(opens(&run(&d.0, 3)).len(), 3, "the main one has nobody to give it to");
}

#[test]
fn work_that_cannot_be_handed_over_stops_the_restart() {
    let d = TempDir::new("sessions-no-hand-over");
    let separate = safe_run(&d.0, InstanceScope::Separate, 20);
    save(&separate, MAIN, "the work");
    std::fs::write(d.0.join(SESSIONS_DIR), "in the way").unwrap();
    let said = separate.hand_over().unwrap_err().to_string();
    assert!(said.contains("Debrief was not restarted"), "{said}");
}

/// Both ways to remove one ask the same: the list on Home, and Settings, Storage.
#[test]
fn only_a_session_that_no_window_has_can_be_removed() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let d = TempDir::new("sessions-remove");
    let first = run(&d.0, 1);
    for (label, name) in [
        (MAIN, "last"),
        ("w-2", "opening"),
        ("w-3", "open"),
        ("w-4", "failed"),
        ("w-5", "failed too"),
    ] {
        save(&first, label, name);
    }
    let life = run(&d.0, 2);
    let all = life.open_last();
    let start = |n: usize, label: &str| life.restoring(label, &all[n].1).unwrap().unwrap();
    let _opening = start(1, "w-2");
    start(2, "w-3").done();
    drop(start(3, "w-4"));
    drop(start(4, "w-5"));
    let folders = life.session_folders().unwrap();
    for (n, stays) in [(0, true), (1, true), (2, true), (3, false)] {
        let (number, file) = &all[n];
        assert_eq!(folders[n].1.is_some(), stays, "{n}");
        let mut asked = false;
        assert_eq!(life.clear_session(&folders[n].0, &mut || asked = true).is_err(), stays, "{n}");
        assert_eq!(asked, !stays, "{n}");
        assert_eq!(life.remove_session(*number).is_err(), stays, "{n}");
        assert_eq!(file.try_exists().unwrap(), stays, "{n}");
    }
    life.clear_session(&folders[4].0, &mut || std::fs::remove_dir_all(&folders[4].0).unwrap())
        .unwrap();
    assert_eq!(lists(&life), []);
    assert!(life.clear_session(&d.0, &mut || panic!("it is no session")).is_err());
    assert!(safe_run(&d.0, InstanceScope::Separate, 20).remove_session(all[0].0).is_err());
}

/// No window could be made for it: it is listed, and can be opened from there.
#[test]
fn a_session_without_a_window_is_listed() {
    let d = TempDir::new("sessions-no-window");
    save(&run(&d.0, 1), MAIN, "the work");
    let life = run(&d.0, 2);
    let (number, file) = life.open_last().remove(0);
    life.has_no_window(number);
    assert_eq!((opens(&life), life.listed().unwrap().len()), (vec![], 1));
    life.restoring(MAIN, &file).unwrap().unwrap().done();
    life.has_no_window(number);
    assert_eq!(lists(&life), []);
}

const SAVES_IN: &str = "DEBRIEF_TEST_SAVES_IN";

/// What the program of the next test does: it saves again and again until it is killed. Without the folder in its environment it does nothing.
#[test]
fn saves_until_it_is_killed() {
    let Some(data) = std::env::var_os(SAVES_IN) else { return };
    let life = Lifecycle::begin(Some(data.into()), false);
    // So many that it is killed long before, and ends by itself if nobody kills it.
    for n in 0..20_000 {
        save(&life, MAIN, &n.to_string());
    }
}

/// A real kill, on each system: the next start sees that the last one broke off, and opens what was saved last, whole.
#[test]
fn what_a_killed_debrief_had_open_opens_again() {
    paddock_testkit::only_on_ci!("kills a program of its own");
    let d = TempDir::new("sessions-killed");
    let mut debrief = paddock_proc::command(std::env::current_exe().unwrap());
    debrief
        .args(["lifecycle::sessions::tests::saves_until_it_is_killed", "--exact"])
        .env(SAVES_IN, &d.0)
        // A killed program leaves a cut coverage file, which would fail the measurement.
        .env("LLVM_PROFILE_FILE", if cfg!(windows) { "NUL" } else { "/dev/null" })
        .stdout(std::process::Stdio::null());
    let mut debrief = debrief.spawn().unwrap();
    let file = SessionStore::new(d.0.clone()).file(Number(1));
    let saved = || {
        let name = ProjectFile::load(&file).ok()?.name;
        name.parse::<u32>().ok()
    };
    paddock_testkit::wait_until("some savings", || saved().is_some_and(|n| n > 20));
    let before = saved().unwrap();
    debrief.kill().unwrap();
    assert!(!debrief.wait().unwrap().success(), "it was killed in the middle of its work");

    let next = Lifecycle::begin(Some(d.0.clone()), false);
    assert!(next.previous_crash, "it broke off");
    let open = opens(&next);
    assert_eq!(open.len(), 1, "{open:?}");
    assert!(
        open[0].parse::<u32>().unwrap() >= before,
        "{open:?}, and {before} was on the disk before the kill"
    );
}
