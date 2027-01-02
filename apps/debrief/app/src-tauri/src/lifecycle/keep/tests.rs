use super::*;
use crate::test_support::TempDir;

/// A Debrief whose windows have `open` open and whose saved sessions need `needed`, for the tests of whoever removes stores.
pub(crate) struct Knows {
    pub life: Arc<Lifecycle>,
    _held: Vec<HeldStore>,
    _data: TempDir,
}

pub(crate) fn knows(open: &[PathBuf], needed: &[PathBuf]) -> Knows {
    let data = TempDir::new("knows");
    let life = Arc::new(Lifecycle::begin(Some(data.0.clone()), false));
    for (n, store) in needed.iter().enumerate() {
        life.save_session(&format!("w-{n}"), &session(&format!("needs {n}"), Some(store)), Holds::Work)
            .unwrap();
    }
    Knows {
        _held: open.iter().map(|dir| life.hold(dir)).collect(),
        life,
        _data: data,
    }
}

/// Why a clean-up keeps the store in `dir`, with no other process running. The folder is made, so that only the sessions decide.
pub(crate) fn stays(life: &Lifecycle, dir: &Path) -> Option<Kept> {
    std::fs::create_dir_all(dir).unwrap();
    life.why_kept(dir.parent().unwrap(), dir, &Asks::CleanUp(&|_| false))
}

pub(crate) fn session(name: &str, store: Option<&Path>) -> ProjectFile {
    ProjectFile {
        version: 1,
        name: name.into(),
        profile: "name = 'x'".into(),
        store: store.map(|dir| dir.to_string_lossy().into_owned()),
        ..Default::default()
    }
}

pub(crate) fn run(data: &Path, pid: u32) -> Arc<Lifecycle> {
    let look = |p: u32| if p == pid { Look::Started(1_000) } else { Look::Gone };
    Arc::new(Lifecycle::begin_with(
        Some(data.to_path_buf()),
        false,
        InstanceScope::Main,
        pid,
        &look,
    ))
}

/// The waiting session with this name, as Debrief offers it.
pub(crate) fn offered(life: &Lifecycle, name: &str) -> Option<PathBuf> {
    let named = |file: &PathBuf| ProjectFile::load(file).unwrap().name == name;
    life.waiting().into_iter().map(|(_, file)| file).find(named)
}

/// A data folder, and a store below it that is there.
fn with_store(name: &str) -> (TempDir, PathBuf, PathBuf) {
    let d = TempDir::new(name);
    let root = d.0.join("stores");
    let store = root.join("w-2-4294967290-1");
    std::fs::create_dir_all(&store).unwrap();
    std::fs::write(store.join("data.duckdb"), "events").unwrap();
    (d, root, store)
}

