//! The folder: writers take turns, the server may refuse, and a broken file never becomes the good one.

use crate::common::{MONDAY, Place, at, git, now, titled};
use devkit_roadmap::{
    Clearance, DONE_FILE, Error, Limits, OPEN_FILE, Push, StartAs, State, Store, Written,
};
use paddock_env::held_lock::{HeldLock, Mode};
use std::time::Duration;

fn add(store: &Store, title: &str) -> Result<Written, Error> {
    store.write(&format!("add {title}"), &now(), &mut |_| (), |m, _| {
        m.add(titled(title), State::Next, &now())
            .map(|id| vec![format!("{id} added")])
    })
}

fn start(store: &Store, id: u32, branch: &str) -> Result<Written, Error> {
    let how = StartAs {
        branch: Some(branch.into()),
        ..StartAs::default()
    };
    store.write(&format!("start {id}"), &now(), &mut |_| (), |m, s| {
        m.start(id, how, &s.limits, &now()).map(|said| vec![said])
    })
}

fn broken(result: Result<Written, Error>) -> devkit_roadmap::Problem {
    match result {
        Err(Error::Broken(problem)) => problem,
        other => panic!("not refused as broken: {other:?}"),
    }
}

#[test]
fn a_new_folder_is_ready_with_the_defaults_and_is_made_once() {
    let place = Place::new();
    let store = place.store();
    assert!(store.read().unwrap_err().to_string().contains("init"));
    store.init().unwrap();
    assert!(
        place.text(OPEN_FILE).contains("format = 1")
            && place.text(DONE_FILE).contains("format = 1")
    );
    assert!(place.is_clean());
    assert_eq!(store.read().unwrap().settings.limits, Limits::default());
    assert!(matches!(store.init(), Err(Error::Refused(_))));
    let said = add(&store, "first").unwrap();
    assert_eq!(
        (said.said.as_slice(), said.changed),
        (["1 added".to_string()].as_slice(), true)
    );
    assert_eq!(
        git(&place.here(), &["log", "-1", "--format=%s"]).trim(),
        "chore(roadmap): add first"
    );
}

#[test]
fn a_folder_inside_a_project_works_the_same() {
    let place = Place::new();
    let folder = place.here().join("roadmap");
    std::fs::create_dir(&folder).unwrap();
    let store = place.store_in(&folder);
    store.init().unwrap();
    add(&store, "first").unwrap();
    std::fs::write(place.file("elsewhere.txt"), "not ours").unwrap();
    std::fs::write(folder.join("review.md"), "not ours either").unwrap();
    let text = std::fs::read_to_string(folder.join(OPEN_FILE)).unwrap();
    std::fs::write(
        folder.join(OPEN_FILE),
        text.replace("\"first\"", "\"by hand\""),
    )
    .unwrap();
    let read = store.read().unwrap();
    assert_eq!(
        (read.others, read.broken),
        (1, None),
        "one other file in this folder"
    );
    let mut told = Vec::new();
    store
        .write(
            "nothing",
            &now(),
            &mut |l| told.push(l.to_string()),
            |_, _| Ok(vec![]),
        )
        .unwrap();
    assert_eq!(told, ["a hand edit was committed first: 1 (title)"]);
}

#[test]
fn a_folder_without_a_repository_or_that_is_missing_is_named() {
    let root = paddock_testkit::tempdir();
    let home = root.path().to_path_buf();
    let open = |folder: &std::path::Path| {
        let home = home.clone();
        // Nothing above the test's own folder is looked at.
        let ceiling = home.parent().unwrap().to_path_buf();
        Store::open(folder, move || {
            let mut git = crate::common::quiet_git(&home);
            git.env("GIT_CEILING_DIRECTORIES", &ceiling);
            git
        })
        .unwrap_err()
        .to_string()
    };
    assert!(open(root.path()).contains("git init"));
    assert!(open(&root.path().join("none")).contains("does not exist"));
}

