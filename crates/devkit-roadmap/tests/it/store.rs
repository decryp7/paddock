//! The folder: writers take turns, the server may refuse, and a broken file never becomes the good one.

use crate::common::{MONDAY, Place, at, git, now, quiet_git, titled};
use devkit_roadmap::{
    Clearance, DONE_FILE, Error, Limits, MERGES_FILE, Merge, OPEN_FILE, Push, StartAs, State,
    Store, Written,
};
use paddock_env::held_lock::{HeldLock, Mode};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Mutex, mpsc};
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
    // A push would send the project's own commits too, finished or not: that is for the person who made them.
    assert_eq!(store.push(), Push::Shared);
    assert!(store.waiting().text(&folder).starts_with("not pushed"));
    let server = git(&place.here(), &["ls-remote", "origin", "main"]);
    let first = git(&place.here(), &["rev-list", "--max-parents=0", "HEAD"]);
    assert!(server.starts_with(first.trim()), "{server}");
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

/// A git that talks too much. What is asked of it isn't known then; a commit, of which only the end counts, is made as ever.
#[cfg(unix)]
#[test]
fn an_answer_of_git_that_came_only_in_part_is_none() {
    let place = Place::new();
    let home = place.root.path().to_path_buf();
    let open = |talks_at: &'static str| {
        let home = home.clone();
        Store::open(&place.here(), move || {
            let git = crate::common::quiet_git(&home);
            let mut sh = paddock_proc::command("/bin/sh");
            for (name, value) in git.get_envs() {
                match value {
                    Some(value) => sh.env(name, value),
                    None => sh.env_remove(name),
                };
            }
            let script = format!(
                "git \"$@\"; code=$?; case \" $* \" in *' {talks_at} '*) head -c 5000000 /dev/zero;; esac; exit $code"
            );
            sh.args(["-c", &script, "git"]);
            sh
        })
    };
    let why = open("rev-parse").unwrap_err().to_string();
    assert!(why.contains("printed more than"), "{why}");
    let before = place.commits();
    open("commit").unwrap().init().unwrap();
    assert_eq!(place.commits(), before + 1);
    let store = open("push").unwrap();
    assert_eq!(store.push(), devkit_roadmap::Push::Done);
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
    git(&there, &["commit", "-q", "--allow-empty", "-m", "other"]);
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

/// A server that takes the connection and then says nothing: git itself gives up. Its http helper asks the socket again and again, which a
/// watch for a program that stands still takes for work: it held a push for 901 s.
#[test]
fn a_push_to_a_server_that_says_nothing_ends_by_itself() {
    let (place, store) = Place::with_roadmap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/r.git", server.local_addr().unwrap());
    git(&place.here(), &["remote", "set-url", "origin", &url]);
    let held: Arc<Mutex<Vec<TcpStream>>> = Arc::default();
    let taken = held.clone();
    std::thread::spawn(move || {
        for caller in server.incoming().flatten() {
            taken.lock().unwrap().push(caller);
        }
    });
    let (came_back, wait) = mpsc::channel();
    let end = std::thread::spawn(move || {
        // clock: data — conformance: expiry-under-test — git must give up in this time; else the server hangs up, so the test ends
        let by_itself = wait.recv_timeout(Duration::from_secs(50)).is_ok();
        for caller in held.lock().unwrap().iter() {
            let _ = caller.shutdown(Shutdown::Both);
        }
        by_itself
    });
    add(&store, "first").unwrap();
    // A shorter patience than the crate's; git takes the time from here and the rest from the crate.
    let home = place.root.path().to_path_buf();
    let store = Store::open(&place.here(), move || {
        let mut git = quiet_git(&home);
        git.env("GIT_HTTP_LOW_SPEED_TIME", "2");
        git
    });
    let push = store.unwrap().push();
    let _ = came_back.send(());
    assert!(end.join().unwrap(), "only the server ended it: {push:?}");
    assert!(
        matches!(&push, Push::Behind(1, why) if !why.is_empty()),
        "{push:?}"
    );
}