/// Every kind of session for every one who asks, then each fact on its own, then the ways in which a session has lost its store before
/// this was one rule (with their roadmap numbers).
#[test]
fn a_store_goes_only_when_nothing_needs_it() {
    use InstanceScope::{Main, Separate};
    use SessionIs::{Answered, Autosave, Waits};
    let own = || Autosave("w-2".into());
    let others = || Autosave("w-3".into());
    let opening = |label: &str| Waits(Some(Given::Opening(label.into())));
    let done = |label: &str| Waits(Some(Given::Done(label.into())));
    let queued = || Waits(Some(Given::Queued));
    let named = |sessions: Vec<SessionIs>| Facts {
        held: Ok(None),
        maker_may_run: false,
        beside: Ok(None),
        named_by: Ok(sessions),
    };
    let lost = || "cannot be read".to_string();
    let not_known = || Err(Kept::NotKnown("cannot be read".into()));
    let nothing = || named(Vec::new());
    let (window, clean_up) = (Asks::Window("w-2"), Asks::CleanUp(&|_| false));
    let session = Err(Kept::Session);
    for (what, asks, scope, facts, expected) in [
        ("no session", &window, Main, nothing(), Ok(())),
        ("no session", &clean_up, Main, nothing(), Ok(())),
        ("its own autosave", &window, Main, named(vec![own()]), Ok(())),
        ("an autosave", &clean_up, Main, named(vec![own()]), session.clone()),
        ("another window's autosave", &window, Main, named(vec![others()]), session.clone()),
        ("waits (1837)", &window, Main, named(vec![Waits(None)]), session.clone()),
        ("waits (1837)", &clean_up, Main, named(vec![Waits(None)]), session.clone()),
        ("queued for a window (1857)", &window, Main, named(vec![queued()]), session.clone()),
        (
            "queued for a window (1857)",
            &clean_up,
            Main,
            named(vec![queued()]),
            session.clone(),
        ),
        (
            "half restored here (1857)",
            &window,
            Main,
            named(vec![opening("w-2")]),
            session.clone(),
        ),
        (
            "half restored here (1857)",
            &clean_up,
            Main,
            named(vec![opening("w-2")]),
            session.clone(),
        ),
        (
            "half restored elsewhere",
            &window,
            Main,
            named(vec![opening("w-3")]),
            session.clone(),
        ),
        ("all of it is here", &window, Main, named(vec![done("w-2")]), Ok(())),
        (
            "all of it is in a window",
            &clean_up,
            Main,
            named(vec![done("w-2")]),
            session.clone(),
        ),
        ("all of it is elsewhere", &window, Main, named(vec![done("w-3")]), session.clone()),
        (
            "borrowed from the main one",
            &window,
            Separate,
            named(vec![done("w-2")]),
            session.clone(),
        ),
        ("its own autosave", &window, Separate, named(vec![own()]), Ok(())),
        ("the last session", &window, Main, named(vec![Answered]), Ok(())),
        ("the last session", &clean_up, Main, named(vec![Answered]), session.clone()),
        (
            "two with one store, one of them here (1872)",
            &window,
            Main,
            named(vec![done("w-2"), queued()]),
            session.clone(),
        ),
        (
            "two with one store, one of them here (1872)",
            &window,
            Main,
            named(vec![own(), opening("w-3")]),
            session.clone(),
        ),
        (
            "a session cannot be read (1875)",
            &window,
            Main,
            Facts {
                named_by: Err(lost()),
                ..nothing()
            },
            not_known(),
        ),
        (
            "a session cannot be read (1875)",
            &clean_up,
            Main,
            Facts {
                named_by: Err(lost()),
                ..nothing()
            },
            not_known(),
        ),
        (
            "open in a window, named by no session yet",
            &clean_up,
            Main,
            Facts {
                held: Ok(Some(HeldBy::Window)),
                ..nothing()
            },
            Err(Kept::Open),
        ),
        (
            "open in another window",
            &window,
            Main,
            Facts {
                held: Ok(Some(HeldBy::Window)),
                ..nothing()
            },
            Err(Kept::Open),
        ),
        (
            "work of a closed window still uses it",
            &window,
            Main,
            Facts {
                held: Ok(Some(HeldBy::Work)),
                ..nothing()
            },
            Err(Kept::InUse),
        ),
        (
            "work of a closed window still uses it",
            &clean_up,
            Main,
            Facts {
                held: Ok(Some(HeldBy::Work)),
                ..nothing()
            },
            Err(Kept::InUse),
        ),
        (
            "what is open is not known",
            &window,
            Main,
            Facts {
                held: Err(lost()),
                ..nothing()
            },
            not_known(),
        ),
        (
            "its maker may run",
            &clean_up,
            Main,
            Facts {
                maker_may_run: true,
                ..nothing()
            },
            Err(Kept::Running),
        ),
        (
            "another Debrief may have it open",
            &clean_up,
            Main,
            Facts {
                beside: Ok(Some(Beside::Runs)),
                ..nothing()
            },
            Err(Kept::Beside(Beside::Runs)),
        ),
        (
            "whether another Debrief runs is not known",
            &clean_up,
            Main,
            Facts {
                beside: Err(lost()),
                ..nothing()
            },
            not_known(),
        ),
    ] {
        let asking = if matches!(asks, Asks::Window(_)) {
            "a window"
        } else {
            "a clean-up"
        };
        assert_eq!(may_go(asks, scope, &facts), expected, "{what}; {asking} asks in {scope:?}");
    }
}

