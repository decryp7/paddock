//! The one removal's rule table (`safe_remove::rules`), one row per class and question: a subject that fails only that question is
//! refused and stays. Each row goes red when its question is taken out of the function; the controls show the same subjects go when
//! nothing is wrong with them.

use super::Fixture;
use paddock_dev::disk::record::{self, Kind as RecordKind, Record};
use paddock_dev::safe_remove::{self, Allow, Kind, Seen};
use paddock_dev::worktree::git::{Repo, key};
use paddock_env::held_lock::{HeldLock, Mode};
use paddock_proc::{Claim, InstanceLock};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Gives everything at and below `path` the time `at`; a link is left.
pub(super) fn age_tree(path: &Path, at: SystemTime) {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return };
    if meta.is_dir() {
        for e in std::fs::read_dir(path).unwrap().flatten() {
            age_tree(&e.path(), at);
        }
        paddock_testkit::file_time::set_folder_time(path, at);
    } else if meta.is_file() {
        let mut p = meta.permissions();
        #[allow(clippy::permissions_set_readonly_false)] // a test's own file, git's read-only objects included
        p.set_readonly(false);
        std::fs::set_permissions(path, p).unwrap();
        paddock_testkit::file_time::set_folder_time(path, at);
    }
}

fn long_ago() -> SystemTime {
    SystemTime::now() - Duration::from_secs(20 * 86_400)
}

/// Makes the worktree one nothing used for 20 days: every file and folder, its git marks, its record and the lock note.
pub(super) fn unused(fx: &Fixture, path: &Path) {
    use paddock_dev::worktree::note::format_utc;
    let then = long_ago().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let git_dir = PathBuf::from(fx.git(path, &["rev-parse", "--absolute-git-dir"]));
    let lock = git_dir.join("locked");
    if let Ok(note) = std::fs::read_to_string(&lock)
        && let Some(at) = note.find("created=")
    {
        let from = at + "created=".len();
        let to = from + note[from..].find(';').unwrap_or(note.len() - from);
        std::fs::write(&lock, format!("{}{}{}", &note[..from], format_utc(then), &note[to..])).unwrap();
    }
    if let Ok(Some(mut r)) = record::read(path) {
        r.last_used = then;
        record::write(path, &r).unwrap();
    }
    age_tree(path, long_ago());
    age_tree(&git_dir, long_ago());
}

/// What a removal is asked about, and what is known while it is asked.
struct Subject {
    fx: Fixture,
    class: &'static str,
    path: PathBuf,
    worktree: PathBuf,
    roots: Vec<PathBuf>,
    processes: Result<Vec<PathBuf>, String>,
    open: Result<Vec<PathBuf>, String>,
    run_lock: Option<InstanceLock>,
    /// Locks and children that live as long as the row.
    held: Vec<InstanceLock>,
    /// Cargo's lock of a running build.
    cargo: Option<HeldLock>,
    /// What another agent does while the removal looks.
    meanwhile: fn(&Subject),
    /// What another agent does while git removes the worktree.
    during: fn(&Subject),
}

fn held_lock(path: &Path) -> InstanceLock {
    match InstanceLock::claim(path).unwrap() {
        Claim::Acquired(l) => l,
        other => panic!("{other:?}"),
    }
}

/// A folder under the fixture with a record of `owner`, 20 days old.
fn recorded(fx: &Fixture, rel: &str, owner: &str) -> PathBuf {
    let dir = fx.root.join(rel);
    std::fs::create_dir_all(dir.join("a/b/c")).unwrap();
    std::fs::write(dir.join("a/b/c/file"), "x\n").unwrap();
    let mut r = Record::new(RecordKind::Build, owner);
    (r.created, r.last_used) = (1_000_000, 1_000_000);
    record::write(&dir, &r).unwrap();
    age_tree(&dir, long_ago());
    dir
}

/// A repository at `dir` with a commit that is nowhere else.
fn only_copy(fx: &Fixture, dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    fx.git(dir, &["init", "-q"]);
    std::fs::write(dir.join("a.txt"), "work\n").unwrap();
    fx.git(dir, &["add", "a.txt"]);
    fx.git(dir, &["commit", "-qm", "only copy"]);
}

/// A subject of `class` with nothing wrong with it.
fn subject(class: &'static str) -> Subject {
    let fx = Fixture::new();
    std::fs::write(fx.primary.join(".git/info/exclude"), "node_modules/\n/out/\n").unwrap();
    let mut worktree = PathBuf::new();
    let mut run_lock = None;
    let (path, roots) = match class {
        "recorded" => (recorded(&fx, "build-x", "dev:worktree-build"), vec![fx.root.clone()]),
        "test-tmp" => (
            recorded(&fx, "tt/abc", paddock_dev::kept_folders::TEST_TMP_OWNER),
            vec![fx.root.clone()],
        ),
        "scratch" => (
            recorded(&fx, "scratch/notes", paddock_dev::kept_folders::SCRATCH_OWNER),
            vec![fx.root.clone()],
        ),
        // A build folder without a record: directly under a root, or named by the key of a worktree that is gone.
        "orphan" | "keyed" => {
            worktree = fx.wt.join("gone");
            let rel = match class {
                "orphan" => "old-target".to_string(),
                _ => format!("gen-check/{}", paddock_dev::kept_folders::worktree_key(&worktree)),
            };
            let dir = recorded(&fx, &rel, "x");
            std::fs::remove_file(record::path_of(&dir)).unwrap();
            std::fs::create_dir(dir.join("crates")).unwrap();
            let mark = if class == "orphan" { "CACHEDIR.TAG" } else { "crates/CACHEDIR.TAG" };
            std::fs::write(dir.join(mark), "Signature").unwrap();
            age_tree(&dir, long_ago());
            (dir, vec![fx.root.clone()])
        }
        // What a full disk takes: a recorded build folder that serves a worktree, a cache in it, and a cache of the job's own folder.
        "kept-build" | "kept-cache" | "own-cache" => {
            worktree = fx.add("w");
            assert_eq!(fx.dev(&["worktree", "release", worktree.to_str().unwrap()]).code, 0);
            let dir = recorded(&fx, "w-crates", "dev:worktree-build");
            std::fs::create_dir_all(dir.join("debug/incremental/x")).unwrap();
            std::fs::write(dir.join("debug/incremental/x/blob"), "x").unwrap();
            std::fs::write(dir.join("debug/.cargo-lock"), "").unwrap();
            let mut r = record::read(&dir).unwrap().unwrap();
            r.link = worktree.display().to_string();
            record::write(&dir, &r).unwrap();
            age_tree(&dir, long_ago());
            let path = if class == "kept-build" {
                dir
            } else {
                dir.join("debug/incremental")
            };
            (path, vec![fx.root.clone()])
        }
        "run-tmp" => {
            let dir = fx.root.join("tt/abc/r000001");
            std::fs::create_dir_all(&dir).unwrap();
            run_lock = Some(held_lock(&dir.with_extension("lock")));
            (dir, vec![fx.root.join("tt/abc")])
        }
        "build-output" | "lane-output" | "worktree" | "recorded-worktree" => {
            worktree = fx.add(if class == "lane-output" { "ready-check-lane-0" } else { "w" });
            assert_eq!(fx.dev(&["worktree", "release", worktree.to_str().unwrap()]).code, 0);
            std::fs::create_dir_all(worktree.join("node_modules/pkg")).unwrap();
            std::fs::write(worktree.join("node_modules/pkg/index.js"), "x\n").unwrap();
            unused(&fx, &worktree);
            match class {
                "worktree" => (worktree.clone(), vec![worktree.clone()]),
                // A whole worktree as `disk clean` removes it: a recorded folder below a work root.
                "recorded-worktree" => (worktree.clone(), vec![worktree.parent().unwrap().to_path_buf()]),
                _ => (worktree.join("node_modules"), vec![worktree.clone()]),
            }
        }
        other => panic!("{other}"),
    };
    Subject {
        fx,
        class,
        path,
        worktree,
        roots,
        processes: Ok(Vec::new()),
        open: Ok(Vec::new()),
        run_lock,
        held: Vec::new(),
        cargo: None,
        meanwhile: |_| {},
        during: |_| {},
    }
}