/// Two writers at once: nothing is lost, no number is given twice and every change is a commit of its own.
#[test]
fn two_writers_at_once_lose_nothing() {
    const EACH: usize = 6;
    let (place, store) = Place::with_roadmap();
    let before = place.commits();
    let gate = std::sync::Barrier::new(2);
    std::thread::scope(|s| {
        for writer in ["a", "b"] {
            let (gate, store) = (&gate, place.store().with_wait(paddock_testkit::HANG_GUARD));
            s.spawn(move || {
                gate.wait();
                for n in 0..EACH {
                    add(&store, &format!("{writer}{n}")).unwrap();
                }
            });
        }
    });
    let read = store.read().unwrap();
    let mut ids: Vec<u32> = read.roadmap.all().map(|e| e.id).collect();
    ids.sort_unstable();
    assert_eq!(ids, (1..=12).collect::<Vec<u32>>());
    assert_eq!(place.commits(), before + 2 * EACH);
    assert!(place.is_clean() && read.broken.is_none());
}

#[test]
fn a_writer_that_waits_too_long_says_so_and_writes_nothing() {
    let (place, store) = Place::with_roadmap();
    let lock = place.here().join(".git").join("devkit-roadmap.lock");
    let held = HeldLock::try_lock(
        std::fs::File::options().write(true).open(&lock).unwrap(),
        Mode::Exclusive,
    )
    .unwrap()
    .unwrap();
    let store = store.with_wait(Duration::ZERO);
    assert!(matches!(add(&store, "late"), Err(Error::Busy(_))));
    assert!(
        store.read().unwrap().roadmap.open().is_empty(),
        "a view needs no lock"
    );
    drop(held);
    // The control: the same call with the lock free. A spawned program may hold a copy for a moment.
    add(&store.with_wait(paddock_testkit::HANG_GUARD), "late").unwrap();
}

/// A server that has a commit this folder has not: the change stays, the push says what to do, and the next command pushes both.
#[test]
fn a_refused_push_is_a_warning_and_the_next_command_pushes_what_is_left() {
    let (place, store) = Place::with_roadmap();
    let there = place.there();
    git(&there, &["pull", "-q", "--ff-only"]);
    std::fs::write(there.join("note.md"), "someone else").unwrap();
    git(&there, &["add", "note.md"]);
    git(&there, &["commit", "-q", "-m", "other"]);
    git(&there, &["push", "-q"]);
    add(&store, "first").unwrap();
    let push = store.push();
    let Push::Behind(1, why) = &push else {
        panic!("{push:?}")
    };
    assert!(!why.is_empty());
    let text = push.text(store.folder());
    assert!(
        text.contains("1 change is not on the server") && text.contains("git pull --rebase"),
        "{text}"
    );
    assert_eq!(
        store.waiting(),
        Push::Behind(1, String::new()),
        "the view still says it"
    );
    git(&place.here(), &["pull", "-q", "--rebase"]);
    add(&store, "second").unwrap();
    assert_eq!(store.waiting(), Push::Behind(2, String::new()));
    assert_eq!(store.push(), Push::Done);
    git(&there, &["pull", "-q", "--ff-only"]);
    assert!(
        std::fs::read_to_string(there.join(OPEN_FILE))
            .unwrap()
            .contains("second")
    );
}

#[test]
fn a_folder_without_a_server_says_so_once_and_works() {
    let (place, store) = Place::with_roadmap();
    git(&place.here(), &["branch", "--unset-upstream"]);
    add(&store, "first").unwrap();
    assert_eq!(store.push(), Push::NoServer);
    assert!(store.push().text(store.folder()).contains("only here"));
}