/// Two sessions with one store (roadmap 1872): while the second is on its way into another window, the store goes with neither.
#[test]
fn a_store_that_two_sessions_name_goes_with_the_last_of_them() {
    let (d, root, store) = with_store("keep-two");
    let first = run(&d.0, 1);
    for (label, name) in [("w-2", "one"), ("w-3", "two")] {
        first.save_session(label, &session(name, Some(&store)), Holds::Work).unwrap();
    }
    let life = run(&d.0, 2);
    let (one, two) = (offered(&life, "one").unwrap(), offered(&life, "two").unwrap());
    let asks = |label: &str| life.why_kept(&root, &store, &Asks::Window(label));
    life.expects(&[two.to_string_lossy().into_owned()]);
    life.restoring("w-5", &one).unwrap().done();
    assert_eq!(asks("w-5"), Some(Kept::Session), "the other one is queued for a window");
    let restoring = life.restoring("w-6", &two).unwrap();
    assert_eq!(asks("w-5"), Some(Kept::Session), "a window opens the other one");
    restoring.done();
    // w-5 lets go of its session: the one in w-6 is all that is left.
    life.save_session("w-5", &session("one", None), Holds::Work).unwrap();
    assert_eq!(asks("w-5"), Some(Kept::Session), "another window has it");
    assert_eq!(asks("w-6"), None, "nobody else needs it");
}

/// What a window saves answers for the session that it restored, and for no other one that has the same store (roadmap 1873).
#[test]
fn a_saved_window_answers_only_for_the_session_that_it_restored() {
    let (d, _, store) = with_store("keep-same-store");
    let first = run(&d.0, 1);
    for (label, name) in [("w-2", "half"), ("w-3", "work")] {
        first.save_session(label, &session(name, Some(&store)), Holds::Work).unwrap();
    }
    let life = run(&d.0, 2);
    life.restoring("w-5", &offered(&life, "half").unwrap()).unwrap().done();
    life.save_session("w-5", &session("half", Some(&store)), Holds::Work).unwrap();
    assert_eq!(offered(&life, "half"), None);
    assert!(offered(&life, "work").is_some(), "it may hold what the other one does not");

    // Its store is open, the window saves what it has of it, and then something fails.
    let file = offered(&life, "work").unwrap();
    let restoring = life.restoring("w-6", &file).unwrap();
    life.save_session("w-6", &session("a part", Some(&store)), Holds::Work).unwrap();
    drop(restoring);
    assert!(offered(&life, "work").is_some(), "not restored in full");
}

/// A session could not be copied to the recovered ones, and Debrief ends well (roadmap 1874): the next start still offers it. Whether that
/// start could list the recovered ones or not, and also when the list that says so could not be written.
#[test]
fn a_session_that_stayed_waits_after_a_clean_end() {
    for (listed, list_written) in [(true, true), (true, false), (false, true), (false, false)] {
        let case = format!("the recovered ones were listed: {listed}, the list was written: {list_written}");
        let d = TempDir::new("keep-stayed");
        run(&d.0, 1).save_session("w-2", &session("the work", None), Holds::Work).unwrap();
        // A folder in the place of a file, or a file in the place of a folder: writing there fails on every system.
        let (recovered, list, away) = (d.0.join(RECOVERED_DIR), d.0.join(SESSIONS_DIR).join(MANIFEST), d.0.join("away"));
        std::fs::remove_dir_all(&recovered).unwrap();
        if listed {
            std::fs::create_dir_all(recovered.join(MANIFEST).join("in the way")).unwrap();
        } else {
            std::fs::write(&recovered, "").unwrap();
        }
        if !list_written {
            std::fs::rename(&list, &away).unwrap();
            std::fs::create_dir_all(list.join("in the way")).unwrap();
        }
        let life = run(&d.0, 2);
        assert_eq!(life.waiting_folders().is_ok(), listed, "{case}");
        life.end();
        if listed {
            std::fs::remove_dir_all(&recovered).unwrap();
        } else {
            std::fs::remove_file(&recovered).unwrap();
        }
        if !list_written {
            std::fs::remove_dir_all(&list).unwrap();
            std::fs::rename(&away, &list).unwrap();
        }
        let next = run(&d.0, 3);
        assert!(offered(&next, "the work").is_some(), "{case}");
    }
}