#[test]
fn a_repository_that_git_cannot_read_is_not_one_without_a_server() {
    let (place, store) = Place::with_roadmap();
    add(&store, "first").unwrap();
    std::fs::write(place.here().join(".git/config"), "[").unwrap();
    let push = store.push();
    assert!(
        matches!(&push, Push::NotKnown(why) if !why.is_empty()),
        "{push:?}"
    );
    let text = push.text(store.folder());
    assert!(text.contains("is not known: "), "{text}");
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

/// Someone committed a broken file by hand and then repaired it: every entry would look new against it.
#[test]
fn a_hand_edit_after_a_broken_commit_is_not_told_as_new_entries() {
    let (place, store) = Place::with_roadmap();
    add(&store, "first").unwrap();
    let good = place.text(OPEN_FILE);
    std::fs::write(place.file(OPEN_FILE), "format = 1\n[[entry]").unwrap();
    git(&place.here(), &["commit", "-q", "-am", "broken"]);
    std::fs::write(place.file(OPEN_FILE), good).unwrap();
    let mut told = Vec::new();
    let written = store.write(
        "add second",
        &now(),
        &mut |l| told.push(l.to_string()),
        |m, _| {
            m.add(titled("second"), State::Next, &now())
                .map(|id| vec![format!("{id} added")])
        },
    );
    written.unwrap();
    assert_eq!(told.len(), 1);
    assert!(told[0].contains("what changed is not known"), "{told:?}");
}

#[test]
fn a_broken_hand_edit_names_file_line_and_next_step_and_nothing_is_written() {
    let (place, store) = Place::with_roadmap();
    add(&store, "first").unwrap();
    add(&store, "second").unwrap();
    let (good, commits) = (place.text(OPEN_FILE), place.commits());
    for (from, to, line, word) in [
        ("\"second\"", "\"second", 13, ""),
        ("id = 2", "id = 1", 11, "twice"),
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

/// An editor saves while git works on the commit, and the commit fails: what the person saved stays, and he is told of it.
#[test]
fn a_save_by_hand_during_a_commit_that_fails_stays() {
    let (place, store) = Place::with_roadmap();
    add(&store, "first").unwrap();
    let done = place.text(DONE_FILE);
    std::fs::write(
        place.file(".git/edited"),
        place.text(OPEN_FILE).replace("\"first\"", "\"by hand\""),
    )
    .unwrap();
    let hook = place.file(".git/hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    paddock_testkit::exe::write_program(
        &hook,
        format!("#!/bin/sh\ncp .git/edited {OPEN_FILE}\nexit 1\n"),
    )
    .unwrap();
    let close = |store: &Store| {
        store.write("done 1", &now(), &mut |_| (), |m, _| {
            m.done(1, "seen", &now()).map(|said| vec![said])
        })
    };
    let no = close(&store).unwrap_err().to_string();
    assert!(
        no.contains(OPEN_FILE) && no.contains("stays as it was saved"),
        "{no}"
    );
    assert!(place.text(OPEN_FILE).contains("\"by hand\""));
    assert_eq!(place.text(DONE_FILE), done, "the other file is taken back");
    std::fs::remove_file(&hook).unwrap();
    close(&store).unwrap();
    assert!(place.text(DONE_FILE).contains("\"by hand\""));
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

/// Git refuses one commit. Afterwards the folder is as it was, and the next command works as if nothing had been.
#[test]
fn a_refused_commit_leaves_nothing_that_stops_the_next_command() {
    let (place, store) = Place::with_roadmap();
    let hold = place.here().join(".git/MERGE_HEAD");
    // During a merge git makes no commit of single files.
    std::fs::write(&hold, git(&place.here(), &["rev-parse", "HEAD"])).unwrap();
    assert!(matches!(add(&store, "first"), Err(Error::Failed(_))));
    std::fs::remove_file(&hold).unwrap();
    assert!(place.is_clean(), "nothing is left, staged or not");
    assert_eq!(add(&store, "second").unwrap().said, ["1 added"]);
}

/// A person staged a change and took it back in the file: git still calls the file changed and would refuse to commit it.
#[test]
fn a_staged_change_that_was_taken_back_stops_no_command() {
    let (place, store) = Place::with_roadmap();
    let good = place.text(OPEN_FILE);
    std::fs::write(place.file(OPEN_FILE), format!("{good}\n")).unwrap();
    git(&place.here(), &["add", OPEN_FILE]);
    std::fs::write(place.file(OPEN_FILE), &good).unwrap();
    add(&store, "first").unwrap();
    assert!(place.is_clean());
}

/// An editor saves while a command thinks: the command says so and writes nothing over it.
#[test]
fn a_save_by_hand_in_the_middle_of_a_command_is_not_written_over() {
    let (place, store) = Place::with_roadmap();
    add(&store, "first").unwrap();
    let edited = place.text(OPEN_FILE).replace("\"first\"", "\"by hand\"");
    let result = store.write("add second", &now(), &mut |_| (), |m, _| {
        std::fs::write(place.file(OPEN_FILE), &edited).unwrap();
        m.add(titled("second"), State::Next, &now()).map(|_| vec![])
    });
    assert!(matches!(result, Err(Error::Busy(_))), "{result:?}");
    assert_eq!(place.text(OPEN_FILE), edited);
    add(&store, "second").unwrap();
    let titles: Vec<String> = store
        .read()
        .unwrap()
        .roadmap
        .all()
        .map(|e| e.title.clone())
        .collect();
    assert_eq!(titles, ["by hand", "second"]);
}

/// A view that looks between the two files of a writer waits for it instead of calling the files broken.
#[test]
fn a_view_between_the_two_files_of_a_writer_is_not_told_that_they_are_broken() {
    let (place, store) = Place::with_roadmap();
    add(&store, "first").unwrap();
    let open = place.text(OPEN_FILE);
    // What a writer that reopens an entry leaves between them: it is in neither.
    let neither = open.split_once("\n[[entry]]").unwrap().0;
    let lock = place.here().join(".git/devkit-roadmap.lock");
    let file = std::fs::OpenOptions::new().write(true).open(lock).unwrap();
    let held = HeldLock::lock(file, Mode::Exclusive).unwrap();
    std::fs::write(place.file(OPEN_FILE), neither).unwrap();
    // The view asks git what changed, reads the files, and asks git for the last commit: at the third start (the first one opened the
    // store) it has read them.
    let (starts, home) = (
        std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        place.root.path().to_path_buf(),
    );
    let count = std::sync::Arc::clone(&starts);
    let view = Store::open(&place.here(), move || {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        crate::common::quiet_git(&home)
    })
    .unwrap()
    .with_wait(paddock_testkit::HANG_GUARD);
    std::thread::scope(|s| {
        let view = s.spawn(|| view.read().unwrap());
        paddock_testkit::wait::wait_until("the view having read the files", || {
            starts.load(std::sync::atomic::Ordering::SeqCst) >= 3
        });
        std::fs::write(place.file(OPEN_FILE), &open).unwrap();
        drop(held);
        assert_eq!(view.join().unwrap().broken, None);
    });
    // The control: files that stay like that are named.
    std::fs::write(place.file(OPEN_FILE), neither).unwrap();
    let broken = store.read().unwrap().broken.unwrap();
    assert!(broken.what.contains("are gone: 1"), "{broken}");
}

/// A server that takes the connection and never answers: the push holds no lock, so others go on writing meanwhile.
#[cfg(unix)]
#[test]
fn a_push_that_hangs_keeps_no_other_writer_waiting() {
    let (place, store) = Place::with_roadmap();
    let (started, go) = (place.file(".git/started"), place.file(".git/go"));
    std::fs::write(
        place.file(".git/silent.sh"),
        ": > .git/started\nwhile [ ! -e .git/go ]; do sleep 0.05; done\nexit 1\n",
    )
    .unwrap();
    git(&place.here(), &["config", "protocol.ext.allow", "always"]);
    git(
        &place.here(),
        &["remote", "set-url", "origin", "ext::sh .git/silent.sh"],
    );
    add(&store, "first").unwrap();
    std::thread::scope(|s| {
        let push = s.spawn(|| store.push());
        paddock_testkit::wait::wait_until("the push asking the server", || {
            started.try_exists().unwrap()
        });
        add(&place.store(), "second").unwrap();
        std::fs::write(&go, "").unwrap();
        assert!(matches!(push.join().unwrap(), Push::Behind(2, why) if !why.is_empty()));
    });
}

/// The machine stopped after the files were replaced and before the commit: the next command commits them and nothing is lost.
#[test]
fn a_stop_between_the_files_and_their_commit_loses_nothing() {
    let (place, store) = Place::with_roadmap();
    add(&store, "first").unwrap();
    let before = place.commits();
    git(&place.here(), &["reset", "-q", "--soft", "HEAD~1"]);
    add(&store, "second").unwrap();
    assert_eq!(place.commits(), before + 1);
    assert_eq!(store.read().unwrap().roadmap.open().len(), 2);
    assert!(place.is_clean());
}

#[test]
fn the_person_is_the_one_git_names_until_the_settings_say_it() {
    let (place, store) = Place::with_roadmap();
    let me = || store.read().unwrap().settings.me;
    assert_eq!(me().as_deref(), Some("Test Writer"));
    std::fs::write(
        place.file("settings.toml"),
        "format = 1\nme = \"maintainer\"\n",
    )
    .unwrap();
    assert_eq!(me().as_deref(), Some("maintainer"));
}

/// A long text that was removed with git, or in the folder only, or added: all of it is committed with the next change.
#[test]
fn a_long_text_that_was_removed_stops_no_command() {
    let (place, store) = Place::with_roadmap();
    std::fs::create_dir(place.file("notes")).unwrap();
    for name in ["notes/1.md", "notes/2.md"] {
        std::fs::write(place.file(name), "long\n").unwrap();
    }
    add(&store, "first").unwrap();
    git(&place.here(), &["rm", "-q", "notes/1.md"]);
    std::fs::remove_file(place.file("notes/2.md")).unwrap();
    std::fs::create_dir_all(place.file("notes")).unwrap();
    std::fs::write(place.file("notes/3.md"), "long\n").unwrap();
    add(&store, "second").unwrap();
    assert!(place.is_clean());
    assert_eq!(
        git(&place.here(), &["ls-tree", "--name-only", "HEAD", "notes/"]).trim(),
        "notes/3.md"
    );
}

/// The state is set back by hand and the clearance forgotten: it must not count any more.
#[test]
fn a_clearance_outside_landing_is_a_fault() {
    let (place, store) = Place::with_roadmap();
    add(&store, "first").unwrap();
    start(&store, 1, "work/1").unwrap();
    let step =
        |f: &dyn Fn(&mut devkit_roadmap::Roadmap) -> Result<String, devkit_roadmap::Refusal>| {
            store
                .write("step", &now(), &mut |_| (), |m, _| f(m).map(|s| vec![s]))
                .unwrap();
        };
    step(&|m| m.hand_back(1, &Limits::default(), &now()));
    step(&|m| {
        let what = Clearance {
            head: "98ecb7f4f8".into(),
            review: "review.md".into(),
        };
        m.cleared(1, what, &now())
    });
    let good = place.text(OPEN_FILE);
    for state in ["review", "building", "next", "parked"] {
        let edited = good.replace("\"landing\"", &format!("\"{state}\""));
        std::fs::write(place.file(OPEN_FILE), edited).unwrap();
        let problem = broken(add(&store, "second"));
        assert!(problem.what.contains("`cleared` belongs to"), "{problem}");
    }
    // And the other way round: nobody could land it.
    let line = good.lines().find(|l| l.starts_with("cleared = ")).unwrap();
    std::fs::write(
        place.file(OPEN_FILE),
        good.replace(&format!("{line}\n"), ""),
    )
    .unwrap();
    let problem = broken(add(&store, "second"));
    assert!(
        problem.what.contains("in landing without a cleared commit"),
        "{problem}"
    );
    std::fs::write(place.file(OPEN_FILE), good).unwrap();
    add(&store, "second").expect("the control");
}

/// One huge file in a folder of notes must not fill the memory; it is named instead.
#[test]
fn a_note_that_is_too_long_to_read_is_named() {
    let (place, store) = Place::with_roadmap();
    std::fs::create_dir(place.file("more")).unwrap();
    std::fs::write(place.file("more/small.md"), "the lamp is green\n").unwrap();
    let huge = std::fs::File::create(place.file("more/huge.md")).unwrap();
    huge.set_len((8 << 20) + 1).unwrap();
    let (texts, unread) = store.notes(&["more".into()]);
    let files: Vec<&str> = texts.iter().map(|t| t.file.as_str()).collect();
    assert_eq!(files, ["more/small.md"]);
    assert_eq!(unread, ["more/huge.md (over 8 MB)"]);
}

/// Someone holds the folder, so the files can't be read a second time: what looks broken may only be half written.
#[test]
fn a_broken_file_that_was_read_beside_a_writer_says_so() {
    let (place, store) = Place::with_roadmap();
    add(&store, "first").unwrap();
    std::fs::write(place.file(OPEN_FILE), "format = 1\n[[entry]").unwrap();
    let alone = store.read().unwrap().broken.unwrap();
    assert!(!alone.what.contains("another command"), "{alone}");
    let lock = place.here().join(".git/devkit-roadmap.lock");
    let file = std::fs::File::options().write(true).open(lock).unwrap();
    let held = HeldLock::lock(file, Mode::Exclusive).unwrap();
    let seen = store.with_wait(Duration::ZERO).read().unwrap();
    let beside = seen.broken.unwrap();
    assert!(beside.what.contains("another command writes"), "{beside}");
    assert_eq!(seen.roadmap.open().len(), 1, "the last committed one");
    drop(held);
}

/// A link that leads to itself can be looked at by nobody.
#[cfg(unix)]
#[test]
fn what_nobody_can_look_at_is_not_called_missing() {
    use std::os::unix::fs::symlink;
    let (place, store) = Place::with_roadmap();
    std::fs::create_dir(place.file("more")).unwrap();
    symlink(place.file("more/a.md"), place.file("more/a.md")).unwrap();
    let (texts, unread) = store.notes(&["more".into()]);
    assert!(texts.is_empty());
    assert_eq!(unread.len(), 1);
    assert!(unread[0].contains("a.md"), "{unread:?}");
    std::fs::remove_file(place.file(OPEN_FILE)).unwrap();
    symlink(place.file(OPEN_FILE), place.file(OPEN_FILE)).unwrap();
    let why = store.read().unwrap_err().to_string();
    assert!(why.contains("cannot be looked at"), "{why}");
}

/// The long notes of all entries at once. One that can't be read is named with its reason and hides no other.
#[test]
fn the_long_notes_are_read_together_and_a_bad_one_hides_no_other() {
    let (place, store) = Place::with_roadmap();
    assert_eq!(
        store.long_notes(),
        Ok(Default::default()),
        "no folder is no note"
    );
    let folder = place.file(devkit_roadmap::NOTES_FOLDER);
    std::fs::create_dir(&folder).unwrap();
    for (name, text) in [
        ("7.md", &b"seven"[..]),
        ("12.md", b"\xff\xfe"),
        ("007.md", b"another file"),
        ("plan.md", b"no entry's"),
        ("8.txt", b"no note"),
    ] {
        std::fs::write(folder.join(name), text).unwrap();
    }
    std::fs::create_dir(folder.join("9.md")).unwrap();
    // Empty on the disk, and too large to read.
    let large = std::fs::File::create(folder.join("13.md")).unwrap();
    large.set_len((8 << 20) + 1).unwrap();
    let notes = store.long_notes().unwrap();
    assert_eq!(notes.keys().copied().collect::<Vec<_>>(), [7, 9, 12, 13]);
    assert_eq!(notes[&13], Err("it has over 8 MB".into()));
    assert_eq!(notes[&7], Ok("seven".into()));
    assert_eq!(notes[&12], Err("it is not UTF-8 text".into()));
    assert!(notes[&9].is_err(), "a folder is no text");
    // The folder itself can't be read: which entries have a note is not known then.
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::write(&folder, "a file in its place").unwrap();
    let why = store.long_notes().unwrap_err();
    assert!(why.contains("notes cannot be read"), "{why}");
}

/// The merges of a landing go into the commit of its entries, and into one of their own when no entry changes.
#[test]
fn a_landing_writes_its_merges_down() {
    let (place, store) = Place::with_roadmap();
    assert_eq!(store.merges(), Ok(vec![]), "no file is none");
    let merge = |branch: &str, commit: &str, files: &[&str]| Merge {
        branch: branch.into(),
        commit: commit.into(),
        conflicts: Ok(files.iter().map(|f| f.to_string()).collect()),
    };
    let first = merge("work/7", "98ecb7f4f8", &["a.rs", "b.rs"]);
    let second = merge("work/8", "98ecb7f4f9", &[]);
    let before = place.commits();
    let land = |merges: &[Merge], title: Option<&str>| {
        store
            .write_landing(
                "the end of a landing",
                &now(),
                &mut |_| {},
                merges,
                |m, _| {
                    if let Some(title) = title {
                        m.add(titled(title), State::Next, &now())?;
                    }
                    Ok(vec![])
                },
            )
            .unwrap()
    };
    assert!(land(std::slice::from_ref(&first), Some("one")).changed);
    assert_eq!(place.commits(), before + 1, "one commit for both");
    assert!(land(std::slice::from_ref(&second), None).changed);
    assert_eq!(place.commits(), before + 2);
    // The same landing again changes nothing.
    assert!(!land(&[first.clone(), second.clone()], None).changed);
    assert!(place.commits() == before + 2 && place.is_clean());
    assert_eq!(store.merges(), Ok(vec![first, second.clone()]));

    // One without its commit is refused, with the reason.
    let landed = land(&[merge("work/9", "main", &[])], None);
    assert!(
        landed.said[0].contains("`main` is no commit"),
        "{:?}",
        landed.said
    );
    assert!(!landed.changed && store.merges().unwrap().len() == 2);

    // A broken file: the entries are written, the file stays as it is, and both that and its line are said.
    let broken = "format = 1\n\n[[merge]]\nbranch = 7\n";
    std::fs::write(place.file(MERGES_FILE), broken).unwrap();
    let why = store.merges().unwrap_err();
    assert!(why.starts_with("roadmap-landings.toml:4: "), "{why}");
    let landed = land(&[second], Some("two"));
    assert!(
        landed.said[0].starts_with(
            "how the merges of this landing went is not written down: roadmap-landings.toml:4: "
        ),
        "{:?}",
        landed.said
    );
    assert_eq!(place.text(MERGES_FILE), broken);
    assert!(place.is_clean(), "a change by hand is committed as it is");
    assert_eq!(store.read().unwrap().roadmap.open().len(), 2);
}