/// A file that was cut at any byte is never taken for a good one: in the middle of an entry it does not read, between two entries it
/// lacks a number that was there.
#[test]
fn a_cut_file_is_named_and_the_last_committed_version_is_shown() {
    let (place, store) = Place::with_roadmap();
    for title in ["first", "second", "third"] {
        add(&store, title).unwrap();
    }
    let good = store.read().unwrap();
    let text = place.text(OPEN_FILE);
    let commits = place.commits();
    let last = text.rfind("\n[[entry]]").unwrap();
    for cut in [
        0,
        5,
        text.find("format").unwrap() + 11,
        last,
        last + 20,
        text.len() - 5,
    ] {
        std::fs::write(place.file(OPEN_FILE), &text[..cut]).unwrap();
        let read = store.read().unwrap();
        let problem = read
            .broken
            .unwrap_or_else(|| panic!("cut at {cut} was taken for good"));
        assert_eq!(read.roadmap, good.roadmap, "cut at {cut}");
        assert_eq!(broken(add(&store, "fourth")), problem);
        assert!(!problem.next.is_empty());
        assert_eq!(
            place.text(OPEN_FILE),
            &text[..cut],
            "the hand edit is left as it is"
        );
    }
    std::fs::remove_file(place.file(OPEN_FILE)).unwrap();
    assert!(broken(add(&store, "fourth")).what.contains("gone"));
    assert_eq!(place.commits(), commits);
    // The control: the whole file is good again.
    std::fs::write(place.file(OPEN_FILE), &text).unwrap();
    assert_eq!(
        add(&store, "fourth").unwrap().snapshot.roadmap.open().len(),
        4
    );
}

#[test]
fn a_hand_edit_is_committed_first_by_itself_and_told() {
    let (place, store) = Place::with_roadmap();
    add(&store, "first").unwrap();
    add(&store, "second").unwrap();
    let commits = place.commits();
    let text = place
        .text(OPEN_FILE)
        .replace("title = \"first\"", "title = \"by hand\"\nhours = 3");
    let text = format!(
        "{text}\n[[entry]]\nid = 7\ntitle = \"new\"\nstate = \"next\"\nadded = 2026-03-02\n"
    );
    std::fs::write(place.file(OPEN_FILE), text).unwrap();
    std::fs::create_dir(place.file("notes")).unwrap();
    std::fs::write(place.file("notes/7.md"), "long text\n").unwrap();
    std::fs::write(place.file("review.md"), "another file").unwrap();
    let mut told = Vec::new();
    let no = store.write(
        "nothing",
        &now(),
        &mut |l| told.push(l.to_string()),
        |m, _| m.done(99, "x", &now()).map(|s| vec![s]),
    );
    assert!(matches!(no, Err(Error::Refused(_))));
    assert_eq!(
        told,
        ["a hand edit was committed first: 1 (title, hours), 7 added"],
        "told, although the change was refused"
    );
    assert_eq!(place.commits(), commits + 1);
    let files = git(&place.here(), &["show", "--format=", "--name-only", "HEAD"]);
    assert_eq!(
        files.split_whitespace().collect::<Vec<_>>(),
        ["notes/7.md", OPEN_FILE],
        "its own files only"
    );
    assert_eq!(store.read().unwrap().others, 1);
    assert_eq!(store.long_note(7).unwrap().as_deref(), Some("long text\n"));
    assert_eq!(store.long_note(1).unwrap(), None);
}

#[test]
fn a_broken_hand_edit_names_file_line_and_next_step_and_nothing_is_written() {
    let (place, store) = Place::with_roadmap();
    add(&store, "first").unwrap();
    add(&store, "second").unwrap();
    let (good, commits) = (place.text(OPEN_FILE), place.commits());
    for (from, to, line, word) in [
        ("\"second\"", "\"second", 12, ""),
        ("id = 2", "id = 1", 10, "twice"),
        ("state = \"next\"", "state = \"soon\"", 7, "soon"),
        (
            "title = \"first\"",
            "title = \"first\"\nneeds = [9]",
            4,
            "9",
        ),
        (
            "title = \"first\"",
            "title = \"first\"\ntags = [\"fast\"]",
            4,
            "fast",
        ),
        (
            "title = \"first\"",
            "title = \"first\"\nneeds = [1]",
            4,
            "itself",
        ),
        (
            "title = \"first\"",
            "title = \"first\"\nkind = \"decision\"",
            4,
            "source",
        ),
    ] {
        std::fs::write(place.file(OPEN_FILE), good.replacen(from, to, 1)).unwrap();
        let problem = broken(add(&store, "third"));
        assert_eq!(
            (problem.file.as_str(), problem.line),
            (OPEN_FILE, Some(line)),
            "{problem}"
        );
        assert!(
            problem.what.contains(word) && !problem.next.is_empty(),
            "{problem}"
        );
    }
    let circle = good
        .replace("title = \"first\"", "title = \"first\"\nneeds = [2]")
        .replace("title = \"second\"", "title = \"second\"\nneeds = [1]");
    std::fs::write(place.file(OPEN_FILE), circle).unwrap();
    assert!(broken(add(&store, "third")).what.contains("1 -> 2 -> 1"));
    assert_eq!(place.commits(), commits);
    // The limit still holds by the last good version, and so does the view.
    assert_eq!(store.read().unwrap().roadmap.open().len(), 2);
}