/// The folder of the recovered sessions cannot be listed (roadmap 1875): nobody takes that for an empty one.
#[test]
fn while_the_sessions_cannot_be_listed_nothing_goes() {
    let (d, root, store) = with_store("keep-unlisted");
    run(&d.0, 1)
        .save_session("w-2", &session("the work", Some(&store)), Holds::Work)
        .unwrap();
    let life = run(&d.0, 2);
    life.restoring("w-5", &offered(&life, "the work").unwrap()).unwrap().done();
    let recovered = d.0.join(RECOVERED_DIR);
    let away = d.0.join("away");
    std::fs::rename(&recovered, &away).unwrap();
    std::fs::write(&recovered, "").unwrap();
    let Some(Kept::NotKnown(why)) = life.why_kept(&root, &store, &Asks::Window("w-5")) else {
        panic!("the store goes with its window");
    };
    assert!(why.contains(RECOVERED_DIR) && why.contains("Check the rights"), "{why}");
    assert!(matches!(stays(&life, &store), Some(Kept::NotKnown(_))));
    assert!(life.waiting_folders().is_err() && life.dismiss().is_err());
    let old = d.0.join(SESSIONS_DIR).join("w-2");
    let mut removed = false;
    assert!(life.remove_session(&old, false, &mut || removed = true).is_err());
    assert!(!removed);
    // A start in between: it removes nothing, and nothing is saved over what it could not see.
    let between = run(&d.0, 3);
    between.save_session("w-2", &session("new", None), Holds::Work).unwrap_err();
    between.end();
    std::fs::remove_file(&recovered).unwrap();
    std::fs::rename(&away, &recovered).unwrap();
    assert!(offered(&run(&d.0, 4), "the work").is_some());
}

/// A window has just opened, and its first autosave is not written yet or failed: no session names its store.
#[test]
fn a_store_that_a_window_has_open_stays_without_a_session() {
    let (d, _, store) = with_store("keep-open");
    let life = run(&d.0, 1);
    let held = life.hold(&store);
    assert_eq!(stays(&life, &store), Some(Kept::Open));
    let work = life.hold(&store);
    work.only_for_work();
    assert_eq!(stays(&life, &store), Some(Kept::Open), "the window counts first");
    drop(held);
    assert_eq!(stays(&life, &store), Some(Kept::InUse));
    drop(work);
    assert_eq!(stays(&life, &store), None);
}

/// Safe mode beside the main one has opened a store of an earlier run: nobody but that process can say so.
#[test]
fn while_another_debrief_may_run_beside_this_one_a_clean_up_keeps_the_stores() {
    let (d, root, store) = with_store("keep-beside");
    let life = run(&d.0, 1);
    std::fs::create_dir_all(d.0.join(INSTANCES_DIR).join("77")).unwrap();
    for (may_run, kept) in [(true, Some(Kept::Beside(Beside::MayRun("77".into())))), (false, None)] {
        let look = |pid: u32| pid == 77 && may_run;
        assert_eq!(life.why_kept(&root, &store, &Asks::CleanUp(&look)), kept, "may run: {may_run}");
    }
}

/// A number alone names no process: the marker says when its process started.
#[test]
fn another_debrief_is_known_by_its_number_and_its_start() {
    let found = |started_at| MarkerFile::Found(Marker { pid: 77, started_at });
    let may_run = Some(Beside::MayRun("77".into()));
    let other = Some("sleep");
    for (marker, look, holder, beside) in [
        (found(Some(1_000)), Look::Started(1_000), Some("debrief"), Some(Beside::Runs)),
        (found(Some(1_000)), Look::Gone, None, None),
        (found(Some(1_000)), Look::Started(5_000), other, None),
        (found(Some(1_000)), Look::Started(5_000), Some("debrief"), may_run.clone()),
        (found(Some(1_000)), Look::Started(5_000), None, may_run.clone()),
        (found(Some(1_000)), Look::Unknown, other, may_run.clone()),
        (found(None), Look::Started(5_000), other, may_run.clone()),
        (MarkerFile::Missing, Look::Started(5_000), other, may_run.clone()),
        (MarkerFile::Unreadable, Look::Started(5_000), other, may_run),
    ] {
        let program = || holder.map(str::to_string);
        assert_eq!(
            runs_beside("77", marker, &|_| look, &program, Some("debrief")),
            beside,
            "{marker:?} {look:?} {holder:?}"
        );
    }
}

