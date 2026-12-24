//! The one removal's rule table (`safe_remove::rules`), one row per class and question: a subject that fails only that question is
//! refused and stays. Each row goes red when its question is taken out of the function; the controls show the same subjects go when
//! nothing is wrong with them.

use super::Fixture;
use paddock_dev::disk::record::{self, Kind as RecordKind, Record};
use paddock_dev::safe_remove::{self, Allow, Fate, Kind, Seen};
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

pub(super) fn long_ago() -> SystemTime {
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
}

fn held_lock(path: &Path) -> InstanceLock {
    match InstanceLock::claim(path).unwrap() {
        Claim::Acquired(l) => l,
        other => panic!("{other:?}"),
    }
}

/// A folder under the fixture with a record of `owner`, 20 days old, and a file deep inside `sub`.
fn recorded(fx: &Fixture, rel: &str, owner: &str, sub: &str) -> PathBuf {
    let dir = fx.root.join(rel);
    std::fs::create_dir_all(dir.join(sub).join("b/c")).unwrap();
    std::fs::write(dir.join(sub).join("b/c/file"), "x\n").unwrap();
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
        "recorded" => (recorded(&fx, "build-x", "dev:worktree-build", "a"), vec![fx.root.clone()]),
        "test-tmp" => (
            recorded(&fx, "tt/abc", paddock_dev::kept_folders::TEST_TMP_OWNER, "a"),
            vec![fx.root.clone()],
        ),
        "scratch" => (
            recorded(&fx, "scratch/notes", paddock_dev::kept_folders::SCRATCH_OWNER, "a"),
            vec![fx.root.clone()],
        ),
        // A build folder without a record: directly under a root, or named by the key of a worktree that is gone.
        "orphan" | "keyed" => {
            worktree = fx.wt.join("gone");
            let rel = match class {
                "orphan" => "old-target".to_string(),
                _ => format!("gen-check/{}", paddock_dev::kept_folders::worktree_key(&worktree)),
            };
            let dir = recorded(&fx, &rel, "x", if class == "orphan" { "debug" } else { "crates/debug" });
            std::fs::remove_file(record::path_of(&dir)).unwrap();
            let mark = if class == "orphan" { "CACHEDIR.TAG" } else { "crates/CACHEDIR.TAG" };
            std::fs::write(dir.join(mark), "Signature").unwrap();
            age_tree(&dir, long_ago());
            (dir, vec![fx.root.clone()])
        }
        // What a full disk takes: a recorded build folder that serves a worktree, a cache in it, and a cache of the job's own folder.
        "kept-build" | "kept-cache" | "own-cache" => {
            worktree = fx.add("w");
            assert_eq!(fx.dev(&["worktree", "release", worktree.to_str().unwrap()]).code, 0);
            let dir = recorded(&fx, "w-crates", "dev:worktree-build", "debug");
            std::fs::write(dir.join("CACHEDIR.TAG"), "Signature").unwrap();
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
        // The `gen-check` folder of a worktree that is there: scratch of its owner, and nobody holds it.
        "gen-check" => {
            worktree = fx.add("w");
            assert_eq!(fx.dev(&["worktree", "release", worktree.to_str().unwrap()]).code, 0);
            let rel = format!("gen-check/{}", paddock_dev::kept_folders::worktree_key(&worktree));
            let dir = recorded(&fx, &rel, "dev:gen-check", "crates/debug");
            std::fs::write(dir.join("crates/CACHEDIR.TAG"), "Signature").unwrap();
            let mut r = record::read(&dir).unwrap().unwrap();
            r.link = worktree.display().to_string();
            record::write(&dir, &r).unwrap();
            age_tree(&dir, long_ago());
            (dir, vec![fx.root.clone()])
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
            std::fs::write(worktree.join("node_modules/.package-lock.json"), "{}\n").unwrap();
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
    }
}

impl Subject {
    /// A folder and a file deep inside it.
    fn sub(&self) -> PathBuf {
        let sub = match self.class {
            "orphan" | "kept-build" | "kept-cache" | "own-cache" => "debug",
            "keyed" | "gen-check" => "crates/debug",
            _ => "a",
        };
        let top = if self.class.ends_with("-cache") {
            self.build()
        } else {
            self.path.clone()
        };
        top.join(sub)
    }

    fn file(&self) -> PathBuf {
        self.sub().join("b/c/file")
    }

    fn remove(&self) -> Result<Fate, String> {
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
            open: &open,
            looked: &|| (self.meanwhile)(self),
            ..Seen::with(self.processes.clone())
        };
        let dry = safe_remove::check_kind(&kind, &self.path, &self.roots, &seen);
        let done = safe_remove::remove_kind(&kind, &self.path, &self.roots, &seen).and_then(|r| match r.did {
            safe_remove::Did::Deleted => Ok(Fate::Deleted),
            safe_remove::Did::SetAside(_) => Ok(Fate::SetAside),
            safe_remove::Did::Partly(rest) => Err(rest.to_string()),
        });
        assert!(done.is_err() || done == dry, "the dry run said {dry:?}, the removal did {done:?}");
        done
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
    ("recorded", "process", |s| s.processes = Ok(vec![s.sub()]), "current folder"),
    (
        "recorded",
        "unknown processes",
        |s| s.processes = Err("no list".into()),
        "cannot be read",
    ),
    (
        "recorded",
        "repository",
        |s| only_copy(&s.fx, &s.sub().join("clone")),
        "a git repository lies in it",
    ),
    (
        "test-tmp",
        "age at any depth",
        |s| std::fs::write(s.file(), "now\n").unwrap(),
        "written in the last",
    ),
    (
        "test-tmp",
        "age: its worktree's disk is away",
        |s| {
            // Only a worktree known to be gone ends the wait; one on a disk that is not mounted is not.
            std::fs::write(s.file(), "now\n").unwrap();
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
    ("test-tmp", "process", |s| s.processes = Ok(vec![s.sub()]), "current folder"),
    (
        "scratch",
        "age at any depth",
        |s| std::fs::write(s.file(), "now\n").unwrap(),
        "written in the last",
    ),
    ("scratch", "process", |s| s.processes = Ok(vec![s.sub()]), "current folder"),
    ("scratch", "open file", |s| s.open = Ok(vec![s.file()]), "folder or file inside"),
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
        "a git repository lies in it",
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
        "gen-check",
        "age at any depth",
        |s| std::fs::write(s.file(), "now\n").unwrap(),
        "written in the last 7 days",
    ),
    ("gen-check", "holder: its worktree's lock", |s| s.lock(), "is locked"),
    ("gen-check", "holder: its worktree's claim", |s| s.claim(), "claimed"),
    ("gen-check", "process", |s| s.processes = Ok(vec![s.sub()]), "current folder"),
    ("gen-check", "open file", |s| s.open = Ok(vec![s.file()]), "folder or file inside"),
    (
        "gen-check",
        "repository",
        |s| {
            only_copy(&s.fx, &s.sub().join("clone"));
            age_tree(&s.path, long_ago());
        },
        "a git repository lies in it",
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
        |s| s.path = s.build().join("debug/b"),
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
        |s| std::fs::write(s.file(), "now\n").unwrap(),
        "written in the last 2 hours",
    ),
    (
        "kept-cache",
        "age: the rest of its build folder",
        |s| std::fs::write(s.file(), "now\n").unwrap(),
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
        |s| s.processes = Ok(vec![s.sub()]),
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
        |s| s.open = Ok(vec![s.file()]),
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
            only_copy(&s.fx, &s.sub().join("clone"));
            age_tree(&s.path, long_ago());
        },
        "a git repository lies in it",
    ),
    (
        "kept-build",
        "ours: more than cargo makes",
        |s| {
            std::fs::write(s.path.join("REPORT.md"), "the only one\n").unwrap();
            age_tree(&s.path, long_ago());
        },
        "more than cargo makes",
    ),
    (
        "own-cache",
        "repository",
        |s| only_copy(&s.fx, &s.path.join("clone")),
        "a git repository lies in it",
    ),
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
        "a git repository lies in it",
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

/// Any repository in a folder keeps it, whatever it holds: an open list of what a repository may hold was wrong in three reviews.
#[test]
fn a_repository_inside_a_folder_keeps_it_whatever_it_holds() {
    type Inside = fn(&Subject, &Path);
    let rows: [(&str, Inside); 4] = [
        ("a clone with everything pushed", |s, at| {
            s.fx.git(&s.fx.root, &["clone", "-q", "origin.git", at.to_str().unwrap()]);
        }),
        ("a repository without a working copy", |s, at| {
            s.fx.git(&s.fx.root, &["clone", "-q", "--bare", "origin.git", at.to_str().unwrap()]);
        }),
        ("a linked worktree", |s, at| {
            s.fx.git(
                &s.fx.primary,
                &["worktree", "add", "-q", "--detach", at.to_str().unwrap(), "origin/main"],
            );
        }),
        ("a damaged repository", |_, at| {
            std::fs::create_dir_all(at).unwrap();
            std::fs::write(at.join(".git"), "gitdir: /nowhere\n").unwrap();
        }),
    ];
    let mut wrong = Vec::new();
    for class in ["recorded", "orphan", "worktree"] {
        for (what, inside) in rows {
            let s = subject(class);
            let at = match class {
                "worktree" => s.path.join("node_modules/pkg/x"),
                _ => s.sub().join("x"),
            };
            inside(&s, &at);
            age_tree(&s.path, long_ago());
            let got = s.remove();
            let named = |e: &String| e.contains("a git repository lies in it") && e.contains("by hand");
            if !(got.as_ref().is_err_and(named) && at.exists()) {
                wrong.push(format!("{class}, {what}: {got:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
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
            "no build folder of cargo",
        ),
        ("ours: a repository", |s| only_copy(&s.fx, &s.path), "holds something else"),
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
            |s| std::fs::write(s.file(), "now\n").unwrap(),
            "written in the last 7 days",
        ),
        ("process", |s| s.processes = Ok(vec![s.sub()]), "current folder"),
        ("unknown processes", |s| s.processes = Err("no list".into()), "cannot be read"),
        ("open file", |s| s.open = Ok(vec![s.file()]), "folder or file inside"),
        ("unknown open files", |s| s.open = Err("no list".into()), "cannot be read"),
        (
            "repository",
            |s| {
                only_copy(&s.fx, &s.sub().join("clone"));
                age_tree(&s.path, long_ago());
            },
            "a git repository lies in it",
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

/// What cargo and npm make again, and the caller's own, is deleted at once; everything else is set aside.
#[test]
fn a_subject_with_nothing_wrong_goes() {
    for (class, fate) in [
        ("recorded", Fate::SetAside),
        ("test-tmp", Fate::SetAside),
        ("scratch", Fate::SetAside),
        ("orphan", Fate::Deleted),
        ("keyed", Fate::Deleted),
        ("gen-check", Fate::Deleted),
        ("run-tmp", Fate::Deleted),
        ("build-output", Fate::Deleted),
        ("lane-output", Fate::Deleted),
        ("worktree", Fate::SetAside),
        ("recorded-worktree", Fate::SetAside),
        ("kept-build", Fate::Deleted),
        ("kept-cache", Fate::Deleted),
        ("own-cache", Fate::Deleted),
    ] {
        let s = subject(class);
        let got = s.remove();
        assert!(got == Ok(fate) && !s.path.exists(), "{class}: {got:?}");
    }
}

/// A folder is a build folder only when nobody put anything of his own at its top: then it can be brought back, whatever its class.
#[test]
fn a_file_of_somebody_else_makes_it_a_folder_that_comes_back() {
    for class in ["gen-check", "build-output"] {
        let s = subject(class);
        match class {
            "gen-check" => std::fs::write(s.path.join("REPORT.md"), "the only one\n").unwrap(),
            _ => std::fs::remove_file(s.path.join(".package-lock.json")).unwrap(),
        }
        age_tree(&s.path, long_ago());
        unused(&s.fx, &s.worktree);
        let got = s.remove();
        assert!(got == Ok(Fate::SetAside) && !s.path.exists(), "{class}: {got:?}");
    }
}

/// A copy carries the hidden record along (`cp -R tt/x evidence`), so what counts as scratch is decided by where it stands.
#[test]
fn a_copied_folder_is_not_scratch_whatever_its_record_says() {
    for class in ["test-tmp", "scratch"] {
        let mut s = subject(class);
        let copy = s.fx.root.join("evidence");
        std::fs::rename(&s.path, &copy).unwrap();
        only_copy(&s.fx, &copy.join("a/clone"));
        age_tree(&copy, long_ago());
        s.path = copy;
        let got = s.remove();
        assert!(
            got.as_ref().is_err_and(|e| e.contains("a git repository lies in it")),
            "{class}: {got:?}"
        );
        std::fs::remove_dir_all(s.path.join("a/clone")).unwrap();
        assert_eq!(s.remove(), Ok(Fate::SetAside), "{class}");
    }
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
            if !(got.is_err() && there.join("sub/thesis.md").is_file()) {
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

/// A link inside a folder that is deleted goes as a link.
#[cfg(unix)]
#[test]
fn a_link_inside_goes_as_a_link() {
    let s = subject("orphan");
    let precious = s.fx.root.join("precious");
    std::fs::create_dir(&precious).unwrap();
    std::fs::write(precious.join("thesis.md"), "the only one\n").unwrap();
    std::os::unix::fs::symlink(&precious, s.sub().join("link")).unwrap();
    age_tree(&s.path, long_ago());
    assert_eq!(s.remove(), Ok(Fate::Deleted));
    assert!(!s.path.exists() && precious.join("thesis.md").is_file());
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

/// The dry run of `disk clean` names a folder once, though more than one of its passes looks at it.
#[cfg(unix)]
#[test]
fn a_dry_run_names_each_folder_once() {
    let s = subject("worktree");
    let (w, dir) = (s.path.to_str().unwrap(), &s.path);
    let note = "owner=implementer:w; branch=w; base=abc; created=2026-01-01T00:00:00Z; by=coordinator; session=999999999@1";
    s.fx.git(&s.fx.primary, &["worktree", "lock", "--reason", note, w]);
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