#[test]
fn only_the_files_of_the_roadmap_are_committed_whatever_else_is_staged() {
    let (place, store) = Place::with_roadmap();
    std::fs::write(place.file("mine.txt"), "staged by a person").unwrap();
    git(&place.here(), &["add", "mine.txt"]);
    add(&store, "first").unwrap();
    let files = git(&place.here(), &["show", "--format=", "--name-only", "HEAD"]);
    assert!(!files.contains("mine.txt"), "{files}");
    assert_eq!(
        git(&place.here(), &["diff", "--cached", "--name-only"]).trim(),
        "mine.txt",
        "still staged"
    );
}

#[test]
fn a_commit_that_fails_puts_the_files_back() {
    let (place, store) = Place::with_roadmap();
    add(&store, "first").unwrap();
    let before = (place.text(OPEN_FILE), place.text(DONE_FILE));
    // A git that is in use by another program.
    let lock = place.here().join(".git").join("index.lock");
    std::fs::write(&lock, "").unwrap();
    let no = add(&store, "second").unwrap_err();
    assert!(matches!(&no, Error::Failed(_)), "{no}");
    assert_eq!((place.text(OPEN_FILE), place.text(DONE_FILE)), before);
    std::fs::remove_file(&lock).unwrap();
    assert!(place.is_clean());
    add(&store, "second").unwrap();
}

/// The way of one card through the files, with the review place given on by itself.
#[test]
fn a_card_goes_from_next_to_done_and_the_ready_one_follows_into_review() {
    let (place, store) = Place::with_roadmap();
    add(&store, "first").unwrap();
    add(&store, "second").unwrap();
    let step = |what: &str,
                f: &dyn Fn(
        &mut devkit_roadmap::Roadmap,
        &Limits,
    ) -> Result<String, devkit_roadmap::Refusal>| {
        store.write(what, &at(MONDAY + 60), &mut |_| (), |m, s| {
            f(m, &s.limits).map(|said| vec![said])
        })
    };
    let later = at(MONDAY + 60);
    start(&store, 1, "work/1").unwrap();
    assert!(matches!(start(&store, 2, "work/2"), Err(Error::Refused(_))));
    step("hand back 1", &|m, l| m.hand_back(1, l, &later)).unwrap();
    start(&store, 2, "work/2").unwrap();
    step("hand back 2", &|m, l| m.hand_back(2, l, &later)).unwrap();
    let cleared = Clearance {
        head: "98ecb7f4f8".into(),
        review: "review.md".into(),
    };
    let said = step("cleared 1", &|m, _| m.cleared(1, cleared.clone(), &later)).unwrap();
    assert_eq!(
        said.said,
        [
            "1 is cleared at 98ecb7f4f8",
            "2 was ready and is in review now"
        ]
    );
    step("done 1", &|m, _| m.done(1, "run 5", &later)).unwrap();
    assert!(
        place.text(DONE_FILE).contains("\"first\"") && !place.text(OPEN_FILE).contains("\"first\"")
    );
    let read = store.read().unwrap().roadmap;
    assert_eq!(
        (read.get(2).unwrap().state, read.finished().len()),
        (State::Review, 1)
    );
    let commits = place.commits();
    let same = step("hand back 2 again", &|m, l| m.hand_back(2, l, &later)).unwrap();
    assert!(
        !same.changed && place.commits() == commits,
        "nothing changed, nothing is committed"
    );
}