/// Between the answer "free" and the store's new name nobody saves a session and no window opens a store. What takes long comes after.
#[test]
fn nothing_is_saved_or_opened_until_the_store_has_another_name() {
    let (d, root, store) = with_store("keep-lock");
    let life = run(&d.0, 1);
    let asks = Asks::CleanUp(&|_| false);
    let free = life.free_store(&root, &store, &asks).unwrap_or_else(|why| panic!("{why}"));
    paddock_testkit::lock::await_held("the lock of every save", || life.restores.try_lock().is_err());
    let aside = free.set_aside().unwrap();
    assert!(!store.try_exists().unwrap());
    // It waits no longer: this would stand still for ever.
    drop(life.hold(&store));
    aside.remove(|dir| {
        assert!(dir.join("data.duckdb").is_file(), "all of it is there until it goes");
        std::fs::remove_dir_all(dir).unwrap();
    });
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
}

/// On Windows a file in it that is open does the same as the folder in the way here.
#[test]
fn a_store_that_cannot_be_renamed_stays_whole() {
    let (d, root, store) = with_store("keep-in-the-way");
    let rest = root.join("w-2-4294967290-1.going");
    std::fs::create_dir_all(rest.join("segments")).unwrap();
    let life = run(&d.0, 1);
    let free = life
        .free_store(&root, &store, &Asks::Window("w-2"))
        .unwrap_or_else(|why| panic!("{why}"));
    free.set_aside().unwrap_err();
    assert!(store.join("data.duckdb").is_file());
    // The rest of an earlier removal has its name already.
    let free = life
        .free_store(&root, &rest, &Asks::CleanUp(&|_| false))
        .unwrap_or_else(|why| panic!("{why}"));
    free.set_aside().unwrap().remove(|dir| assert_eq!(dir, rest));
}

/// A folder that Debrief did not make among its stores is none of them, whoever names it.
#[test]
fn a_folder_elsewhere_is_no_store_that_may_go() {
    let (d, root, _) = with_store("keep-elsewhere");
    let project = d.0.join("the user's project");
    std::fs::create_dir(&project).unwrap();
    for dir in [&project, &root] {
        for asks in [Asks::Window("w-2"), Asks::CleanUp(&|_| false)] {
            assert!(
                matches!(run(&d.0, 1).why_kept(&root, dir, &asks), Some(Kept::NotKnown(_))),
                "{dir:?}"
            );
        }
    }
}

/// Each line of the clean-up removes its own sessions, as they are at the moment it removes them.
#[test]
fn a_session_goes_only_by_the_line_it_stands_on() {
    let d = TempDir::new("keep-lines");
    let first = run(&d.0, 1);
    for label in ["w-2", "w-3", "w-4"] {
        first.save_session(label, &session(label, None), Holds::Work).unwrap();
    }
    let life = run(&d.0, 2);
    let recovered = |label: &str| d.0.join(RECOVERED_DIR).join(label);
    let _opening = life.restoring("w-7", &offered(&life, "w-3").unwrap()).unwrap();
    life.restoring("w-8", &offered(&life, "w-4").unwrap()).unwrap().done();
    life.save_session("w-8", &session("w-4", None), Holds::Work).unwrap();
    for (folder, by_waiting, by_others) in [
        (recovered("w-2"), true, false),
        (recovered("w-3"), false, false),
        (recovered("w-4"), false, true),
        (d.0.join(SESSIONS_DIR).join("w-8"), false, false),
        (d.0.join(SESSIONS_DIR).join("w-4"), false, true),
    ] {
        assert!(folder.is_dir(), "{folder:?}");
        for (as_waiting, goes) in [(true, by_waiting), (false, by_others)] {
            let mut removed = false;
            let answer = life.remove_session(&folder, as_waiting, &mut || removed = true);
            assert_eq!(
                (removed, answer.is_ok()),
                (goes, goes),
                "{folder:?}, as one that waits: {as_waiting}: {answer:?}"
            );
        }
    }
}
