use super::sessions::SESSIONS_DIR;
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

/// The file of the saved session with this name that no window has.
pub(crate) fn offered(life: &Lifecycle, name: &str) -> Option<PathBuf> {
    let sessions = life.sessions.as_ref()?;
    let listed = life.listed().unwrap().into_iter().map(|(number, _)| sessions.file(number));
    let mut free = life.open_last().into_iter().map(|(_, file)| file).chain(listed);
    free.find(|file| ProjectFile::load(file).unwrap().name == name)
}

/// The file in which the work of this window is saved.
pub(crate) fn file_of(life: &Lifecycle, label: &str) -> Option<PathBuf> {
    let number = crate::sync::lock(&life.restores).of(label)?;
    Some(life.sessions.as_ref()?.file(number))
}

/// The sessions that Debrief lists and doesn't open by itself.
pub(crate) fn listed(life: &Lifecycle) -> Vec<ProjectFile> {
    let sessions = life.sessions.as_ref().unwrap();
    let files = life.listed().unwrap().into_iter().map(|(number, _)| sessions.file(number));
    files.map(|file| ProjectFile::load(&file).unwrap()).collect()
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

/// Every kind of session for every one who asks, then each fact on its own.
#[test]
fn a_store_goes_only_when_nothing_needs_it() {
    let (own, others, nobodys) = (Some("w-2".to_string()), Some("w-3".to_string()), None);
    let named = |sessions: &[&Option<String>]| Facts {
        held: Ok(None),
        maker_may_run: false,
        beside: Ok(None),
        named_by: Ok(sessions.iter().map(|window| (*window).clone()).collect()),
    };
    let lost = || "cannot be read".to_string();
    let not_known = || Err(Kept::NotKnown("cannot be read".into()));
    let nothing = || named(&[]);
    let (window, clean_up) = (Asks::Window("w-2"), Asks::CleanUp(&|_| false));
    let session = || Err(Kept::Session);
    let held = |by| Facts {
        held: Ok(Some(by)),
        ..nothing()
    };
    for (what, asks, facts, expected) in [
        ("no session", &window, nothing(), Ok(())),
        ("no session", &clean_up, nothing(), Ok(())),
        ("the one of the window that asks", &window, named(&[&own]), Ok(())),
        ("the one of a window", &clean_up, named(&[&own]), session()),
        ("another window's", &window, named(&[&others]), session()),
        ("one that no window has, or not all of it", &window, named(&[&nobodys]), session()),
        ("one that no window has, or not all of it", &clean_up, named(&[&nobodys]), session()),
        ("its own and another one", &window, named(&[&own, &nobodys]), session()),
        ("a window has it open", &window, held(HeldBy::Window), Err(Kept::Open)),
        ("a window has it open", &clean_up, held(HeldBy::Window), Err(Kept::Open)),
        ("work goes on with it", &window, held(HeldBy::Work), Err(Kept::InUse)),
        ("work goes on with it", &clean_up, held(HeldBy::Work), Err(Kept::InUse)),
        (
            "whether a window has it open is not known",
            &window,
            Facts {
                held: Err(lost()),
                ..nothing()
            },
            not_known(),
        ),
        (
            "a session cannot be read",
            &window,
            Facts {
                named_by: Err(lost()),
                ..nothing()
            },
            not_known(),
        ),
        (
            "a session cannot be read",
            &clean_up,
            Facts {
                named_by: Err(lost()),
                ..nothing()
            },
            not_known(),
        ),
        (
            "its maker may run",
            &clean_up,
            Facts {
                maker_may_run: true,
                ..nothing()
            },
            Err(Kept::Running),
        ),
        (
            "another Debrief may have it open",
            &clean_up,
            Facts {
                beside: Ok(Some(Beside::Runs)),
                ..nothing()
            },
            Err(Kept::Beside(Beside::Runs)),
        ),
        (
            "whether another Debrief runs is not known",
            &clean_up,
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
        assert_eq!(may_go(asks, &facts), expected, "{what}; {asking} asks");
    }
}

/// Two sessions with one store (roadmap 1872): it goes with neither while the other one needs it.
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
    life.restoring("w-5", &one).unwrap().unwrap().done();
    assert_eq!(asks("w-5"), Some(Kept::Session), "the other one waits for a window");
    let restoring = life.restoring("w-6", &two).unwrap().unwrap();
    assert_eq!(asks("w-5"), Some(Kept::Session), "a window opens the other one");
    assert_eq!(asks("w-6"), Some(Kept::Session), "and has not all of it yet");
    restoring.done();
    life.save_session("w-5", &session("one", None), Holds::Work).unwrap();
    assert_eq!(asks("w-5"), Some(Kept::Session), "another window has it");
    assert_eq!(asks("w-6"), None, "nobody else needs it");
}

/// The folder of the sessions cannot be listed (roadmap 1875): nobody takes that for an empty one.
#[test]
fn while_the_sessions_cannot_be_listed_no_store_goes() {
    let (d, root, store) = with_store("keep-unlisted");
    let life = run(&d.0, 1);
    life.save_session("w-2", &session("the work", Some(&store)), Holds::Work).unwrap();
    assert_eq!(life.why_kept(&root, &store, &Asks::Window("w-2")), None, "its own session");
    let sessions = d.0.join(SESSIONS_DIR);
    std::fs::rename(&sessions, d.0.join("away")).unwrap();
    std::fs::write(&sessions, "").unwrap();
    let Some(Kept::NotKnown(why)) = life.why_kept(&root, &store, &Asks::Window("w-2")) else {
        panic!("the store goes with its window");
    };
    assert!(why.contains(SESSIONS_DIR) && why.contains("Check the rights"), "{why}");
    assert!(matches!(stays(&life, &store), Some(Kept::NotKnown(_))));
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
