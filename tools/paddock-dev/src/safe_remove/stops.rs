//! A stop half way (a power cut, a killed git) is no end: the next command finishes what it was, or prints a step that works. The table
//! stops after every [`step`] of setting aside, bringing back and the second delete, so a new step is in it by itself.

use super::*;
use crate::safe_remove::aside::{self, Finished, Item, State};
use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

type Look = Box<dyn FnMut(&'static str)>;

thread_local! {
    static LOOK: RefCell<Option<Look>> = const { RefCell::new(None) };
}

/// See [`super::step`] of a built program: the look of [`during`] is told.
pub(crate) fn step(name: &'static str) {
    if let Some(mut look) = LOOK.take() {
        look(name);
        LOOK.set(Some(look));
    }
}

/// The program ends here.
struct Stop;

/// Runs `op`, telling `look` each step; `None` when it stopped there.
fn during<T>(look: impl FnMut(&'static str) + 'static, op: impl FnOnce() -> T) -> Option<T> {
    LOOK.set(Some(Box::new(look)));
    let done = catch_unwind(AssertUnwindSafe(op));
    LOOK.take();
    done.map_or_else(|e| if e.is::<Stop>() { None } else { resume_unwind(e) }, Some)
}

fn git(dir: &Path, args: &[&str]) {
    let out = crate::git_env::git().args(args).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

const DAY: u64 = 86_400;

/// What stands there and is set aside.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Thing {
    Worktree,
    /// A folder that may hold work.
    Folder,
    /// One that cargo makes again.
    Build,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Op {
    There,
    Back,
    End,
}

struct World {
    _d: tempfile::TempDir,
    base: PathBuf,
    kind: Thing,
    path: PathBuf,
}

impl World {
    fn new(kind: Thing) -> World {
        let d = tempfile::tempdir().unwrap();
        let base = winpath::real(d.path()).unwrap();
        let path = base.join("w");
        if kind == Thing::Worktree {
            let made = paddock_testkit::git_fixture::template("disk-stops", include_str!("stops.rs"), |build, _| {
                git(build, &["init", "-q", "-b", "main"]);
                paddock_testkit::git_fixture::lf_only(build);
                std::fs::write(build.join("REPORT.md"), "whole").unwrap();
                git(build, &["add", "."]);
                let who = [
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                ];
                git(build, &[&who[..], &["commit", "-q", "-m", "one"]].concat());
                git(build, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
            });
            let primary = base.join("primary");
            paddock_testkit::git_fixture::copy_tree(&made, &primary);
            git(&primary, &["worktree", "add", "-q", "--lock", "-b", "mine", path.to_str().unwrap()]);
        } else {
            std::fs::create_dir_all(path.join("debug")).unwrap();
            std::fs::write(path.join("CACHEDIR.TAG"), "Signature").unwrap();
            if kind == Thing::Folder {
                std::fs::write(path.join("REPORT.md"), "whole").unwrap();
            }
            record::write(&path, &crate::disk::record::Record::new(record::Kind::Build, "implementer:t")).unwrap();
        }
        World { _d: d, base, kind, path }
    }

    fn repo(&self) -> Repo {
        Repo::discover(&self.base.join("primary")).unwrap()
    }

    fn items(&self) -> Vec<Item> {
        aside::items(&self.base.join(aside::DIR)).unwrap()
    }

    /// Where the one thing lies that is set aside, or would.
    fn slot(&self) -> PathBuf {
        self.items()[0].dir().join("w")
    }

    /// Git's own folder of the worktree.
    fn admin(&self) -> PathBuf {
        self.base.join("primary/.git/worktrees/w")
    }

    fn set_aside(&self) {
        let open = || Ok(Vec::new());
        let seen = Seen {
            open: &open,
            ..Seen::with(Ok(Vec::new()))
        };
        let roots = [self.base.clone()];
        let done = if self.kind == Thing::Worktree {
            let allow = Allow {
                lock: true,
                claim: Claimant::Anybody,
                current_folder: true,
                covered_head: None,
            };
            let repo = self.repo();
            remove_kind(&Kind::Worktree { repo: &repo, allow }, &self.path, &roots, &seen)
        } else {
            remove_kind(&Kind::Recorded, &self.path, &roots, &seen)
        };
        drop(done.unwrap());
    }

    /// A clean nine days after somebody was shown what waits; what it kept, and why.
    fn clean(&self) -> Vec<String> {
        let now = crate::worktree::note::now_secs();
        let open = || Ok(Vec::new());
        let seen = Seen {
            open: &open,
            now: now + 9 * DAY,
            ..Seen::with(Ok(Vec::new()))
        };
        let ended = |i: Item| match aside::finish(&i, &seen, true) {
            Finished::Kept(why) | Finished::Unknown(why) | Finished::Waits(why) => Some(why),
            Finished::Went(Did::Partly(rest), _) => Some(rest.to_string()),
            Finished::Went(..) | Finished::Tidied => None,
        };
        aside::named(self.items(), now).into_iter().filter_map(ended).collect()
    }

    fn back(&self) -> Vec<String> {
        let back = |i: Item| match aside::back(&i, None) {
            Ok(b) if b.note.is_empty() => None,
            Ok(b) => Some(b.note),
            Err(why) => Some(why),
        };
        self.items().into_iter().filter_map(back).collect()
    }

    fn run(&self, op: Op) {
        match op {
            Op::There => self.set_aside(),
            Op::Back => assert_eq!(self.back(), Vec::<String>::new()),
            Op::End => assert_eq!(self.clean(), Vec::<String>::new()),
        }
    }

    /// Why it does not stand at its place as it did.
    fn broken(&self) -> Option<String> {
        if self.kind == Thing::Build {
            return (!self.path.join("CACHEDIR.TAG").is_file()).then(|| "it is not there".into());
        }
        if std::fs::read_to_string(self.path.join("REPORT.md")).ok().as_deref() != Some("whole") {
            return Some("its file is not there".into());
        }
        if self.kind == Thing::Folder {
            return None;
        }
        let list = crate::worktree::git::every_worktree(&self.repo()).unwrap();
        let listed = list.iter().any(|w| key(Path::new(&w.path)) == key(&self.path));
        let state = crate::git::git_text(&self.path, &["status", "--porcelain", "--branch"]).unwrap_or_else(|| "no answer".into());
        (!listed || state.trim() != "## mine").then(|| format!("listed {listed}, git status: {state}"))
    }
}

/// What a stop inside git leaves, by the step before git starts: git's order is its own, so these states are made by hand.
fn inside_git(step: &str) -> &'static [&'static str] {
    match step {
        // Git renames the folder first and writes its link after that; a write that was cut off leaves an empty one.
        "git moves it" => &["", "moved", "moved, an empty link"],
        // Git takes its own folder of the worktree away file by file, in no order.
        "git ends it" => &["", "no HEAD", "no index", "no gitdir", "no commondir"],
        // Half of the files are gone.
        "forgotten" => &["", "one file less"],
        _ => &[""],
    }
}

fn leave(w: &World, op: Op, state: &str) {
    let (here, there) = if op == Op::There {
        (w.path.clone(), w.slot())
    } else {
        (w.slot(), w.path.clone())
    };
    match state {
        "" => {}
        "moved" | "moved, an empty link" => {
            std::fs::rename(here, there).unwrap();
            if state != "moved" {
                std::fs::write(w.admin().join("gitdir"), "").unwrap();
            }
        }
        "one file less" => {
            let going = w.items()[0].dir().join(".going");
            let one = ["REPORT.md", "CACHEDIR.TAG"].map(|f| going.join(f));
            std::fs::remove_file(one.iter().find(|p| p.exists()).unwrap()).unwrap();
        }
        no => std::fs::remove_file(w.admin().join(no.strip_prefix("no ").unwrap())).unwrap(),
    }
}

/// Stops the `n`th step of `op` and leaves `state`; then a clean and the way back, the one or the other `first`. What is wrong then.
fn after_a_stop(kind: Thing, op: Op, n: usize, state: &str, back_first: bool) -> Result<(), String> {
    let w = World::new(kind);
    if op != Op::There {
        w.set_aside();
    }
    let mut left = n;
    let look = move |_: &'static str| match left {
        0 => resume_unwind(Box::new(Stop)),
        _ => left -= 1,
    };
    assert!(during(look, || w.run(op)).is_none(), "step {n} of {op:?} is not there");
    leave(&w, op, state);

    // It may be gone only when its week was over, or its delete had begun.
    let waits = w.items().iter().any(|i| matches!(i.state, State::Waits(..)));
    let ends = op == Op::End || kind == Thing::Build;
    let may_go = w.path.symlink_metadata().is_err() && if waits { !back_first } else { ends };
    let mut said = Vec::new();
    if back_first {
        said.push(w.back());
    }
    for kept in w.clean() {
        if !kept.contains("disk back") {
            return Err(format!("the clean names no way on: {kept}"));
        }
        said.push(vec![kept]);
    }
    if !w.items().is_empty() {
        said.push(w.back());
    }
    let left = w.items();
    if !left.is_empty() {
        return Err(format!("this is left: {left:?}; {said:?}"));
    }
    if may_go && w.path.symlink_metadata().is_err() {
        let listed = kind == Thing::Worktree && crate::worktree::git::every_worktree(&w.repo()).unwrap().len() > 1;
        return if listed {
            Err(format!("git still lists it; {said:?}"))
        } else {
            Ok(())
        };
    }
    w.broken().map_or(Ok(()), |why| Err(format!("{why}; {said:?}")))
}

#[test]
fn a_stop_after_any_step_has_a_way_on() {
    let mut rows = Vec::new();
    for (kind, op) in [
        (Thing::Worktree, Op::There),
        (Thing::Worktree, Op::Back),
        (Thing::Worktree, Op::End),
        (Thing::Folder, Op::There),
        (Thing::Folder, Op::Back),
        (Thing::Folder, Op::End),
        (Thing::Build, Op::There),
    ] {
        let w = World::new(kind);
        if op != Op::There {
            w.set_aside();
        }
        let steps = std::rc::Rc::new(RefCell::new(Vec::new()));
        let seen = steps.clone();
        assert!(during(move |s| seen.borrow_mut().push(s), || w.run(op)).is_some());
        let steps = steps.take();
        assert!(steps.len() > 2, "{kind:?} {op:?}: {steps:?}");
        println!("{kind:?} {op:?}: {steps:?}");
        for (n, step) in steps.iter().enumerate() {
            for state in inside_git(step) {
                rows.extend([false, true].map(|back_first| (kind, op, n, *step, *state, back_first)));
            }
        }
    }
    let (count, rows) = (rows.len(), std::sync::Mutex::new(rows));
    let wrong = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                loop {
                    let Some((kind, op, n, step, state, back_first)) = rows.lock().unwrap().pop() else {
                        return;
                    };
                    if let Err(why) = after_a_stop(kind, op, n, state, back_first) {
                        let first = if back_first { "back" } else { "clean" };
                        let row = format!("{kind:?} {op:?}, stopped at {n} `{step}` {state}, then {first}: {why}");
                        wrong.lock().unwrap().push(row);
                    }
                }
            });
        }
    });
    let mut wrong = wrong.into_inner().unwrap();
    wrong.sort();
    assert!(
        wrong.is_empty(),
        "{} of {count} stops have no way on:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// There, back and "now it is being deleted" are renames under the one lock of the set-aside folder.
#[test]
fn every_rename_is_made_under_the_lock() {
    let w = World::new(Thing::Folder);
    let lock = w.base.join(aside::DIR).join(".lock");
    for (op, at) in [
        (Op::There, "renamed"),
        (Op::Back, "back"),
        (Op::There, "renamed"),
        (Op::End, "going"),
    ] {
        let (held, lock) = (std::rc::Rc::new(RefCell::new(None)), lock.clone());
        let seen = held.clone();
        let look = move |step: &'static str| {
            if step == at {
                *seen.borrow_mut() = Some(matches!(InstanceLock::claim(&lock), Ok(paddock_proc::Claim::Held)));
            }
        };
        during(look, || w.run(op));
        assert_eq!(held.take(), Some(true), "{op:?} at `{at}`");
    }
}

