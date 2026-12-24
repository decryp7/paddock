//! The one removal's rule table (`safe_remove::rules`), one row per class and question: a subject that fails only that question is
//! refused and stays. Each row goes red when its question is taken out of the function; the controls show the same subjects go when
//! nothing is wrong with them.

use super::Fixture;
use paddock_dev::disk::record::{self, Kind as RecordKind, Record};
use paddock_dev::safe_remove::{self, Allow, Kind, Seen};
use paddock_dev::worktree::git::{Repo, key};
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
        // A `merge ready-check` lane's own build folder, which its size cap may take while it is new.
        "lane-cap" => {
            worktree = fx.add("ready-check-lane-0");
            std::fs::write(fx.primary.join(".git/info/exclude"), "target/\n").unwrap();
            std::fs::create_dir_all(worktree.join("crates/target/debug")).unwrap();
            std::fs::write(worktree.join("crates/Cargo.toml"), "[workspace]\n").unwrap();
            fx.git(&worktree, &["add", "crates/Cargo.toml"]);
            std::fs::write(worktree.join("crates/target/debug/a"), "x").unwrap();
            (worktree.join("crates/target"), vec![worktree.clone()])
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
        meanwhile: |_| {},
        during: |_| {},
    }
}

impl Subject {
    fn remove(&self) -> Result<(), String> {
        let repo = Repo::discover(&self.fx.primary).unwrap();
        let kind = match self.class {
            "run-tmp" => Kind::RunTmp(self.run_lock.as_ref()),
            "build-output" | "lane-output" | "lane-cap" => Kind::BuildOutput {
                worktree: &self.worktree,
                over_cap: self.class == "lane-cap",
            },
            "worktree" => Kind::Worktree {
                repo: &repo,
                allow: Allow::default(),
            },
            _ => Kind::Recorded,
        };
        let open = || self.open.clone();
        let seen = Seen {
            processes: self.processes.clone(),
            open: &open,
            now: paddock_dev::worktree::note::now_secs(),
            looked: &|| (self.meanwhile)(self),
            removing: &|| (self.during)(self),
        };
        safe_remove::remove_kind(&kind, &self.path, &self.roots, &seen).map(|_| ())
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
        "lane-cap",
        "process in the lane",
        |s| s.processes = Ok(vec![s.worktree.clone()]),
        "current folder",
    ),
    (
        "lane-cap",
        "ours: one of the lane's build folders",
        |s| {
            std::fs::create_dir_all(s.worktree.join("other/target")).unwrap();
            s.path = s.worktree.join("other/target");
        },
        "no cargo or node output",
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

#[test]
fn a_subject_with_nothing_wrong_goes() {
    for class in [
        "recorded",
        "test-tmp",
        "scratch",
        "run-tmp",
        "build-output",
        "lane-output",
        "lane-cap",
        "worktree",
        "recorded-worktree",
    ] {
        let s = subject(class);
        let got = s.remove();
        assert!(got.is_ok() && !s.path.exists(), "{class}: {got:?}");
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