impl Subject {
    fn remove(&self) -> Result<(), String> {
        let repo = Repo::discover(&self.fx.primary).unwrap();
        let build = self.build();
        let kind = match self.class {
            "run-tmp" => Kind::RunTmp(self.run_lock.as_ref()),
            "build-output" | "lane-output" => Kind::BuildOutput { worktree: &self.worktree },
            "worktree" => Kind::Worktree {
                repo: &repo,
                allow: Allow::default(),
            },
            "kept-build" => Kind::KeptBuild { build: &self.path },
            "kept-cache" => Kind::KeptBuild { build: &build },
            "own-cache" => Kind::OwnCache { build: &build },
            "orphan" => Kind::Orphan { worktree: None },
            "keyed" => Kind::Orphan {
                worktree: Some(&self.worktree),
            },
            _ => Kind::Recorded,
        };
        let open = || self.open.clone();
        let seen = Seen {
            processes: self.processes.clone(),
            open: &open,
            now: paddock_dev::worktree::note::now_secs(),
            going: None,
            looked: &|| (self.meanwhile)(self),
            removing: &|| (self.during)(self),
        };
        safe_remove::remove_kind(&kind, &self.path, &self.roots, &seen)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn lock_cargo(&mut self) {
        let f = std::fs::File::options()
            .read(true)
            .write(true)
            .open(self.build().join("debug/.cargo-lock"))
            .unwrap();
        self.cargo = HeldLock::try_lock(f, Mode::Exclusive).unwrap();
        assert!(self.cargo.is_some());
    }

    /// The build folder of the kept classes.
    fn build(&self) -> PathBuf {
        self.fx.root.join("w-crates")
    }

    fn claim(&self) {
        let repo = Repo::discover(&self.fx.primary).unwrap();
        paddock_dev::worktree::owners::OwnerStore::open(&repo.common_dir)
            .update(|m| m.claim(&key(&self.worktree), "agent-1", "", "2026-01-01T00:00:00Z"))
            .unwrap();
    }

    /// A lock made now that names no session: it holds.
    fn lock(&self) {
        let note = format!(
            "owner=implementer:w; branch=w; base=abc; created={}; by=coordinator",
            paddock_dev::worktree::note::format_utc(paddock_dev::worktree::note::now_secs())
        );
        self.fx.git(
            &self.fx.primary,
            &["worktree", "lock", "--reason", &note, self.worktree.to_str().unwrap()],
        );
    }
}

fn garble_owners(s: &mut Subject) {
    let repo = Repo::discover(&s.fx.primary).unwrap();
    std::fs::write(repo.common_dir.join("paddock-worktree-owners.json"), "not json").unwrap();
}

type Break = fn(&mut Subject);

/// (class, question, what is wrong, a word of the refusal).
const ROWS: &[(&str, &str, Break, &str)] = &[
    (
        "recorded",
        "ours: a record",
        |s| std::fs::remove_file(record::path_of(&s.path)).unwrap(),
        "owner record",
    ),
    (
        "recorded",
        "ours: below a root",
        |s| s.roots = vec![s.fx.primary.clone()],
        "allowed root",
    ),
    (
        "recorded",
        "process",
        |s| s.processes = Ok(vec![s.path.join("a")]),
        "current folder",
    ),
    (
        "recorded",
        "unknown processes",
        |s| s.processes = Err("no list".into()),
        "cannot be read",
    ),
    ("recorded", "repository", |s| only_copy(&s.fx, &s.path.join("a/clone")), "no remote"),
    (
        "test-tmp",
        "age at any depth",
        |s| std::fs::write(s.path.join("a/b/c/file"), "now\n").unwrap(),
        "written in the last",
    ),
    (
        "test-tmp",
        "age: its worktree's disk is away",
        |s| {
            // Only a worktree known to be gone ends the wait; one on a disk that is not mounted is not.
            std::fs::write(s.path.join("a/b/c/file"), "now\n").unwrap();
            let mut r = record::read(&s.path).unwrap().unwrap();
            r.link = s.fx.root.join("no-such-disk/wt/w").display().to_string();
            record::write(&s.path, &r).unwrap();
        },
        "written in the last",
    ),
    (
        "test-tmp",
        "holder: a run",
        |s| {
            let lock = held_lock(&s.path.join("r000002.lock"));
            s.held.push(lock);
            age_tree(&s.path, long_ago());
        },
        "run holds",
    ),
    (
        "test-tmp",
        "process",
        |s| s.processes = Ok(vec![s.path.join("a")]),
        "current folder",
    ),
    (
        "scratch",
        "age at any depth",
        |s| std::fs::write(s.path.join("a/b/c/file"), "now\n").unwrap(),
        "written in the last",
    ),
    ("scratch", "process", |s| s.processes = Ok(vec![s.path.join("a")]), "current folder"),
    (
        "scratch",
        "open file",
        |s| s.open = Ok(vec![s.path.join("a/b/c/file")]),
        "folder or file inside",
    ),
    (
        "scratch",
        "unknown open files",
        |s| s.open = Err("no list".into()),
        "cannot be read",
    ),
    (
        "run-tmp",
        "ours: a run's name",
        |s| {
            let other = s.path.with_file_name("keep-me");
            std::fs::create_dir_all(&other).unwrap();
            s.path = other;
        },
        "not a run's temp folder",
    ),
    ("run-tmp", "holder: the run's lock", |s| s.run_lock = None, "holds no lock"),
    (
        "build-output",
        "ours: git tracks nothing",
        |s| {
            s.fx.git(&s.worktree, &["add", "-f", "node_modules/pkg/index.js"]);
            unused(&s.fx, &s.worktree);
        },
        "git tracks",
    ),
    (
        "build-output",
        "age anywhere in the worktree",
        |s| {
            std::fs::create_dir_all(s.worktree.join("src/a/b")).unwrap();
            std::fs::write(s.worktree.join("src/a/b/now"), "x").unwrap();
        },
        "written in the last",
    ),
    ("build-output", "holder: a claim", |s| s.claim(), "claimed"),
    ("build-output", "unreadable owner map", |s| garble_owners(s), "owner map"),
    ("build-output", "holder: a lock", |s| s.lock(), "lock"),
    (
        "build-output",
        "process in the worktree",
        |s| s.processes = Ok(vec![s.worktree.clone()]),
        "works in the worktree",
    ),
    (
        "build-output",
        "open file",
        |s| s.open = Ok(vec![s.worktree.join("README.md")]),
        "folder or file inside",
    ),
    (
        "build-output",
        "unknown open files",
        |s| s.open = Err("no list".into()),
        "cannot be read",
    ),
    (
        "build-output",
        "repository",
        |s| {
            only_copy(&s.fx, &s.path.join("pkg/clone"));
            unused(&s.fx, &s.worktree);
        },
        "no remote",
    ),
    (
        "lane-output",
        "holder: a run holds the lane",
        |s| {
            let paddock_dev::kept_folders::lanes::Hold::Taken(l) = paddock_dev::kept_folders::lanes::hold(&s.worktree).unwrap() else {
                panic!("the lane was not free");
            };
            s.held.push(l);
        },
        "holds this lane",
    ),
    (
        "kept-build",
        "ours: a record",
        |s| std::fs::remove_file(record::path_of(&s.path)).unwrap(),
        "no owner record",
    ),
    (
        "kept-cache",
        "ours: an incremental cache",
        |s| s.path = s.build().join("a"),
        "no `incremental` cache",
    ),
    (
        "own-cache",
        "ours: never the whole folder",
        |s| s.path = s.build(),
        "never removed whole",
    ),
    (
        "kept-build",
        "age at any depth",
        |s| std::fs::write(s.path.join("a/b/c/file"), "now\n").unwrap(),
        "written in the last 2 hours",
    ),
    (
        "kept-cache",
        "age: the rest of its build folder",
        |s| std::fs::write(s.build().join("a/b/c/file"), "now\n").unwrap(),
        "written in the last 2 hours",
    ),
    ("kept-build", "holder: a running build", |s| s.lock_cargo(), "held by a build"),
    ("own-cache", "holder: a running build", |s| s.lock_cargo(), "held by a build"),
    ("kept-build", "holder: its worktree's lock", |s| s.lock(), "is locked"),
    ("kept-cache", "holder: its worktree's claim", |s| s.claim(), "claimed"),
    (
        "kept-build",
        "holder: its worktree's disk is away",
        |s| {
            let mut r = record::read(&s.path).unwrap().unwrap();
            r.link = s.fx.root.join("no-such-disk/wt/w").display().to_string();
            record::write(&s.path, &r).unwrap();
            age_tree(&s.path, long_ago());
        },
        "it serves the worktree",
    ),
    (
        "kept-build",
        "process in its worktree",
        |s| s.processes = Ok(vec![s.worktree.clone()]),
        "works in the worktree",
    ),
    (
        "kept-cache",
        "process in its build folder",
        |s| s.processes = Ok(vec![s.build().join("a")]),
        "current folder",
    ),
    (
        "kept-build",
        "unknown processes",
        |s| s.processes = Err("no list".into()),
        "not known",
    ),
    (
        "kept-cache",
        "open file in its build folder",
        |s| s.open = Ok(vec![s.build().join("a/b/c/file")]),
        "folder or file inside",
    ),
    (
        "kept-build",
        "unknown open files",
        |s| s.open = Err("no list".into()),
        "cannot be read",
    ),
    (
        "kept-build",
        "repository",
        |s| {
            only_copy(&s.fx, &s.path.join("a/clone"));
            age_tree(&s.path, long_ago());
        },
        "no remote",
    ),
    ("own-cache", "repository", |s| only_copy(&s.fx, &s.path.join("clone")), "no remote"),
    (
        "worktree",
        "age: a gone owner's lock, used lately",
        |s| {
            let note = format!(
                "owner=implementer:w; branch=w; base=abc; created=2026-01-01T00:00:00Z; by=coordinator; session={}@1",
                std::process::id()
            );
            s.fx.git(
                &s.fx.primary,
                &["worktree", "lock", "--reason", &note, s.worktree.to_str().unwrap()],
            );
            std::fs::write(s.worktree.join("README.md"), "one\n").unwrap();
        },
        "used 0 days ago",
    ),
    (
        "worktree",
        "ours: not the primary",
        |s| s.path = s.fx.primary.clone(),
        "not a linked worktree",
    ),
    ("worktree", "holder: a lock", |s| s.lock(), "locked"),
    ("worktree", "holder: a claim", |s| s.claim(), "claimed"),
    ("worktree", "unreadable owner map", |s| garble_owners(s), "owner map"),
    ("worktree", "process", |s| s.processes = Ok(vec![s.path.clone()]), "current folder"),
    (
        "worktree",
        "unknown processes",
        |s| s.processes = Err("no list".into()),
        "cannot be read",
    ),
    (
        "worktree",
        "repository at depth",
        |s| only_copy(&s.fx, &s.path.join("node_modules/pkg/clone")),
        "no remote",
    ),
    (
        "worktree",
        "uncommitted",
        |s| std::fs::write(s.path.join("new.txt"), "x").unwrap(),
        "uncommitted",
    ),
    ("worktree", "unpushed", |s| s.fx.commit_in(&s.path, "mine.txt"), "no remote"),
    (
        "worktree",
        "stash",
        |s| {
            std::fs::write(s.path.join("s.txt"), "y").unwrap();
            s.fx.git(&s.path, &["add", "s.txt"]);
            s.fx.git(&s.path, &["stash", "push", "-q"]);
        },
        "stash",
    ),
];

#[test]
fn every_question_of_every_class_keeps_the_folder() {
    let mut wrong = Vec::new();
    for (class, question, break_it, word) in ROWS {
        let mut s = subject(class);
        break_it(&mut s);
        let got = s.remove();
        if !(got.as_ref().is_err_and(|e| e.contains(word)) && s.path.exists()) {
            wrong.push(format!("{class} / {question}: {got:?}, exists: {}", s.path.exists()));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// D1: `worktree clean` hands a linked worktree in as [`Kind::Worktree`], `disk clean` as a recorded folder. Both are asked the same
/// questions in the same words, and by git's answer: what the folder's record says it is does not matter.
#[test]
fn a_linked_worktree_is_asked_the_same_whoever_asks() {
    let mut wrong = Vec::new();
    let rows = ROWS
        .iter()
        .filter(|(class, q, _, _)| *class == "worktree" && *q != "ours: not the primary");
    for (_, question, break_it, word) in rows {
        for record_kind in [RecordKind::Worktree, RecordKind::Build] {
            let mut s = subject("recorded-worktree");
            let mut r = record::read(&s.path).unwrap().unwrap();
            r.kind = record_kind;
            record::write(&s.path, &r).unwrap();
            unused(&s.fx, &s.worktree);
            break_it(&mut s);
            let got = s.remove();
            if !(got.as_ref().is_err_and(|e| e.contains(word)) && s.path.exists()) {
                wrong.push(format!("{question}, {record_kind:?}: {got:?}, exists: {}", s.path.exists()));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A worktree nobody named waits seven days, at any depth, like its own `target`; one that is merged does not, nor one its landing or
/// its agent names. `disk clean` asked the time of the top folder only, and 48 hours.
#[test]
fn a_worktree_nobody_named_waits_seven_days_at_any_depth_unless_it_is_merged() {
    let mut wrong = Vec::new();
    for class in ["worktree", "recorded-worktree"] {
        for (what, merged, young, goes) in [
            ("pushed, a file deep inside is new", false, true, false),
            ("pushed, unused for 20 days", false, false, true),
            ("merged, a file deep inside is new", true, true, true),
        ] {
            let s = subject(class);
            s.fx.commit_in(&s.worktree, "mine.txt");
            s.fx.git(&s.worktree, &["push", "-q", "origin", "HEAD:refs/heads/w"]);
            s.fx.git(&s.fx.primary, &["fetch", "-q", "origin"]);
            if merged {
                s.fx.land("w");
            }
            unused(&s.fx, &s.worktree);
            if young {
                std::fs::write(s.worktree.join("node_modules/pkg/index.js"), "new\n").unwrap();
                paddock_testkit::file_time::set_folder_time(&s.worktree.join("node_modules/pkg"), long_ago());
            }
            let got = s.remove();
            let kept = got.as_ref().is_err_and(|e| e.contains("in the last 7 days"));
            if (got.is_ok(), kept, s.path.exists()) != (goes, !goes, !goes) {
                wrong.push(format!("{class}, {what}: {got:?}"));
            }
            if !goes && s.path.exists() {
                // Its own agent, or a person, names it: that is the answer to "does somebody still want it".
                let dropped = s.fx.dev(&["worktree", "drop", s.worktree.to_str().unwrap()]);
                assert!(dropped.code == 0 && !s.path.exists(), "{class}: {} {}", dropped.json, dropped.err);
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A stash of another branch in the shared repository: it holds nothing of this worktree.
fn stash_on_main(fx: &Fixture) {
    std::fs::write(fx.primary.join("README.md"), "stashed\n").unwrap();
    fx.git(&fx.primary, &["stash", "push", "-q"]);
}

/// D1: `refs/stash` is one for all worktrees, so one forgotten stash kept every worktree from `disk clean`. It asks by branch.
#[test]
fn a_stash_of_another_branch_keeps_no_worktree_whoever_asks() {
    for class in ["worktree", "recorded-worktree"] {
        let s = subject(class);
        stash_on_main(&s.fx);
        let got = s.remove();
        assert!(got.is_ok() && !s.path.exists(), "{class}: {got:?}");
    }
}

/// D4: git cannot say which branch a stash names. The first way fails with an error; with the second, git prints nothing and says
/// it succeeded.
#[test]
fn a_stash_that_cannot_be_read_keeps_the_worktree_whoever_asks() {
    type Damage = fn(&Path);
    let ways: [(&str, Damage); 3] = [
        ("its commit is gone", |git| {
            std::fs::write(git.join("refs/stash"), format!("{}\n", "1".repeat(40))).unwrap();
        }),
        ("its log is gone", |git| std::fs::remove_file(git.join("logs/refs/stash")).unwrap()),
        // git leaves a broken ref out, says so on its error output only and succeeds.
        ("its ref is no commit", |git| {
            std::fs::write(git.join("refs/stash"), "damaged\n").unwrap()
        }),
    ];
    for class in ["worktree", "recorded-worktree"] {
        for (what, damage) in ways {
            let s = subject(class);
            stash_on_main(&s.fx);
            damage(&s.fx.primary.join(".git"));
            let got = s.remove();
            assert!(
                got.as_ref().is_err_and(|e| e.contains("could not say")) && s.path.exists(),
                "{class}, {what}: {got:?}"
            );
        }
    }
}

fn own_git_dir(s: &Subject) -> PathBuf {
    PathBuf::from(s.fx.git(&s.worktree, &["rev-parse", "--absolute-git-dir"]))
}

/// What a linked worktree holds that neither its changed files nor its commits show.
#[test]
fn a_linked_worktree_keeps_what_its_files_and_commits_do_not_show() {
    type Hide = fn(&Subject);
    let hidden: [(&str, Hide, &str); 5] = [
        ("a pushed commit", |_| {}, ""),
        (
            "a rebase that stopped, with what it set aside",
            |s| {
                let w = &s.worktree;
                std::fs::write(w.join("README.md"), "ours\n").unwrap();
                s.fx.git(w, &["commit", "-qam", "ours"]);
                s.fx.git(w, &["push", "-q", "origin", "HEAD:refs/heads/w"]);
                std::fs::write(w.join("mine.txt"), "never committed\n").unwrap();
                assert!(!s.fx.git_ok(w, &["rebase", "-q", "--autostash", "--exec", "false", "HEAD~1"]));
            },
            "rebase",
        ),
        (
            "a merge that stopped",
            |s| {
                std::fs::write(
                    own_git_dir(s).join("MERGE_HEAD"),
                    format!("{}\n", s.fx.git(&s.worktree, &["rev-parse", "HEAD"])),
                )
                .unwrap()
            },
            "merge",
        ),
        (
            "a file git was told not to look at",
            |s| {
                s.fx.git(&s.worktree, &["update-index", "--skip-worktree", "mine.txt"]);
                std::fs::write(s.worktree.join("mine.txt"), "changed\n").unwrap();
            },
            "mine.txt",
        ),
        (
            "a file git was told to take as unchanged",
            |s| {
                s.fx.git(&s.worktree, &["update-index", "--assume-unchanged", "mine.txt"]);
                std::fs::write(s.worktree.join("mine.txt"), "changed\n").unwrap();
            },
            "mine.txt",
        ),
    ];
    let mut wrong = Vec::new();
    for (what, inside, word) in hidden {
        let s = subject("worktree");
        s.fx.commit_in(&s.worktree, "mine.txt");
        s.fx.git(&s.worktree, &["push", "-q", "origin", "HEAD:refs/heads/w"]);
        s.fx.git(&s.fx.primary, &["fetch", "-q", "origin"]);
        inside(&s);
        unused(&s.fx, &s.worktree);
        let got = s.remove();
        let right = match word {
            "" => got.is_ok() && !s.path.exists(),
            w => got.as_ref().is_err_and(|e| e.contains(w)) && s.path.exists(),
        };
        wrong.extend((!right).then(|| format!("{what}: {got:?}")));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A repository inside a folder keeps its stricter rule: any stash of a repository of its own, a commit on a detached HEAD, a
/// worktree of it that stands elsewhere; a linked worktree by any lock, one whose owner is gone too.
#[test]
fn a_repository_inside_a_folder_keeps_it_by_the_stricter_rule() {
    type Inside = fn(&Subject, &Path);
    let clone = |s: &Subject| {
        let inner = s.path.join("a/clone");
        s.fx.git(&s.fx.root, &["clone", "-q", "origin.git", inner.to_str().unwrap()]);
        inner
    };
    // A repository inside the clone, in a folder the clone ignores: git asked there answers for the clone when the inner one is damaged.
    fn ignored(s: &Subject, inner: &Path) -> PathBuf {
        std::fs::write(inner.join(".git/info/exclude"), "copies/\n").unwrap();
        let mine = inner.join("copies/mine");
        std::fs::create_dir_all(&mine).unwrap();
        s.fx.git(&mine, &["init", "-q"]);
        std::fs::write(mine.join("draft.md"), "never committed\n").unwrap();
        mine
    }
    let rows: [(&str, Inside, &str); 13] = [
        ("nothing", |_, _| {}, ""),
        ("a repository in it", |s, inner| drop(ignored(s, inner)), "uncommitted"),
        (
            "a repository in it with an empty HEAD",
            |s, inner| std::fs::write(ignored(s, inner).join(".git/HEAD"), "").unwrap(),
            "damaged",
        ),
        (
            "a repository in it without a HEAD",
            |s, inner| std::fs::remove_file(ignored(s, inner).join(".git/HEAD")).unwrap(),
            "damaged",
        ),
        (
            "a repository in it that has lost its objects",
            |s, inner| std::fs::remove_dir_all(ignored(s, inner).join(".git/objects")).unwrap(),
            "damaged",
        ),
        (
            "a bare repository in it",
            |s, inner| {
                let mine = ignored(s, inner);
                std::fs::remove_dir_all(&mine).unwrap();
                s.fx.git(inner, &["clone", "-q", "--bare", ".", "copies/mine.git"]);
            },
            "without a working copy",
        ),
        (
            "a remote in the same folder",
            |s, inner| {
                let other = s.path.join("a/other");
                s.fx.git(&s.fx.root, &["clone", "-q", "origin.git", other.to_str().unwrap()]);
                s.fx.commit_in(inner, "mine.txt");
                s.fx.git(inner, &["remote", "set-url", "origin", "../other"]);
                s.fx.git(inner, &["push", "-q", "origin", "HEAD:refs/heads/mine"]);
                // Each is the other's remote: neither has a commit that is on no remote.
                s.fx.git(&other, &["remote", "set-url", "origin", "../clone"]);
                s.fx.git(&other, &["fetch", "-q", "origin"]);
            },
            "goes with it",
        ),
        (
            "a commit only a tag names",
            |s, inner| {
                s.fx.commit_in(inner, "mine.txt");
                s.fx.git(inner, &["tag", "keep-me"]);
                s.fx.git(inner, &["reset", "-q", "--hard", "HEAD~1"]);
            },
            "keep-me",
        ),
        (
            "a worktree of it elsewhere that is gone",
            |s, inner| {
                let away = s.fx.root.join("away");
                s.fx.git(inner, &["worktree", "add", "-q", "--detach", away.to_str().unwrap()]);
                std::fs::remove_dir_all(away).unwrap();
            },
            "worktree prune",
        ),
        (
            "a stash of another branch",
            |s, inner| {
                std::fs::write(inner.join("README.md"), "stashed\n").unwrap();
                s.fx.git(inner, &["stash", "push", "-q"]);
                s.fx.git(inner, &["checkout", "-q", "-b", "other"]);
            },
            "stash",
        ),
        (
            "a commit on a detached HEAD",
            |s, inner| {
                s.fx.git(inner, &["checkout", "-q", "--detach"]);
                s.fx.commit_in(inner, "mine.txt");
            },
            "no remote",
        ),
        (
            "a worktree of it elsewhere",
            |s, inner| {
                let away = s.fx.root.join("away");
                s.fx.git(inner, &["worktree", "add", "-q", "--detach", away.to_str().unwrap()]);
            },
            "worktree",
        ),
        (
            "a worktree of it elsewhere, listed after one that is gone",
            |s, inner| {
                for name in ["away-1", "away-2"] {
                    s.fx.git(
                        inner,
                        &["worktree", "add", "-q", "--detach", s.fx.root.join(name).to_str().unwrap()],
                    );
                }
                let first = s.fx.git(inner, &["worktree", "list", "--porcelain"]);
                let first = first
                    .lines()
                    .filter_map(|l| l.strip_prefix("worktree "))
                    .nth(1)
                    .unwrap()
                    .to_string();
                std::fs::remove_dir_all(first).unwrap();
            },
            "worktree",
        ),
    ];
    let mut wrong = Vec::new();
    for (what, inside, word) in rows {
        let s = subject("recorded");
        let inner = clone(&s);
        inside(&s, &inner);
        let got = s.remove();
        let right = match word {
            "" => got.is_ok() && !s.path.exists(),
            w => {
                got.as_ref()
                    .is_err_and(|e| e.contains(w) && e.replace('\\', "/").contains("a/clone"))
                    && s.path.exists()
            }
        };
        wrong.extend((!right).then(|| format!("{what}: {got:?}")));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // A linked worktree inside, unused for 20 days: any lock keeps it, one whose session is gone too, and so does what is only in it.
    for (what, goes) in [("nothing", true), ("a lock", false), ("a commit", false)] {
        let s = subject("recorded");
        let inner = s.path.join("a/linked");
        s.fx.git(
            &s.fx.primary,
            &["worktree", "add", "-q", "--detach", inner.to_str().unwrap(), "origin/main"],
        );
        stash_on_main(&s.fx);
        if what == "a commit" {
            s.fx.commit_in(&inner, "mine.txt");
        }
        if what == "a lock" {
            let note = "owner=implementer:w; branch=w; base=abc; created=2026-01-01T00:00:00Z; by=coordinator; session=999999999@1";
            s.fx.git(&s.fx.primary, &["worktree", "lock", "--reason", note, inner.to_str().unwrap()]);
        }
        unused(&s.fx, &inner);
        let got = s.remove();
        assert_eq!((got.is_ok(), s.path.exists()), (goes, !goes), "{what}: {got:?}");
    }
}

/// A landing's checkout is kept by design. `worktree clean` looked at that before it asked; the removal itself did not.
#[test]
fn a_landing_checkout_is_kept_by_the_removal_itself() {
    for class in ["worktree", "recorded-worktree"] {
        let mut s = subject(class);
        let slot = s.fx.path("land-0");
        s.fx.git(
            &s.fx.primary,
            &["worktree", "move", s.path.to_str().unwrap(), slot.to_str().unwrap()],
        );
        (s.path, s.worktree) = (slot.clone(), slot);
        let got = s.remove();
        assert!(
            got.as_ref().is_err_and(|e| e.contains("kept by design")) && s.path.exists(),
            "{class}: {got:?}"
        );
    }
}

/// D3: a build folder without a record is asked its row wherever it was found, and nobody writes it a record.
#[test]
fn a_folder_without_a_record_is_asked_its_own_row() {
    let rows: &[(&str, Break, &str)] = &[
        (
            "ours: a marker",
            |s| {
                let gone = ["CACHEDIR.TAG", "crates/CACHEDIR.TAG"].map(|m| std::fs::remove_file(s.path.join(m)).is_ok());
                assert!(gone.contains(&true));
                age_tree(&s.path, long_ago());
            },
            "it has no cargo",
        ),
        ("ours: a repository", |s| only_copy(&s.fx, &s.path), "git repository"),
        (
            "ours: a record",
            |s| record::write(&s.path, &Record::new(RecordKind::Build, "someone")).unwrap(),
            "has an owner record",
        ),
        (
            "ours: a record that cannot be read",
            |s| std::fs::write(record::path_of(&s.path), "not a record").unwrap(),
            "unreadable",
        ),
        ("ours: below a root", |s| s.roots = vec![s.fx.primary.clone()], "allowed root"),
        (
            "age at any depth",
            |s| std::fs::write(s.path.join("a/b/c/file"), "now\n").unwrap(),
            "written in the last 7 days",
        ),
        ("process", |s| s.processes = Ok(vec![s.path.join("a")]), "current folder"),
        ("unknown processes", |s| s.processes = Err("no list".into()), "cannot be read"),
        (
            "open file",
            |s| s.open = Ok(vec![s.path.join("a/b/c/file")]),
            "folder or file inside",
        ),
        ("unknown open files", |s| s.open = Err("no list".into()), "cannot be read"),
        (
            "repository",
            |s| {
                only_copy(&s.fx, &s.path.join("a/clone"));
                age_tree(&s.path, long_ago());
            },
            "no remote",
        ),
    ];
    let mut wrong = Vec::new();
    for class in ["orphan", "keyed"] {
        for (question, break_it, word) in rows {
            let mut s = subject(class);
            break_it(&mut s);
            let before = std::fs::read(record::path_of(&s.path)).ok();
            let got = s.remove();
            let record = std::fs::read(record::path_of(&s.path)).ok();
            if !(got.as_ref().is_err_and(|e| e.contains(word)) && s.path.exists() && record == before) {
                wrong.push(format!("{class} / {question}: {got:?}, exists: {}", s.path.exists()));
            }
        }
    }
    // Where it lies: a name the tooling keeps, a folder further down, another worktree's key.
    let mut s = subject("orphan");
    let kept = s.fx.root.join("sccache-old");
    std::fs::rename(&s.path, &kept).unwrap();
    s.path = kept;
    wrong.extend(s.remove().err().filter(|e| !e.contains("on purpose")));
    let mut s = subject("keyed");
    let (keyed, other) = (s.path.clone(), s.path.with_file_name("libduckdb"));
    std::fs::rename(&keyed, &other).unwrap();
    (s.class, s.path) = ("orphan", other.clone());
    wrong.extend(s.remove().err().filter(|e| !e.contains("not directly under a root")));
    std::fs::rename(&other, &keyed).unwrap();
    (s.class, s.path) = ("keyed", keyed);
    s.worktree = s.fx.wt.join("another");
    wrong.extend(s.remove().err().filter(|e| !e.contains("key does not name it")));
    assert!(s.path.exists() && wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_subject_with_nothing_wrong_goes() {
    for class in [
        "recorded",
        "test-tmp",
        "scratch",
        "orphan",
        "keyed",
        "run-tmp",
        "build-output",
        "lane-output",
        "worktree",
        "recorded-worktree",
        "kept-build",
        "kept-cache",
        "own-cache",
    ] {
        let s = subject(class);
        let got = s.remove();
        assert!(got.is_ok() && !s.path.exists(), "{class}: {got:?}");
    }
}

/// A copy carries the hidden record along (`cp -R tt/x evidence`), and the record is a label: a copied or moved folder is kept and named,
/// whatever it says. A record written before records named their folder counts as test temp or scratch only in that container.
#[test]
fn a_copied_folder_is_not_what_its_record_says() {
    let mut wrong = Vec::new();
    for class in ["recorded", "test-tmp", "scratch", "kept-build"] {
        for old_record in [false, true] {
            if old_record && !matches!(class, "test-tmp" | "scratch") {
                continue; // skip-ok: nothing in such a record says where the folder stood
            }
            let mut s = subject(class);
            let copy = s.fx.root.join("evidence");
            std::fs::rename(&s.path, &copy).unwrap();
            std::fs::write(copy.join("REPORT.md"), "the only one\n").unwrap();
            if old_record {
                let text = std::fs::read_to_string(record::path_of(&copy)).unwrap();
                let without: Vec<&str> = text.lines().filter(|l| !l.starts_with("path = ")).collect();
                std::fs::write(record::path_of(&copy), without.join("\n")).unwrap();
            }
            age_tree(&copy, long_ago());
            s.path = copy;
            let got = s.remove();
            if !(got.as_ref().is_err_and(|e| e.contains("copied or moved")) && s.path.join("REPORT.md").is_file()) {
                wrong.push(format!("{class}, old record {old_record}: {got:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What was looked at is what goes: another folder, or a link, that stands in its place by then is kept, and so is everything behind
/// the link. A name was taken for the folder.
#[cfg(unix)]
#[test]
fn what_is_put_in_the_folders_place_while_it_is_looked_at_stays() {
    let mut wrong = Vec::new();
    for class in [
        "recorded",
        "test-tmp",
        "scratch",
        "orphan",
        "keyed",
        "build-output",
        "recorded-worktree",
        "worktree",
        "kept-build",
        "kept-cache",
    ] {
        for (what, link) in [("another folder", false), ("a link", true)] {
            let mut s = subject(class);
            let precious = |s: &Subject| s.fx.root.join("precious");
            std::fs::create_dir_all(precious(&s).join("sub")).unwrap();
            std::fs::write(precious(&s).join("sub/thesis.md"), "the only one\n").unwrap();
            s.meanwhile = if link {
                |s| {
                    std::fs::rename(&s.path, s.fx.root.join("moved")).unwrap();
                    std::os::unix::fs::symlink(s.fx.root.join("precious"), &s.path).unwrap();
                }
            } else {
                |s| {
                    std::fs::rename(&s.path, s.fx.root.join("moved")).unwrap();
                    std::fs::rename(s.fx.root.join("precious"), &s.path).unwrap();
                }
            };
            let got = s.remove();
            let there = if link { precious(&s) } else { s.path.clone() };
            if !(got.as_ref().is_err_and(|e| e.contains("another folder or a link")) && there.join("sub/thesis.md").is_file()) {
                wrong.push(format!(
                    "{class}, {what}: {got:?}, there: {}",
                    there.join("sub/thesis.md").is_file()
                ));
            }
            if !s.fx.root.join("moved").exists() {
                wrong.push(format!("{class}, {what}: the folder that was looked at is gone"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A link inside a folder that goes is deleted as a link, and an empty folder that takes the name while the delete runs is not ours.
#[cfg(unix)]
#[test]
fn a_link_inside_goes_as_a_link_and_an_empty_folder_put_there_stays() {
    for swap in [false, true] {
        let mut s = subject("recorded");
        let precious = s.fx.root.join("precious");
        std::fs::create_dir(&precious).unwrap();
        std::fs::write(precious.join("thesis.md"), "the only one\n").unwrap();
        std::os::unix::fs::symlink(&precious, s.path.join("link")).unwrap();
        age_tree(&s.path, long_ago());
        if swap {
            s.during = |s| {
                std::fs::rename(&s.path, s.fx.root.join("moved")).unwrap();
                std::fs::create_dir(&s.path).unwrap();
            };
        }
        let got = s.remove();
        assert_eq!(got.is_err(), swap, "{got:?}");
        assert_eq!(s.path.is_dir(), swap, "{got:?}");
        assert!(precious.join("thesis.md").is_file());
    }
}

/// The same while the delete runs: it goes on in the folder it holds, never through the name.
#[cfg(unix)]
#[test]
fn a_link_put_there_while_the_delete_runs_is_not_followed() {
    for class in ["recorded", "test-tmp", "orphan"] {
        let mut s = subject(class);
        let precious = s.fx.root.join("precious");
        // The same names as in the folder that goes.
        std::fs::create_dir_all(precious.join("a/b/c")).unwrap();
        std::fs::write(precious.join("a/b/c/file"), "the only one\n").unwrap();
        s.during = |s| {
            std::fs::rename(&s.path, s.fx.root.join("moved")).unwrap();
            std::os::unix::fs::symlink(s.fx.root.join("precious"), &s.path).unwrap();
        };
        let got = s.remove();
        assert!(got.is_err() && precious.join("a/b/c/file").is_file(), "{class}: {got:?}");
        assert!(std::fs::symlink_metadata(&s.path).unwrap().is_symlink(), "{class}: the link stays");
    }
}

/// Review P2-5: the questions include a walk of the whole tree, which takes seconds; what is written meanwhile still counts.
#[test]
fn what_another_agent_writes_while_the_removal_looks_keeps_the_worktree() {
    type Meanwhile = fn(&Subject);
    let rows: [(&str, &str, Meanwhile); 4] = [
        ("worktree", "a claim", |s| s.claim()),
        ("worktree", "a new lock note", |s| s.lock()),
        ("build-output", "a claim", |s| s.claim()),
        ("recorded-worktree", "a claim", |s| s.claim()),
    ];
    for (class, what, meanwhile) in rows {
        let mut s = subject(class);
        s.meanwhile = meanwhile;
        let got = s.remove();
        assert!(
            got.as_ref().is_err_and(|e| e.contains("while it was looked at")) && s.path.exists(),
            "{class}, {what}: {got:?}"
        );
    }
}

/// Review P2-10: git takes 26 s for a large tree, and a claim gives up after 15 s; the map's lock is not held over it.
#[test]
fn while_git_removes_the_map_is_free_and_a_claim_is_refused_with_the_reason() {
    let mut s = subject("worktree");
    s.during = |s| {
        let repo = Repo::discover(&s.fx.primary).unwrap();
        let store = paddock_dev::worktree::owners::OwnerStore::open(&repo.common_dir).with_wait(Duration::ZERO);
        store.update(|_| ()).expect("the map's lock is free while git removes");
        let got = s.fx.dev(&["worktree", "claim", s.worktree.to_str().unwrap(), "--agent", "agent-2"]);
        assert!(
            got.code != 0 && got.err.contains("being removed"),
            "{}: {}{}",
            got.code,
            got.json,
            got.err
        );
    };
    let repo = Repo::discover(&s.fx.primary).unwrap();
    s.remove().unwrap();
    assert!(!s.path.exists());
    let store = paddock_dev::worktree::owners::OwnerStore::open(&repo.common_dir);
    assert!(store.read().unwrap().removal_of(&key(&s.path)).is_none(), "the entry is taken off");
}

/// A live remover keeps the worktree from a second one; one that died does not.
#[test]
fn an_entry_of_a_dead_remover_holds_nothing() {
    let gone = paddock_proc::ProcessId::new(999_999_999, paddock_proc::StartTime::from_micros(1));
    let live = paddock_proc::ProcessId::of(std::process::id()).unwrap();
    for (by, goes) in [(live, false), (gone, true)] {
        let s = subject("worktree");
        let repo = Repo::discover(&s.fx.primary).unwrap();
        paddock_dev::worktree::owners::OwnerStore::open(&repo.common_dir)
            .update(|m| m.begin_removal(&key(&s.path), by))
            .unwrap();
        let got = s.remove();
        assert_eq!((got.is_ok(), s.path.exists()), (goes, !goes), "{got:?}");
    }
}

/// Every command that writes the owner map refuses a worktree that is being removed: `add` too, or the remover would take its
/// new entry off with its own.
#[test]
fn every_owner_command_refuses_a_worktree_that_is_being_removed() {
    let s = subject("worktree");
    let repo = Repo::discover(&s.fx.primary).unwrap();
    let store = paddock_dev::worktree::owners::OwnerStore::open(&repo.common_dir);
    let live = paddock_proc::ProcessId::of(std::process::id()).unwrap();
    let new = s.fx.path("later");
    store
        .update(|m| {
            m.begin_removal(&key(&s.path), live);
            m.begin_removal(&key(&new), live);
        })
        .unwrap();
    let w = s.path.to_str().unwrap();
    for args in [
        &["worktree", "claim", w, "--agent", "a"][..],
        &["worktree", "release", w],
        &["worktree", "reassign", w],
        &["worktree", "drop", w],
        &["worktree", "drop", w, "--dry-run"],
        &["worktree", "add", "later", "--base", "origin/main", "--owner", "implementer:later"],
    ] {
        let got = s.fx.dev(args);
        assert!(
            got.code != 0 && got.err.contains("being removed"),
            "{args:?} {}: {}{}",
            got.code,
            got.json,
            got.err
        );
    }
    assert!(s.path.is_dir() && !new.exists());
}

/// Both halves ask: the questions (so a dry run does not list one being removed) and the last look under the lock (a removal that
/// began while this one looked).
#[test]
fn a_live_removal_is_seen_by_the_dry_run_and_by_the_last_look() {
    fn begin(s: &Subject) {
        let repo = Repo::discover(&s.fx.primary).unwrap();
        let live = paddock_proc::ProcessId::of(std::process::id()).unwrap();
        paddock_dev::worktree::owners::OwnerStore::open(&repo.common_dir)
            .update(|m| m.begin_removal(&key(&s.path), live))
            .unwrap();
    }
    let mut s = subject("worktree");
    s.meanwhile = begin;
    let why = s.remove().unwrap_err();
    assert!(why.contains("being removed") && s.path.is_dir(), "{why}");
    let repo = Repo::discover(&s.fx.primary).unwrap();
    let open = || Ok(Vec::new());
    let seen = Seen {
        going: None,
        processes: Ok(Vec::new()),
        open: &open,
        now: paddock_dev::worktree::note::now_secs(),
        looked: &|| {},
        removing: &|| {},
    };
    let kind = Kind::Worktree {
        repo: &repo,
        allow: Allow::default(),
    };
    let dry = safe_remove::check_kind(&kind, &s.path, &s.roots, &seen);
    assert!(dry.as_ref().is_err_and(|e| e.contains("being removed")), "{}", dry.is_ok());
}

/// `drop --dry-run` says what `drop` would do: it asks the removal, so a question `drop` itself does not ask refuses here too.
#[test]
fn a_dry_run_of_drop_refuses_what_the_drop_would_refuse() {
    for args in [&["--dry-run"][..], &[]] {
        let s = subject("worktree");
        std::fs::write(s.path.join("s.txt"), "y").unwrap();
        s.fx.git(&s.path, &["add", "s.txt"]);
        s.fx.git(&s.path, &["stash", "push", "-q"]);
        let got = s.fx.dev(&[&["worktree", "drop", s.path.to_str().unwrap()], args].concat());
        assert!(
            got.code != 0 && got.err.contains("stash names branch") && s.path.is_dir(),
            "{args:?} {}: {}{}",
            got.code,
            got.json,
            got.err
        );
    }
}

/// `drop` does not hold the owner map's lock over git either: a claim meanwhile is answered at once, with the reason.
#[test]
fn a_drop_does_not_hold_the_map_while_git_removes() {
    let fx = Fixture::new();
    let w = fx.add("w");
    let w_arg = w.to_str().unwrap();
    assert_eq!(fx.dev(&["worktree", "release", w_arg]).code, 0);
    let held = fx.fake_held("drop", "worktree remove");
    let dropping = fx
        .cmd(&fx.primary, &["worktree", "drop", w_arg])
        .path_first(&held.path_env)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    held.wait_reached();
    let got = fx.dev(&["worktree", "claim", w_arg, "--agent", "a"]);
    held.release();
    let dropped = dropping.wait_with_output().unwrap();
    assert!(
        got.code != 0 && got.err.contains("being removed"),
        "{}: {}{}",
        got.code,
        got.json,
        got.err
    );
    assert!(
        dropped.status.success() && !w.exists(),
        "{}",
        String::from_utf8_lossy(&dropped.stderr)
    );
    let repo = Repo::discover(&fx.primary).unwrap();
    let map = paddock_dev::worktree::owners::OwnerStore::open(&repo.common_dir).read().unwrap();
    assert!(map.removal_of(&key(&w)).is_none() && map.get(&key(&w)).is_none());
}

/// A removal that was killed leaves a worktree whose files are gone and that git still lists: both cleans say so, with the way back.
#[test]
fn a_removal_that_was_killed_is_called_that() {
    for (what, git_file, recorded) in [
        ("with its `.git`", true, true),
        ("and no record", true, false),
        ("without its `.git`", false, true),
    ] {
        let s = subject("worktree");
        let (w, dir) = (s.path.to_str().unwrap(), &s.path);
        s.fx.commit_in(dir, "merged.txt");
        s.fx.land("w");
        for f in s.fx.git(dir, &["ls-files"]).lines() {
            std::fs::remove_file(dir.join(f)).unwrap();
        }
        std::fs::create_dir_all(dir.join("node_modules/rest")).unwrap();
        if !git_file {
            std::fs::remove_file(dir.join(".git")).unwrap();
        }
        if !recorded {
            std::fs::remove_file(record::path_of(dir)).unwrap();
        }
        let said = s.fx.dev(&["worktree", "clean", "--dry-run"]);
        let row = |json: &serde_json::Value| {
            let kept = json["kept"].as_array().unwrap();
            let mine: Vec<_> = kept.iter().filter(|r| r["path"] == w).collect();
            assert_eq!(mine.len(), 1, "{what}: {json}");
            mine[0]["reason"].as_str().unwrap().to_string()
        };
        let index = s.fx.root.join("i.sqlite");
        let args = [
            "disk",
            "clean",
            "--root",
            s.fx.wt.to_str().unwrap(),
            "--index",
            index.to_str().unwrap(),
        ];
        let disk = super::run_of(s.fx.cmd(&s.fx.primary, &args).env_remove("TMPDIR").output().unwrap());
        for why in [row(&said.json), row(&disk.json)] {
            assert!(why.contains("a removal of it was interrupted"), "{what}: {why}");
        }
        assert_eq!(row(&said.json).contains("git restore"), git_file, "{what}: {}", said.json);
    }
}

/// The dry run of `disk clean` names a folder once, though more than one of its passes looks at it.
#[cfg(unix)]
#[test]
fn a_dry_run_names_each_folder_once() {
    let s = subject("worktree");
    let (w, dir) = (s.path.to_str().unwrap(), &s.path);
    let note = "owner=implementer:w; branch=w; base=abc; created=2026-01-01T00:00:00Z; by=coordinator; session=999999999@1";
    s.fx.git(&s.fx.primary, &["worktree", "lock", "--reason", note, w]);
    let output = dir.join("node_modules/x");
    std::fs::create_dir_all(&output).unwrap();
    let dt = s.fx.wt.parent().unwrap();
    let build = dt.join("w-build");
    std::fs::create_dir_all(&build).unwrap();
    std::fs::write(build.join("CACHEDIR.TAG"), "x").unwrap();
    let mut rec = Record::new(record::Kind::Build, "dev:worktree-build");
    rec.link = w.to_string();
    rec.last_used = 1;
    record::write(&build, &rec).unwrap();
    age_tree(&build, long_ago());
    unused(&s.fx, dir);
    let index = s.fx.root.join("i.sqlite");
    let args = ["disk", "clean", "--root", dt.to_str().unwrap(), "--index", index.to_str().unwrap()];
    let got = super::run_of(s.fx.cmd(&s.fx.primary, &args).env_remove("TMPDIR").output().unwrap());
    let released = &got.json["released_locks"][0]["removed"];
    let lists = [
        released,
        &released[0]["evicted"]["removed"],
        &got.json["removed"],
        &got.json["idle"]["removed"],
    ];
    let named: Vec<&str> = lists
        .iter()
        .flat_map(|l| l.as_array().into_iter().flatten())
        .map(|r| r["path"].as_str().unwrap())
        .collect();
    // The output goes with its worktree.
    assert_eq!(named, [w, build.to_str().unwrap()], "{} {}", got.json, got.err);
}

/// Review D2, case B: `git worktree remove` deletes until something denies it, stops, and forgets the worktree all the same. What it
/// left is reported as partly removed by every command, with what a person does, and the next clean names the folder again: also when git
/// had already deleted the owner record, and never by removing the rest.
#[cfg(unix)]
#[test]
fn a_worktree_git_removes_half_is_reported_so_and_named_again() {
    use std::os::unix::fs::PermissionsExt;
    if !paddock_testkit::denied::modes_bind() {
        paddock_testkit::not_measured!(paddock_testkit::denied::NOT_BOUND);
    }
    let mode = |dir: &Path, m: u32| std::fs::set_permissions(dir, std::fs::Permissions::from_mode(m)).unwrap();
    for (command, recorded) in [
        ("clean", true),
        ("clean", false),
        ("drop", true),
        ("disk", true),
        ("disk, locked", true),
    ] {
        let s = subject("worktree");
        let (w, dir) = (s.path.to_str().unwrap(), &s.path);
        let locked = dir.join("node_modules/locked");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::write(locked.join("held"), "x").unwrap();
        // Merged work, which is what `worktree clean` takes.
        s.fx.commit_in(dir, "merged.txt");
        s.fx.land("w");
        if command == "disk, locked" {
            // The pass that frees the lock of a gone session comes first, and what it leaves half done counts as failed too.
            let note = "owner=implementer:w; branch=w; base=abc; created=2026-01-01T00:00:00Z; by=coordinator; session=999999999@1";
            s.fx.git(&s.fx.primary, &["worktree", "lock", "--reason", note, w]);
        }
        unused(&s.fx, dir);
        if !recorded {
            // As when git came to the record before it came to what stopped it.
            std::fs::remove_file(record::path_of(dir)).unwrap();
        }
        mode(&locked, 0o500);
        let disk = |apply: &str| {
            let (index, tmp) = (s.fx.root.join("i.sqlite"), s.fx.root.join("os-tmp"));
            std::fs::create_dir_all(&tmp).unwrap();
            let args = [
                "disk",
                "clean",
                apply,
                "--root",
                s.fx.wt.to_str().unwrap(),
                "--index",
                index.to_str().unwrap(),
            ];
            // The clean sweeps the temp folder too: the fixture's, never the machine's.
            super::run_of(s.fx.cmd(&s.fx.primary, &args).env("TMPDIR", &tmp).output().unwrap())
        };
        let got = match command {
            "clean" => s.fx.dev(&["worktree", "clean"]),
            "drop" => s.fx.dev(&["worktree", "drop", w]),
            _ => disk("--apply"),
        };
        let what = format!("{command}, recorded {recorded}: {} {}", got.json, got.err);
        let said = if command == "drop" {
            got.err.clone()
        } else {
            assert_eq!(got.json["failed"].as_array().map(Vec::len), Some(1), "{what}");
            assert_eq!(got.json["removed"].as_array().map(Vec::len), Some(0), "{what}");
            got.json["failed"][0]["reason"].to_string()
        };
        for word in [
            "partly removed",
            "Permission denied",
            "bytes are left",
            "git has forgotten the worktree",
            "delete the folder",
        ] {
            assert!(said.contains(word), "{word}: {what}");
        }
        assert!(!said.contains("Nothing was removed"), "{what}");
        // How much of the rest is gone depends on the order the system lists the folder in.
        assert!(locked.join("held").is_file(), "{what}");
        assert!(!s.fx.porcelain().contains(w), "{what}");
        // The next clean names it, dry or not, and takes nothing.
        for apply in ["--dry-run", "--apply"] {
            let again = disk(apply);
            let row = again.json["kept"].as_array().unwrap().iter().find(|r| r["path"] == w);
            assert!(
                row.is_some_and(|r| r["reason"].as_str().unwrap().contains("git lists none there")),
                "{apply} after {command}, recorded {recorded}: {} {}",
                again.json,
                again.err
            );
            assert!(locked.join("held").is_file(), "{apply} after {command}");
        }
        mode(&locked, 0o700);
        let roots = std::slice::from_ref(&s.fx.wt);
        let refused = safe_remove::remove_with(dir, roots, Ok(Vec::new()));
        assert!(refused.is_err() && dir.is_dir(), "a person decides about the rest: {refused:?}");
        // Nor when git had deleted the `.git` file with the rest: then the record alone says what it was.
        let _ = std::fs::remove_file(dir.join(".git"));
        let refused = safe_remove::remove_with(dir, roots, Ok(Vec::new()));
        assert!(
            refused.as_ref().is_err_and(|e| e.to_string().contains("git lists none there")) && dir.is_dir(),
            "{refused:?}"
        );
    }
}