/// Between the look and the lock somebody else may take it, or change its note.
#[test]
fn what_changed_since_it_was_looked_at_is_left_as_it_is() {
    let w = World::new(Thing::Folder);
    w.set_aside();
    let note = w.items()[0].dir().join("note.toml");
    let change = |from: &str, to: &str| {
        let text = std::fs::read_to_string(&note).unwrap();
        assert!(text.contains(from), "{text}");
        std::fs::write(&note, text.replace(from, to)).unwrap();
    };
    // Its week does not begin by an old look.
    let old = w.items();
    change("Recorded", "Scratch");
    let now = crate::worktree::note::now_secs();
    assert_eq!(aside::named(old.clone(), now), old);
    assert!(!std::fs::read_to_string(&note).unwrap().contains("named"));
    // Nor does a clean take it: somebody was here while it asked who uses it.
    let item = aside::named(w.items(), now).remove(0);
    let open = || {
        change("Scratch", "Recorded");
        Ok(Vec::new())
    };
    let seen = Seen {
        open: &open,
        now: now + 9 * DAY,
        ..Seen::with(Ok(Vec::new()))
    };
    let got = aside::finish(&item, &seen, true);
    assert!(matches!(&got, Finished::Kept(why) if why.contains("changed while")), "{got:?}");
    assert!(w.slot().join("REPORT.md").is_file());
}

/// Only "nothing is there" says that a thing is gone. Any other answer is not known, and then its note stays.
#[cfg(unix)]
#[test]
fn a_thing_that_cannot_be_looked_at_is_not_gone() {
    let w = World::new(Thing::Folder);
    w.set_aside();
    let note = w.items()[0].dir().join("note.toml");
    let text = std::fs::read_to_string(&note).unwrap();
    // The system refuses to look up a name of this length.
    let long = w.base.join("x".repeat(300));
    std::fs::write(&note, text.replace(w.path.to_str().unwrap(), long.to_str().unwrap())).unwrap();
    let state = w.items().remove(0).state;
    assert!(
        matches!(&state, State::Unknown(why) if why.contains("cannot be looked at")),
        "{state:?}"
    );
    assert_eq!(w.clean().len(), 1);
    assert!(note.is_file());
}
