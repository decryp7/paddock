//! Every question, at the real removal, with the thing there and with an answer that cannot be had; a stop after every step; and what
//! happens to something that starts meanwhile. Everything is made below a temp folder of the test. The files other processes have open are
//! given to the removal: on Windows they cannot be read, so a real clean is refused there (`disk::clean`'s own test).

use super::*;
use crate::disk::record::Record;
use crate::env_health::folders::LOCK_FILES;
use crate::kept_folders::land_slots;
use crate::worktree::git::Repo;
use paddock_env::held_lock::{HeldLock, Mode};
use paddock_testkit::git_fixture::{REPO_CONFIG, copy_tree, template};
use std::cell::Cell;
use std::collections::BTreeMap;
#[cfg(unix)]
use std::os::unix::fs::{PermissionsExt, symlink};
use std::panic::{AssertUnwindSafe, catch_unwind};

struct World {
    _dir: tempfile::TempDir,
    root: PathBuf,
    primary: PathBuf,
}

fn git(dir: &Path, args: &[&str]) {
    let out = crate::git_env::git().args(args).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn put(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A repository, a linked worktree of it named `name` (`wt`) and one build output or test leftover of each kind, all eight days old.
fn world(name: &str) -> World {
    let made = template("disk-leftover", include_str!("tests.rs"), |build, _| {
        git(build, &["init", "-q", "-b", "main"]);
        let config = std::fs::read_to_string(build.join(".git/config")).unwrap();
        std::fs::write(
            build.join(".git/config"),
            config + REPO_CONFIG + "[user]\n\tname = t\n\temail = t@example.invalid\n",
        )
        .unwrap();
        put(&build.join(".gitignore"), "target/\nnode_modules\n.paddock-owner.toml\n");
        put(&build.join("web/node_modules/kept.js"), "tracked");
        git(build, &["add", "-f", ".gitignore", "web/node_modules/kept.js"]);
        git(build, &["commit", "-q", "-m", "chore: base"]);
    });
    let dir = tempfile::tempdir().unwrap();
    let base = winpath::real(dir.path()).unwrap();
    let w = World {
        root: base.join("dev-targets"),
        primary: base.join("primary"),
        _dir: dir,
    };
    copy_tree(&made, &w.primary);
    let wt = w.root.join("wt").join(name);
    std::fs::create_dir_all(w.root.join("wt")).unwrap();
    git(&w.primary, &["worktree", "add", "-q", "--detach", wt.to_str().unwrap()]);
    let wt = wt.as_path();
    record(wt, Kind::Worktree, "implementer:t", None);
    cargo_output(&wt.join("crates/target"));
    put(&wt.join("node_modules/.package-lock.json"), "{}");
    put(&wt.join("node_modules/pkg/index.js"), "x");
    // npm links the packages of the workspace at its top: the link goes, what it names stays.
    #[cfg(unix)]
    symlink(wt.join("web"), wt.join("node_modules/web")).unwrap();
    cargo_output(&w.root.join("no-record"));
    let recorded = w.root.join("recorded");
    cargo_output(&recorded);
    record(&recorded, Kind::Build, "implementer:t", Some(wt));
    let keyed = w.root.join("gen-check/keyed");
    cargo_output(&keyed.join("crates"));
    record(&keyed, Kind::Build, "implementer:t", Some(wt));
    let tests = w.root.join("tt/keyed");
    put(&tests.join(".tmpA/notes"), "x");
    git(&tests, &["init", "-q", "--bare", ".tmpA/origin.git"]);
    git(&tests, &["init", "-q", ".tmpA/clone"]);
    let config = tests.join(".tmpA/clone/.git/config");
    let text = std::fs::read_to_string(&config).unwrap() + "[remote \"origin\"]\n\turl = ../origin.git\n";
    std::fs::write(config, text).unwrap();
    record(&tests, Kind::Build, TEST_TMP_OWNER, Some(wt));
    w.age();
    w
}

fn cargo_output(at: &Path) {
    put(&at.join("CACHEDIR.TAG"), "Signature");
    for lock in LOCK_FILES {
        put(&at.join("debug").join(lock), "");
    }
    put(&at.join("debug/.fingerprint/a/x"), "x");
    put(&at.join("debug/build/a/fingerprint"), "x");
    put(&at.join("debug/out/lib.rlib"), &"x".repeat(9000));
}

fn record(dir: &Path, kind: Kind, owner: &str, link: Option<&Path>) {
    let mut r = Record::new(kind, owner);
    r.link = link.map_or(String::new(), |l| l.display().to_string());
    record::write(dir, &r).unwrap();
}

/// Gives everything at and below `path` the time `days` ago, the same to all; a link keeps its own.
fn age(path: &Path, days: u64) {
    date(path, std::time::SystemTime::now() - Duration::from_secs(days * 86_400 + 3_600));
}

fn date(path: &Path, at: std::time::SystemTime) {
    let m = path.symlink_metadata().unwrap();
    if m.is_symlink() {
        return;
    }
    if m.is_dir() {
        for e in std::fs::read_dir(path).unwrap() {
            date(&e.unwrap().path(), at);
        }
    }
    paddock_env::file_time::set_modified(path, at).unwrap();
}

/// The kinds with the folder of each in [`world`].
const TARGET: &str = "target";
const NPM: &str = "node_modules";
const ORPHAN: &str = "no-record";
const RECORDED: &str = "recorded";
const KEYED: &str = "gen-check";
const TESTS: &str = "tt";
const ALL: [&str; 6] = [TARGET, NPM, ORPHAN, RECORDED, KEYED, TESTS];

impl World {
    fn wt(&self) -> PathBuf {
        std::fs::read_dir(self.root.join("wt")).unwrap().next().unwrap().unwrap().path()
    }

    fn at(&self, kind: &str) -> PathBuf {
        match kind {
            TARGET => self.wt().join("crates/target"),
            NPM => self.wt().join("node_modules"),
            KEYED | TESTS => self.root.join(kind).join("keyed"),
            _ => self.root.join(kind),
        }
    }

    fn age(&self) {
        age(&self.root, 8);
        age(&self.primary, 8);
    }

    /// `step` hears of the moves and deletes only, not of the moment before the second look at the age.
    fn remove_with(&self, kind: &str, open: &dyn Fn() -> ProcessFolders, step: &dyn Fn(&Path)) -> Result<Gone, Stays> {
        let looked = Cell::new(false);
        self.remove_from_the_locks(kind, open, &|p| {
            if looked.replace(true) {
                step(p);
            }
        })
    }

    fn remove_from_the_locks(&self, kind: &str, open: &dyn Fn() -> ProcessFolders, step: &dyn Fn(&Path)) -> Result<Gone, Stays> {
        let wt = self.wt();
        let what = match kind {
            TARGET | NPM => What::InWorktree(&wt),
            TESTS => What::TestTmp,
            _ => What::Build,
        };
        let now = crate::worktree::note::now_secs();
        remove(what, &self.at(kind), std::slice::from_ref(&self.root), &Look { now, open, step })
    }

    /// Whether the folder went: all of it, or in one that cargo may build in all but its locks, its marks and our record.
    fn went(&self, kind: &str) -> bool {
        fn files(dir: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap()) {
                if e.file_type().unwrap().is_dir() {
                    files(&e.path(), out);
                } else {
                    out.push(e.file_name().into_string().unwrap());
                }
            }
        }
        if [NPM, TESTS].contains(&kind) || !self.at(kind).try_exists().unwrap() {
            return !self.at(kind).try_exists().unwrap() && self.moved().is_empty();
        }
        let mut left = Vec::new();
        files(&self.at(kind), &mut left);
        let locks = LOCK_FILES.iter().all(|l| left.contains(&l.to_string()));
        let known = ["CACHEDIR.TAG", ".rustc_info.json", record::FILE];
        locks && self.moved().is_empty() && left.iter().all(|f| known.contains(&f.as_str()) || LOCK_FILES.contains(&f.as_str()))
    }

    /// Every file of the folder with its text.
    fn content(&self, kind: &str) -> BTreeMap<PathBuf, String> {
        fn add(dir: &Path, out: &mut BTreeMap<PathBuf, String>) {
            for e in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap()) {
                let t = e.file_type().unwrap();
                if t.is_dir() {
                    add(&e.path(), out);
                } else if t.is_file() {
                    out.insert(e.path(), String::from_utf8_lossy(&std::fs::read(e.path()).unwrap()).into_owned());
                }
            }
        }
        let mut out = BTreeMap::new();
        add(&self.at(kind), &mut out);
        out
    }

    /// The test leftovers that removals moved something to.
    fn moved(&self) -> Vec<PathBuf> {
        let all = std::fs::read_dir(self.root.join("tt"))
            .into_iter()
            .flatten()
            .map(|e| e.unwrap().path());
        all.filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("removing-"))
            .collect()
    }

    /// What the next clean does with what removals moved.
    fn clear_moved(&self) {
        let look = Look {
            now: crate::worktree::note::now_secs(),
            open: &|| Ok(Vec::new()),
            step: &|_| {},
        };
        for p in self.moved() {
            remove(What::TestTmp, &p, std::slice::from_ref(&self.root), &look).unwrap();
        }
    }

    fn remove(&self, kind: &str) -> Result<Gone, Stays> {
        self.remove_with(kind, &|| Ok(Vec::new()), &|_| {})
    }
}

#[test]
fn an_old_folder_of_each_kind_goes_and_its_neighbours_stay() {
    for kind in ALL {
        let w = world("w");
        let (wt, look) = (w.wt(), |days: u64| Look {
            now: crate::worktree::note::now_secs() - (8 - days) * 86_400,
            open: &|| Ok(Vec::new()),
            step: &|_| {},
        });
        let what = match kind {
            TARGET | NPM => What::InWorktree(&wt),
            TESTS => What::TestTmp,
            _ => What::Build,
        };
        let roots = std::slice::from_ref(&w.root);
        assert_eq!(check(what, &w.at(kind), roots, &look(6)), Err(Stays::Young), "{kind}: six days");
        let would = check(what, &w.at(kind), roots, &look(8)).unwrap();
        assert!(w.at(kind).try_exists().unwrap(), "{kind}: a check deletes nothing");
        let gone = w.remove(kind).unwrap();
        assert!(gone.freed > Some(0) && w.went(kind), "{kind}: {gone:?}");
        assert_eq!(gone.freed.unwrap() + gone.left.unwrap(), would, "{kind}");
        assert_eq!(gone.left, bytes_in(&w.at(kind)), "{kind}");
        // There is nothing left to do, and a clean of the next day says so.
        if w.at(kind).try_exists().unwrap() {
            assert_eq!(w.remove(kind), Err(Stays::Empty), "{kind}");
        }
        for other in ALL.iter().filter(|o| **o != kind) {
            assert!(w.at(other).try_exists().unwrap(), "{kind} took {other}");
        }
        assert_eq!(
            std::fs::read_to_string(wt.join("web/node_modules/kept.js")).unwrap(),
            "tracked",
            "{kind}"
        );
        git(&wt, &["diff", "--quiet", "HEAD"]);
    }
}

/// The folder around an output keeps its time, so the next output of the same idle worktree goes too.
#[test]
fn an_idle_worktree_loses_all_its_outputs_in_one_clean() {
    let w = world("w");
    assert!(w.remove(NPM).is_ok() && w.remove(TARGET).is_ok());
}

type Change = fn(&World);

/// One row for each question: what is changed, the kinds it keeps, and the words of the reason. The words "not known" and "cannot be" mark
/// an answer that cannot be had.
#[test]
fn each_question_keeps_the_folder_also_when_it_has_no_answer() {
    let rows: &[(&str, Change, &[&str], &str)] = &[
        // Ours?
        (
            "a file of somebody",
            |w| put(&w.at(ORPHAN).join("REPORT.md"), "x"),
            &[ORPHAN],
            "do not make",
        ),
        (
            "the same in ours",
            |w| put(&w.at(RECORDED).join("notes/a.md"), "x"),
            &[RECORDED],
            "do not make",
        ),
        (
            "no cargo mark",
            |w| std::fs::remove_file(w.at(TARGET).join("CACHEDIR.TAG")).unwrap(),
            &[TARGET],
            "no output",
        ),
        (
            "git tracks a file",
            |w| git(&w.wt(), &["add", "-f", "crates/target/debug/out/lib.rlib"]),
            &[TARGET],
            "git tracks",
        ),
        (
            "git doesn't ignore it",
            |w| put(&w.wt().join(".gitignore"), "\n"),
            &[TARGET, NPM],
            "does not ignore",
        ),
        (
            "git can't answer",
            |w| put(&w.primary.join(".git/worktrees/w/index"), "junk"),
            &[TARGET, NPM],
            "git could not say",
        ),
        (
            "no record in tt",
            |w| std::fs::remove_file(record::path_of(&w.at(TESTS))).unwrap(),
            &[TESTS],
            "no recorded",
        ),
        (
            "the record is damaged",
            |w| put(&record::path_of(&w.at(RECORDED)), "x = ["),
            &[RECORDED],
            "record is unreadable",
        ),
        (
            "the record is a folder",
            |w| {
                std::fs::remove_file(record::path_of(&w.at(TESTS))).unwrap();
                std::fs::create_dir(record::path_of(&w.at(TESTS))).unwrap();
            },
            &[TESTS],
            "record is unreadable",
        ),
        (
            "a repository in the worktree",
            |w| put(&w.wt().join("crates/.git"), "gitdir: x"),
            &[TARGET],
            "repository inside",
        ),
        #[cfg(unix)]
        (
            "it is a link",
            |w| {
                for k in [TARGET, ORPHAN] {
                    std::fs::rename(w.at(k), w.root.join(format!("moved-{k}"))).unwrap();
                    symlink(w.root.join(format!("moved-{k}")), w.at(k)).unwrap();
                }
            },
            &[TARGET, ORPHAN],
            "symlink",
        ),
        // Old?
        (
            "the checkout can't be read",
            |w| std::fs::remove_file(w.primary.join(".git/worktrees/w/HEAD")).unwrap(),
            &[TARGET, NPM],
            "git could not",
        ),
        // In use?
        (
            "one of cargo's locks can't be opened",
            |w| {
                for (k, lock) in [(TARGET, 0), (ORPHAN, 1), (RECORDED, 2)] {
                    let lock = w.at(k).join("debug").join(LOCK_FILES[lock]);
                    std::fs::remove_file(&lock).unwrap();
                    std::fs::create_dir(&lock).unwrap();
                }
            },
            &[TARGET, ORPHAN, RECORDED],
            "whether a build runs is not known",
        ),
        (
            "a locked worktree",
            |w| git(&w.primary, &["worktree", "lock", w.wt().to_str().unwrap()]),
            &[TARGET, NPM, RECORDED, KEYED, TESTS],
            "locked",
        ),
        (
            "an agent's claim",
            |w| {
                let store = crate::worktree::owners::OwnerStore::open(&w.primary.join(".git"));
                store
                    .update(|m| m.claim(&crate::worktree::git::key(&w.wt()), "a1", "t", "now"))
                    .unwrap();
            },
            &[TARGET, NPM, RECORDED, KEYED, TESTS],
            "claimed",
        ),
        (
            "the claims can't be read",
            |w| {
                put(&crate::worktree::owners::OwnerStore::open(&w.primary.join(".git")).file(), "{");
            },
            &[TARGET, NPM, RECORDED, KEYED, TESTS],
            "owner map cannot be read",
        ),
        (
            "git doesn't list the worktree",
            |w| std::fs::remove_file(w.wt().join(".git")).unwrap(),
            &[RECORDED, KEYED, TESTS],
            "worktree",
        ),
        // Windows knows it: nothing is there below a file.
        #[cfg(unix)]
        (
            "whether the worktree is there is not known",
            |w| {
                for (k, owner) in [(RECORDED, "implementer:t"), (KEYED, "implementer:t"), (TESTS, TEST_TMP_OWNER)] {
                    record(&w.at(k), Kind::Build, owner, Some(&w.primary.join(".gitignore/w")));
                }
            },
            &[RECORDED, KEYED, TESTS],
            "not known",
        ),
        // A repository?
        (
            "a repository in a build folder",
            |w| {
                for k in [TARGET, NPM, ORPHAN] {
                    git(&w.at(k), &["init", "-q", "debug/out"]);
                }
            },
            &[TARGET, NPM, ORPHAN],
            "it is a repository",
        ),
        (
            "a server",
            |w| git(&w.at(TESTS).join(".tmpA/clone"), &["remote", "set-url", "origin", "https://h/x"]),
            &[TESTS],
            "connected to https",
        ),
        (
            "the settings can't be read",
            |w| {
                std::fs::remove_file(w.at(TESTS).join(".tmpA/clone/.git/config")).unwrap();
            },
            &[TESTS],
            "config cannot be read",
        ),
    ];
    for (name, change, keeps, words) in rows {
        // The change writes: the age is set again, so that no row is kept as "young".
        let w = world("w");
        change(&w);
        w.age();
        for kind in *keeps {
            let got = w.remove(kind);
            let why = match &got {
                Err(Stays::Kept(why) | Stays::NotOurs(why)) => why.clone(),
                other => panic!("{name}, {kind}: {other:?}"),
            };
            assert!(why.contains(words), "{name}, {kind}: {why}");
            assert!(w.at(kind).try_exists().unwrap(), "{name}, {kind}");
        }
    }
}

/// Where `run` keeps what it knows, its logs and the state of the versions before it, asked of `run`'s own settings and not of the list: each
/// stays, also when it holds nothing but old build output. The same content under another name may go, so it is the name that keeps it. This
/// only asks and deletes nothing.
#[test]
fn the_folders_of_run_stay_whatever_is_in_them() {
    let d = tempfile::tempdir().unwrap();
    let root = winpath::real(d.path()).unwrap().join("dev-targets");
    let env = std::collections::HashMap::from([(crate::places::DEV_TARGETS_ENV.to_string(), root.display().to_string())]);
    let around = crate::run_step::around(d.path(), &env);
    let look = Look {
        now: crate::worktree::note::now_secs(),
        open: &|| Ok(Vec::new()),
        step: &|_| {},
    };
    let asked = |at: &Path| {
        cargo_output(at);
        age(at, 8);
        check(What::Build, at, std::slice::from_ref(&root), &look)
    };
    assert!(asked(&root.join("somebodys")).is_ok());
    // What a stopped removal left goes, whatever is still in it; the same under another name is somebody's.
    let half = |name: &str| {
        let at = root.join(name);
        std::fs::create_dir_all(at.join("debug/x")).unwrap();
        std::fs::write(at.join("notes"), "x").unwrap();
        age(&at, 8);
        check(What::Build, &at, std::slice::from_ref(&root), &look)
    };
    assert!(half("w-0123-crates.going").is_ok());
    assert!(matches!(half("w-0123-crates"), Err(Stays::NotOurs(_))));
    let own: Vec<PathBuf> = around.state.into_iter().chain(around.runs).chain(around.earlier).collect();
    assert_eq!(own.len(), 3, "{own:?}");
    for at in own {
        assert_eq!(at.parent(), Some(root.as_path()));
        let got = asked(&at);
        assert!(matches!(&got, Err(Stays::NotOurs(_))), "{}: {got:?}", at.display());
    }
}

/// The place and the name decide too: each folder holds old build output, and is somebody's or a machine's.
#[test]
fn a_build_folder_in_another_place_or_with_a_protected_name_stays() {
    let w = world("w");
    let look = Look {
        now: crate::worktree::note::now_secs(),
        open: &|| Ok(Vec::new()),
        step: &|p| panic!("{} goes", p.display()),
    };
    let not_ours = |what: What<'_>, at: &Path| {
        let got = remove(what, at, std::slice::from_ref(&w.root), &look);
        assert!(matches!(&got, Err(Stays::NotOurs(_))), "{}: {got:?}", at.display());
    };
    for name in PROTECTED
        .map(String::from)
        .into_iter()
        .chain(["runner-1", "Sccache-old", ".hidden", "a/b"].map(String::from))
    {
        let at = w.root.join(&name);
        // `wt`, `tt` and `gen-check` are there and hold no output of cargo at their top; one below each is no direct child.
        cargo_output(&at);
        age(&at, 8);
        not_ours(What::Build, &at);
    }
    // A record makes a folder ours only where our tools make them.
    let elsewhere = w.root.join("a/b");
    record(&elsewhere, Kind::Build, TEST_TMP_OWNER, None);
    age(&elsewhere, 8);
    not_ours(What::Build, &elsewhere);
    not_ours(What::TestTmp, &elsewhere);
    // The primary checkout is no linked worktree.
    let primary = w.root.join("primary");
    std::fs::rename(&w.primary, &primary).unwrap();
    record(&primary, Kind::Worktree, "x", None);
    cargo_output(&primary.join("target"));
    not_ours(What::InWorktree(&primary), &primary.join("target"));
}

/// macOS and Windows find a folder by a name in other capitals too. The clean compares the names that the disk has: the folder stays when
/// it is asked for by another one, and a process or a worktree is seen whatever the record says.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn another_spelling_of_a_path_is_seen_through() {
    let w = world("w");
    let look = Look {
        now: crate::worktree::note::now_secs(),
        open: &|| Ok(Vec::new()),
        step: &|_| {},
    };
    let got = remove(What::Build, &w.root.join("NO-RECORD"), std::slice::from_ref(&w.root), &look);
    assert!(matches!(&got, Err(Stays::Kept(why)) if why.contains("another spelling")), "{got:?}");
    record(&w.at(RECORDED), Kind::Build, "implementer:t", Some(&w.root.join("WT/W")));
    w.age();
    let shell = w.wt().join("web");
    let got = w.remove_with(RECORDED, &|| Ok(vec![shell.clone()]), &|_| {});
    assert!(
        matches!(&got, Err(Stays::Kept(why)) if why.contains("works in its worktree")),
        "{got:?}"
    );
    assert!(
        w.remove(RECORDED).is_ok(),
        "the control: nobody works there, and git knows the worktree"
    );
}

/// The mover is the last to ask it. Nothing can be made below a file, so nothing is written even without the barrier.
#[test]
fn a_unit_test_moves_nothing_outside_the_temp_folder() {
    let outside = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let going = Going {
        path: &outside.join("x"),
        root: &outside,
        bytes: 0,
        parts: Vec::new(),
        locks: CargoLocks::default(),
        slot: None,
        free: &|_| Ok(()),
        step: &|_| {},
    };
    let got = going.remove();
    assert!(
        matches!(&got, Err(Stays::Kept(why)) if why.contains("this is a test run")),
        "{got:?}"
    );
}

/// A worktree that is gone holds nothing: what was made for it goes.
#[test]
fn what_belongs_to_a_worktree_that_is_gone_goes() {
    let w = world("w");
    std::fs::rename(w.wt(), w.root.join("elsewhere")).unwrap();
    for kind in [RECORDED, KEYED, TESTS] {
        let look = Look {
            now: crate::worktree::note::now_secs(),
            open: &|| Ok(Vec::new()),
            step: &|_| {},
        };
        let what = if kind == TESTS { What::TestTmp } else { What::Build };
        let before = w.content(kind);
        let got = remove(what, &w.at(kind), std::slice::from_ref(&w.root), &look);
        // Windows moves no folder with an open file in it, and cargo's locks are open: such a build folder stays, and says so.
        if cfg!(windows) && kind != TESTS {
            assert!(
                matches!(&got, Err(Stays::Kept(why)) if why.contains("cannot be moved away")),
                "{kind}: {got:?}"
            );
            assert!(w.content(kind) == before && w.moved().is_empty(), "{kind}");
            continue;
        }
        assert!(got.is_ok(), "{kind}: {got:?}");
        assert!(
            !w.at(kind).try_exists().unwrap() && w.moved().is_empty(),
            "{kind}: nobody builds there again"
        );
    }
}

/// Somebody wrote one file: for an output in a worktree anywhere in it, for the others in the folder.
#[test]
fn one_new_file_at_any_depth_or_a_checkout_keeps_the_folder() {
    for (kind, file) in [
        (TARGET, "wt/w/src/deep/new.rs"),
        (NPM, "wt/w/crates/target/debug/out/new.rlib"),
        (ORPHAN, "no-record/debug/out/new.rlib"),
        (RECORDED, "recorded/debug/out/new.rlib"),
        (KEYED, "gen-check/keyed/crates/debug/out/new.rlib"),
        (TESTS, "tt/keyed/.tmpA/clone/new.txt"),
        (TARGET, "../primary/.git/worktrees/w/HEAD"),
        (NPM, "../primary/.git/worktrees/w/logs/HEAD"),
    ] {
        let w = world("w");
        let file = w.root.join(file);
        let text = std::fs::read_to_string(&file).unwrap_or("x".into());
        put(&file, &text);
        assert_eq!(w.remove(kind), Err(Stays::Young), "{kind}: {}", file.display());
        assert!(w.at(kind).try_exists().unwrap());
    }
}

/// The log of checkouts can't be looked at (a file stands where its folder was, for root too): how old the worktree is, is not known. One that
/// keeps no log has only its `HEAD` (the control).
#[cfg(unix)]
#[test]
fn a_log_of_checkouts_that_cannot_be_read_keeps_the_folder() {
    let w = world("w");
    let git = w.primary.join(".git/worktrees/w");
    std::fs::rename(git.join("logs"), git.join("elsewhere")).unwrap();
    assert!(last_checkout(&w.wt()).is_ok());
    put(&git.join("logs"), "");
    let look = git.join("logs/HEAD").symlink_metadata();
    assert!(look.is_err_and(|e| e.kind() != std::io::ErrorKind::NotFound), "the look fails here");
    let got = w.remove(TARGET);
    assert!(
        matches!(&got, Err(Stays::Kept(why)) if why.contains("its age is not known")),
        "{got:?}"
    );
    assert!(w.at(TARGET).try_exists().unwrap());
    // Its git folder is gone: without its `HEAD` nothing says when it was last used.
    std::fs::write(w.wt().join(".git"), "gitdir: gone\n").unwrap();
    let why = idle_worktree(&w.wt(), &w.wt(), crate::worktree::note::now_secs()).unwrap_err();
    assert!(why.contains("HEAD cannot be read") && why.contains("its age is not known"), "{why}");
}

#[cfg(unix)]
#[test]
fn a_folder_or_lock_that_cannot_be_read_is_not_known_to_be_old_or_free() {
    if !paddock_testkit::file_rights_hold() {
        paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
    }
    // With 0o600 the names in it can be read, and nothing about them; with 0o300 the other way round.
    for (kind, shut, mode, words) in [
        (TARGET, "wt/w/web", 0o000, "its age is not known"),
        (ORPHAN, "no-record/debug/out", 0o000, "its age is not known"),
        (ORPHAN, "no-record/debug/out", 0o600, "its age is not known"),
        (TESTS, "tt/keyed/.tmpA/clone", 0o000, "its age is not known"),
        (ORPHAN, "no-record", 0o300, "what is in it is not known"),
        (TARGET, "wt/w/crates/target", 0o300, "what is in it is not known"),
    ] {
        let w = world("w");
        let closed = paddock_testkit::shut_folder(&w.root.join(shut), mode);
        let got = w.remove(kind);
        drop(closed);
        assert!(
            matches!(&got, Err(Stays::Kept(why)) if why.contains(words)),
            "{kind}, {shut} {mode:o}: {got:?}"
        );
    }
    for lock in LOCK_FILES {
        let w = world("w");
        let file = w.at(ORPHAN).join("debug").join(lock);
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o400)).unwrap();
        let got = w.remove(ORPHAN);
        assert!(
            matches!(&got, Err(Stays::Kept(why)) if why.contains("not known")),
            "{lock}: {got:?}"
        );
    }
}

#[test]
fn a_walk_that_takes_too_long_is_no_answer() {
    let w = world("w");
    let dir = w.at(ORPHAN);
    assert!(
        walk(&dir, &dir, u64::MAX, Duration::from_secs(60), 3)
            .unwrap_err()
            .contains("not known")
    );
    assert!(walk(&dir, &dir, u64::MAX, Duration::from_secs(60), 1000).unwrap().is_some());
}

#[test]
fn a_process_in_the_folder_or_its_worktree_and_an_unread_process_list_keep_it() {
    let w = world("w");
    for kind in ALL {
        let inside = [w.at(kind).join("x/y")];
        let nothing = |p: &Path| panic!("{} is moved from under it", p.display());
        let got = w.remove_with(kind, &|| Ok(inside.to_vec()), &nothing);
        assert!(matches!(&got, Err(Stays::Kept(why)) if why.contains("open")), "{kind}: {got:?}");
        let got = w.remove_with(kind, &|| Err("no lsof".into()), &|_| {});
        assert!(matches!(&got, Err(Stays::Kept(why)) if why.contains("no lsof")), "{kind}: {got:?}");
    }
    let shell = [w.wt().join("web")];
    for kind in [TARGET, NPM, RECORDED, KEYED, TESTS] {
        let got = w.remove_with(kind, &|| Ok(shell.to_vec()), &|_| {});
        assert!(
            matches!(&got, Err(Stays::Kept(why)) if why.contains("works in its worktree")),
            "{kind}: {got:?}"
        );
    }
}

fn locked(file: &Path) -> HeldLock {
    let f = std::fs::File::options().read(true).write(true).open(file).unwrap();
    HeldLock::try_lock(f, Mode::Exclusive).unwrap().expect("free")
}

#[test]
fn a_running_build_and_a_run_that_holds_the_slot_keep_their_folders() {
    let w = world("land-1");
    for kind in [TARGET, ORPHAN, RECORDED] {
        for lock in LOCK_FILES {
            let build = locked(&w.at(kind).join("debug").join(lock));
            let got = w.remove(kind);
            assert!(
                matches!(&got, Err(Stays::Kept(why)) if why.contains(lock) && why.contains("held by a build")),
                "{kind}: {got:?}"
            );
            drop(build);
        }
    }
    let lock = land_slots::land_lock_path(&Repo::discover(&w.primary).unwrap(), 1);
    put(&lock, "");
    let run = match paddock_proc::InstanceLock::claim(&lock).unwrap() {
        paddock_proc::Claim::Acquired(l) => l,
        _ => panic!("not free"),
    };
    for kind in [TARGET, NPM, RECORDED, KEYED, TESTS] {
        let got = w.remove(kind);
        assert!(
            matches!(&got, Err(Stays::Kept(why)) if why.contains("`land` run")),
            "{kind}: {got:?}"
        );
    }
    drop(run);
    assert!(w.remove(RECORDED).is_ok(), "the control: nobody holds it");
}

/// A folder in daily use is left alone before anything in it is locked, so no build ever waits for the clean there; and nothing is made in it.
#[test]
fn a_folder_in_use_is_passed_over_without_a_lock() {
    let w = world("land-1");
    for kind in [TARGET, ORPHAN, RECORDED] {
        let debug = w.at(kind).join("debug");
        let build = locked(&debug.join(LOCK_FILES[1]));
        put(&debug.join("new"), "x");
        assert_eq!(w.remove(kind), Err(Stays::Young), "{kind}");
        drop(build);
    }
}

/// The age is asked again once nobody else can build there: what was written since the first look keeps the folder.
#[test]
fn a_file_written_until_the_locks_are_held_keeps_the_folder() {
    let w = world("w");
    for kind in ALL {
        let asked = Cell::new(0);
        let got = w.remove_from_the_locks(kind, &|| Ok(Vec::new()), &|p| {
            assert_eq!(asked.replace(1), 0, "{kind}: {} goes", p.display());
            put(&w.at(kind).join("debug/new"), "x");
        });
        assert_eq!((got, asked.get()), (Err(Stays::Young), 1), "{kind}");
        w.age();
    }
}

/// Whether a landing holds a worktree that cannot be looked at is not known, so what belongs to it stays. A name with a zero byte can be
/// looked at by nobody, root included.
#[test]
fn what_belongs_to_a_slot_that_cannot_be_looked_at_stays() {
    let w = world("w");
    let link = w.root.join("a\0b/land-1");
    record(&w.at(RECORDED), Kind::Build, "implementer:t", Some(&link));
    w.age();
    let Err(Stays::Kept(why)) = w.remove(RECORDED) else {
        panic!("it went");
    };
    assert!(why.contains("whether a run holds its worktree is not known"), "{why}");
    assert!(w.at(RECORDED).join("debug/out/lib.rlib").try_exists().unwrap());
}

/// The delete takes minutes: by then a build and a landing have the folder and its worktree again.
#[test]
fn nothing_is_held_any_more_when_the_delete_begins() {
    let w = world("land-1");
    let looked = Cell::new(0);
    for kind in [TARGET, RECORDED] {
        let lock = w.at(kind).join("debug").join(LOCK_FILES[1]);
        let gone = w.remove_with(kind, &|| Ok(Vec::new()), &|p| {
            // `it` is told twice: before the last question and before its delete. By then the place of the parts is known.
            if p.ends_with("it") && looked.replace(looked.get() + 1) % 2 == 1 {
                assert!(
                    matches!(land_slots::hold(&w.wt()), Ok(land_slots::Hold::Taken(_))),
                    "{kind}: the slot"
                );
                drop(locked(&lock));
            }
            // The record goes last: what a removal that ends here leaves is known by it.
            let own = p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("removing-"));
            assert!(
                !own || (paddock_testkit::path::is_file(p.join(record::FILE)) && !p.join("it").try_exists().unwrap()),
                "{kind}"
            );
        });
        assert!(gone.is_ok(), "{kind}: {gone:?}");
    }
    assert_eq!(looked.get(), 4);
}

// The paths of the table are Unix's.
#[cfg(unix)]
#[test]
fn a_test_leftover_stays_when_a_repository_in_it_leads_outside() {
    let w = world("w");
    let repo = w.at(TESTS).join("r");
    let roots = [w.root.clone()];
    for (config, leads) in [
        ("[core]\n\tbare = false\n", false),
        ("[remote \"o\"]\n\turl = ../other\n", false),
        ("[remote \"o\"]\n\turl = file:///private/tmp/x\n", false),
        ("[remote \"o\"]\n\turl = https://h/x.git\n", true),
        ("[remote \"o\"]\n\tURL=git@h:x.git\n", true),
        ("[remote \"o\"]\n\tpushurl = ssh://h/x\n", true),
        ("[remote \"o\"]\n\turl = /srv/work\n", true),
        ("[remote \"o\"]\n\turl = ../../../../../../../../../../../../../../srv/work\n", true),
        ("[core]\n\tworktree = /srv/work\n", true),
        ("[include]\n\tpath = /srv/config\n", true),
        ("[includeIf \"gitdir:/\"]\n\tpath = x\n", true),
        ("[url \"https://h/\"]\n\tinsteadOf = h:\n", true),
        ("; url = https://h/x\n", false),
    ] {
        put(&repo.join("config"), config);
        assert_eq!(outside_of(&repo, &roots).unwrap().is_some(), leads, "{config}");
    }
    // Git's own quoting and folding: not read, so not known.
    for odd in [
        "[remote \"o\"]\n\turl = \"https://h/x\"\n",
        "[remote \"o\"]\n\turl = https:\\\n//h/x\n",
        "[remote \"o\"] url = https://h/x\n",
    ] {
        put(&repo.join("config"), odd);
        assert!(outside_of(&repo, &roots).is_err(), "{odd}");
    }
    put(&repo.join("config"), "");
    put(&repo.join("worktrees/a/gitdir"), "/srv/a/.git\n");
    assert!(outside_of(&repo, &roots).unwrap().unwrap().contains("/srv/a"));
    std::fs::remove_file(repo.join("worktrees/a/gitdir")).unwrap();
    assert!(outside_of(&repo, &roots).is_err());
    // Neither its list of worktrees nor where it leads can be looked at (a file for a folder, a zero byte in a name: for root too).
    std::fs::rename(repo.join("worktrees"), repo.join("elsewhere")).unwrap();
    assert_eq!(outside_of(&repo, &roots), Ok(None), "the control: nothing leads outside");
    put(&repo.join("worktrees"), "");
    assert!(std::fs::read_dir(repo.join("worktrees")).is_err(), "the look fails here");
    assert!(outside_of(&repo, &roots).unwrap_err().contains("cannot be listed"));
    std::fs::rename(repo.join("worktrees"), repo.join("a-file")).unwrap();
    put(&repo.join("config"), "[remote \"o\"]\n\turl = ../a\0b\n");
    assert!(outside_of(&repo, &roots).unwrap_err().contains("is not known"));
    let linked = repo.join("linked/.git");
    put(&linked, "gitdir: /srv/work/.git/worktrees/a\n");
    assert!(outside_of(&linked, &roots).unwrap().unwrap().contains("/srv/work"));
    put(&linked, "junk");
    assert!(outside_of(&linked, &roots).is_err());
}

/// The process may end before any step. What is left is known to a later clean, which finishes it. All kinds have their turn in one world:
/// each has a folder of its own there, and making a world is most of the work.
#[test]
fn a_removal_that_stops_after_any_step_is_finished_by_a_later_one() {
    // Before each part, before the last question and before the two deletes in `tt`. A build folder here has three parts, the others go whole.
    let steps = |kind: &str| if [NPM, TESTS].contains(&kind) { 4 } else { 6 };
    for stop in 0..=6 {
        let w = world("w");
        for kind in ALL.into_iter().filter(|k| stop <= steps(k)) {
            let step = Cell::new(0);
            let ended = catch_unwind(AssertUnwindSafe(|| {
                w.remove_with(kind, &|| Ok(Vec::new()), &|_| {
                    assert!(step.replace(step.get() + 1) != stop, "the process ends here");
                })
            }));
            if let Ok(done) = ended {
                assert!(done.is_ok() && stop == steps(kind), "{kind}, {stop} stops: {done:?}");
                assert!(w.went(kind), "{kind}");
                continue;
            }
            assert!(stop < steps(kind) && step.get() == stop + 1, "{kind}: {} steps", step.get());
            // Only what the removal wrote in is new.
            for p in w.moved().into_iter().chain([w.at(kind)]) {
                if p.try_exists().unwrap() {
                    age(&p, 8);
                }
            }
            if w.at(kind).try_exists().unwrap() {
                let got = w.remove(kind);
                assert!(matches!(got, Ok(_) | Err(Stays::Empty)), "{kind}, stopped at {stop}: {got:?}");
            }
            w.clear_moved();
            assert!(w.went(kind), "{kind}, stopped at {stop}");
        }
    }
}

/// The delete would empty it, so it is asked for before anything is moved. In a worktree's outputs too.
#[test]
fn another_volume_mounted_in_a_folder_keeps_it() {
    let w = world("w");
    for kind in ALL {
        let theirs = w.at(kind).join("debug/out").join(MOUNTED).join("f");
        put(&theirs, "theirs");
        w.age();
        let before = w.content(kind);
        let got = w.remove_with(kind, &|| Ok(Vec::new()), &|p| assert_eq!(p, w.at(kind), "{kind}: it is moved"));
        assert!(
            matches!(&got, Err(Stays::Kept(why)) if why.contains("another volume is mounted at") && why.contains("unmount it")),
            "{kind}: {got:?}"
        );
        assert_eq!(w.content(kind), before, "{kind}");
        let mounted = theirs.parent().unwrap();
        std::fs::rename(mounted, mounted.with_file_name("plain")).unwrap();
        w.age();
        assert!(
            w.remove(kind).is_ok(),
            "{kind}: the control: the same folder on the same volume goes"
        );
    }
}

/// What a test forgot to unlock keeps only itself. The message names it, a later clean meets the same, and the printed command deletes it.
#[cfg(unix)]
#[test]
fn an_entry_that_cannot_be_deleted_keeps_only_itself_and_the_printed_command_deletes_it() {
    if !paddock_testkit::file_rights_hold() {
        paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
    }
    let run = |program: &str, args: &[&str]| {
        let out = paddock_proc::command(program).args(args).output().unwrap();
        assert!(out.status.success(), "{program} {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    let w = world("w");
    let _unlock = super::super::rest::Unlock(w.root.clone());
    let t = w.at(TESTS).join(".tmpX");
    for f in ["big/20/ro/in", "free/a", "flag/g", "both/in"] {
        put(&t.join(f), "x");
    }
    // A file outside that shares its content and its rights with one that stays.
    let outside = w.root.join("outside");
    put(&outside, "x");
    std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o444)).unwrap();
    // conformance: not-a-program — a data file the test links to see whose rights the command changes, never run
    std::fs::hard_link(&outside, t.join("big/20/ro/shared")).unwrap();
    // A big leftover, with what cannot be deleted in its middle.
    for i in 0..2000 {
        put(&t.join(format!("big/{}/{}", i / 50, i % 50)), "x");
    }
    w.age();
    let mut stay = vec![".tmpX/big/20/ro/in", ".tmpX/big/20/ro/shared", ".tmpX/both/in"];
    if cfg!(target_os = "macos") {
        run("/bin/chmod", &["+a", "everyone deny delete", t.join("big/20/25").to_str().unwrap()]);
        run("/usr/bin/chflags", &["uchg", t.join("flag/g").to_str().unwrap()]);
        stay.extend([".tmpX/big/20/25", ".tmpX/flag/g"]);
    }
    for f in ["big/20/ro", "both"] {
        std::fs::set_permissions(t.join(f), std::fs::Permissions::from_mode(0o555)).unwrap();
    }
    if cfg!(target_os = "macos") {
        // Read-only and flagged: its rights cannot be changed before the flag is off.
        run("/usr/bin/chflags", &["uchg", t.join("both").to_str().unwrap()]);
    }

    let look = Look {
        now: crate::worktree::note::now_secs() + 8 * 86_400,
        open: &|| Ok(Vec::new()),
        step: &|_| {},
    };
    let mut got = w.remove(TESTS);
    for round in ["now", "a week later"] {
        let Err(Stays::Partly { why, .. }) = &got else {
            panic!("{round}: {got:?}");
        };
        for f in &stay {
            assert!(why.contains(&format!("{f} (")), "{round}: {f}: {why}");
        }
        assert_eq!(why.matches("(os error").count(), stay.len(), "{round}: only these: {why}");
        assert!(why.contains("a later clean cannot delete them either"), "{round}: {why}");
        let mut big = 0;
        let mut look_in: Vec<_> = w.moved().iter().map(|m| m.join("it")).collect();
        while let Some(d) = look_in.pop() {
            for e in std::fs::read_dir(&d).unwrap().map(|e| e.unwrap()) {
                let p = e.path();
                if e.file_type().unwrap().is_dir() {
                    look_in.push(p);
                } else {
                    big += usize::from(p.to_string_lossy().contains("/big/"));
                }
            }
        }
        let refused = stay.iter().filter(|f| f.contains("/big/")).count();
        assert_eq!(big, refused, "{round}: the other files of the big folder went");
        if round == "now" {
            let [at] = &w.moved()[..] else { panic!("{:?}", w.moved()) };
            got = remove(What::TestTmp, at, std::slice::from_ref(&w.root), &look);
        }
    }
    let Err(Stays::Partly { why, .. }) = got else { unreachable!() };
    let [at] = &w.moved()[..] else { panic!("{:?}", w.moved()) };
    let command = why.split('`').nth(1).unwrap();
    assert!(
        command.ends_with(&format!("rm -rf {}", crate::ci_tool::quote(at.to_str().unwrap()))),
        "{command}"
    );
    // It deletes, so it runs only where the folder is this test's own.
    assert!(at.starts_with(&w.root), "{}", at.display());
    let said = paddock_proc::command("/bin/sh").args(["-c", command]).output().unwrap();
    assert!(w.moved().is_empty(), "{command}: {}", String::from_utf8_lossy(&said.stderr));
    assert!(w.root.join("tt").try_exists().unwrap());
    assert_eq!(outside.metadata().unwrap().permissions().mode() & 0o777, 0o444, "{command}");
}

/// While the parts are moved all of cargo's locks are held, in every profile folder: also the ones that were missing, in a folder below
/// another system's name too. They stay, with the time the folder had.
#[test]
fn every_profile_folder_has_its_locks_held_while_the_parts_move() {
    for missing in [
        &LOCK_FILES[..0],
        &LOCK_FILES[..1],
        &LOCK_FILES[1..2],
        &LOCK_FILES[2..],
        &LOCK_FILES[..],
    ] {
        let w = world("w");
        let folder = w.at(ORPHAN);
        put(&folder.join("x86_64-pc-windows-msvc/release/.fingerprint/a/x"), "x");
        for lock in missing {
            std::fs::remove_file(folder.join("debug").join(lock)).unwrap();
        }
        w.age();
        let before = folder.join("debug").symlink_metadata().unwrap().modified().unwrap();
        let (steps, real) = (Cell::new(0), winpath::real_verbatim(&folder).unwrap());
        w.remove_with(ORPHAN, &|| Ok(Vec::new()), &|p| {
            if p.starts_with(&real) {
                steps.set(steps.get() + 1);
                for (profile, lock) in ["debug", "x86_64-pc-windows-msvc/release"]
                    .iter()
                    .flat_map(|p| LOCK_FILES.map(|l| (p, l)))
                {
                    let f = std::fs::File::options()
                        .read(true)
                        .write(true)
                        .open(folder.join(profile).join(lock));
                    let free = HeldLock::try_lock(f.unwrap(), Mode::Shared).unwrap();
                    assert!(free.is_none(), "{profile}/{lock} is free before {}", p.display());
                }
            }
        })
        .unwrap();
        assert!(steps.get() > 3 && w.went(ORPHAN), "{missing:?}");
        assert_eq!(folder.join("debug").symlink_metadata().unwrap().modified().unwrap(), before);
    }
}

/// A build in a new profile, a process that is seen by the last question only, a last question without an answer, and a part that cannot
/// be moved: everything is back as it was.
#[test]
fn what_turns_out_to_be_used_after_the_move_is_put_back() {
    for kind in ALL {
        let w = world("w");
        let before = w.content(kind);
        for late in [Ok(vec![w.at(kind).join("x")]), Err("no lsof".to_string())] {
            let looks = Cell::new(0);
            let open = || {
                if looks.replace(looks.get() + 1) == 0 {
                    Ok(Vec::new())
                } else {
                    late.clone()
                }
            };
            let got = w.remove_with(kind, &open, &|_| {});
            assert!(matches!(&got, Err(Stays::Kept(_))), "{kind}: {got:?}");
            assert!(looks.get() == 2 && w.moved().is_empty(), "{kind}");
            assert_eq!(w.content(kind), before, "{kind}");
        }
    }
    let w = world("w");
    let mut before = w.content(TARGET);
    let new = w.at(TARGET).join("release/.cargo-lock");
    let got = w.remove_with(TARGET, &|| Ok(Vec::new()), &|_| put(&new, ""));
    assert!(
        matches!(&got, Err(Stays::Kept(why)) if why.contains("a build has started")),
        "{got:?}"
    );
    before.insert(new, String::new());
    assert_eq!(w.content(TARGET), before);

    let w = world("w");
    let mut before = w.content(TARGET);
    let last = w.at(TARGET).join("debug/out");
    let real = winpath::real_verbatim(&last).unwrap();
    let got = w.remove_with(TARGET, &|| Ok(Vec::new()), &|p| {
        if p == real {
            std::fs::rename(p, w.root.join("elsewhere")).unwrap();
        }
    });
    assert!(matches!(&got, Err(Stays::Kept(why)) if why.contains("cannot be moved")), "{got:?}");
    before.remove(&last.join("lib.rlib")).unwrap();
    assert_eq!(w.content(TARGET), before);
}

/// Whether a build has started since can't be told: a new profile is there that nobody can look into. Everything is put back.
#[cfg(unix)]
#[test]
fn a_new_profile_that_cannot_be_read_puts_everything_back() {
    if !paddock_testkit::file_rights_hold() {
        paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
    }
    let w = world("w");
    let before = w.content(TARGET);
    let new = w.at(TARGET).join("release");
    let shut = std::cell::RefCell::new(None);
    let got = w.remove_with(TARGET, &|| Ok(Vec::new()), &|p| {
        if p.ends_with("it") && shut.borrow().is_none() {
            std::fs::create_dir(&new).unwrap();
            *shut.borrow_mut() = Some(paddock_testkit::shut_folder(&new, 0o000));
        }
    });
    drop(shut);
    assert!(
        matches!(&got, Err(Stays::Kept(why)) if why.contains("whether a build has started is not known")),
        "{got:?}"
    );
    assert_eq!(w.content(TARGET), before);
}

/// A file that somebody made again while the old one was away is newer: it stays, and the report says where the old one is.
#[test]
fn a_new_file_is_not_written_over_when_the_old_one_is_put_back() {
    let w = world("w");
    let file = w.at(ORPHAN).join("debug/a.d");
    put(&file, "old");
    w.age();
    let looks = Cell::new(0);
    let late = || {
        let first = looks.replace(looks.get() + 1) == 0;
        Ok(if first { Vec::new() } else { vec![w.at(ORPHAN).join("x")] })
    };
    let got = w.remove_with(ORPHAN, &late, &|p| {
        if p.ends_with("it") {
            put(&file, "new");
        }
    });
    let Err(Stays::Partly { freed, left, why }) = got else {
        panic!("{got:?}")
    };
    let moved = w.moved();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "new");
    assert_eq!(std::fs::read_to_string(moved[0].join("it/debug/a.d")).unwrap(), "old");
    assert!(
        why.contains("a.d (there is a new one)") && why.contains(&moved[0].display().to_string()),
        "{why}"
    );
    assert!(freed == Some(0) && left > Some(0));
    assert!(w.at(ORPHAN).join("debug/out/lib.rlib").try_exists().unwrap(), "the others are back");
}

/// Something without a lock writes into the folder while it goes: what is new stays.
#[test]
fn what_is_written_while_the_folder_goes_stays() {
    for kind in [TARGET, ORPHAN, RECORDED, KEYED] {
        let w = world("w");
        let new = w.at(kind).join("notes/new");
        let gone = w.remove_with(kind, &|| Ok(Vec::new()), &|_| put(&new, "x")).unwrap();
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "x", "{kind}");
        assert_eq!(gone.left, bytes_in(&w.at(kind)), "{kind}");
    }
}

/// npm and test runs have no lock. One that starts before the move is seen after it and gets its folder back; one that has made a new
/// folder by then keeps that one, and the old one is named and goes with a later clean.
#[test]
fn an_npm_or_test_run_that_has_a_new_folder_keeps_it() {
    for (kind, file) in [(NPM, "pkg/index.js"), (TESTS, ".tmpA/notes")] {
        let w = world("w");
        let (new, looks) = (w.at(kind).join("new/file"), Cell::new(0));
        let shell = w.wt().join("web");
        let starts_late = || {
            Ok(if looks.replace(looks.get() + 1) == 0 {
                Vec::new()
            } else {
                vec![shell.clone()]
            })
        };
        let got = w.remove_with(kind, &starts_late, &|p| {
            if p.ends_with("it") {
                put(&new, "x");
            }
        });
        let Err(Stays::Partly { freed, left, why }) = got else {
            panic!("{kind}: {got:?}")
        };
        let moved = w.moved();
        assert!(why.contains(&moved[0].display().to_string()), "{kind}: {why}");
        assert_eq!((freed, left), (Some(0), bytes_in(&moved[0])), "{kind}");
        assert!(new.try_exists().unwrap() && !w.at(kind).join(file).try_exists().unwrap(), "{kind}");
        w.age();
        w.clear_moved();
        assert!(w.moved().is_empty() && new.try_exists().unwrap(), "{kind}");
    }
}

/// A package whose build script writes `start`, waits for the file `go` and writes `end`, so a test holds its build open.
struct Package(PathBuf, Option<String>);

thread_local!(static STARTS: Cell<u32> = const { Cell::new(0) });

/// What cargo says when it waits for another build in the folder.
const WAITS: [&str; 2] = ["lock on build directory", "lock on artifact directory"];

/// A running `cargo build` and what it says.
struct Build(
    paddock_testkit::process::TestChild,
    std::io::BufReader<std::process::ChildStderr>,
    String,
);

impl Package {
    fn new(dir: PathBuf) -> Package {
        put(
            &dir.join("Cargo.toml"),
            "[package]\nname = \"a\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[workspace]\n",
        );
        put(&dir.join("src/main.rs"), "fn main() {}\n");
        put(&dir.join("log"), "");
        put(
            &dir.join("build.rs"),
            r#"use std::{io::Write, path::Path, thread::sleep, time::Duration};
fn say(what: &str) {
    std::fs::File::options().append(true).open("log").unwrap().write_all(what.as_bytes()).unwrap();
}
fn main() {
    println!("cargo::rerun-if-env-changed=AGAIN");
    say("start ");
    for _ in 0..6000 {
        if Path::new("go").exists() { break; }
        sleep(Duration::from_millis(10));
    }
    say("end ");
}
"#,
        );
        Package(dir, None)
    }

    fn start(&self, command: &str, folder: &Path) -> Build {
        paddock_testkit::build_cost::charge("cargo build");
        let mut cmd = paddock_testkit::process::TestCommand::new("cargo");
        cmd.args([command, "--offline", "--color", "never", "--target-dir"]).arg(folder);
        if let Some(target) = &self.1 {
            cmd.args(["--target", target]);
        }
        // A cargo home of its own: the lock of the shared one is held by other tests' builds.
        cmd.env("CARGO_HOME", self.0.join("cargo-home"));
        // Every start makes the build script run again. By a file's time cargo would miss one that is as new as its own note.
        STARTS.set(STARTS.get() + 1);
        cmd.env("AGAIN", STARTS.get().to_string());
        cmd.current_dir(&self.0).stderr(std::process::Stdio::piped());
        let mut child = cmd.spawn().unwrap();
        let err = std::io::BufReader::new(child.stderr.take().unwrap());
        Build(child, err, String::new())
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.0.join("log")).unwrap()
    }
}

impl Build {
    /// Reads what cargo says up to a line with one of `words`: that line.
    fn until(&mut self, words: &[&str]) -> String {
        use std::io::BufRead;
        loop {
            let mut line = String::new();
            assert!(self.1.read_line(&mut line).unwrap() > 0, "cargo ended before {words:?}: {}", self.2);
            self.2.push_str(&line);
            if words.iter().any(|w| line.contains(w)) {
                return line;
            }
        }
    }

    /// Whether it went well, and what cargo said.
    fn ends(mut self) -> (bool, String) {
        use std::io::Read;
        self.1.read_to_string(&mut self.2).unwrap();
        (self.0.wait().unwrap().success(), self.2)
    }

    /// What cargo said.
    fn ends_well(self) -> String {
        let (well, said) = self.ends();
        assert!(well, "{said}");
        said
    }
}

/// Real cargo, twice. One run starts right before the first move: it waits for the locks that the removal holds. The other starts when the
/// first one builds: it waits for that one, so the two never write into the folder at the same time. Then both are whole. Each with the
/// lock files there and missing, and for a system named with `--target`. What they leave goes with a clean a week later.
#[test]
fn build_that_starts_while_its_folder_goes_waits_and_so_does_the_next_one() {
    let host = host();
    for (missing, target) in [(0..0, None), (0..1, None), (0..3, None), (0..0, Some(&host))] {
        for command in ["check", "build"] {
            let w = world("w");
            let folder = w.at(ORPHAN);
            let profile = target.map_or(folder.join("debug"), |t| folder.join(t).join("debug"));
            if target.is_some() {
                put(&profile.join(".fingerprint/a/x"), "x");
            }
            for lock in &LOCK_FILES[missing.clone()] {
                std::fs::remove_file(profile.join(lock)).unwrap();
            }
            w.age();
            let mut package = Package::new(w.root.join("package"));
            package.1 = target.cloned();
            let case = format!("{command}, without {:?}, for {target:?}", &LOCK_FILES[missing.clone()]);
            let waiting = Cell::new(None);
            let done = w.remove_with(ORPHAN, &|| Ok(Vec::new()), &|_| {
                let first = waiting.take().unwrap_or_else(|| {
                    let mut b = package.start(command, &folder);
                    b.until(&WAITS);
                    b
                });
                waiting.set(Some(first));
            });
            let mut first = waiting.take().unwrap_or_else(|| panic!("{case}: {done:?}"));
            first.until(&["Compiling"]);
            while package.log().is_empty() {
                std::thread::yield_now();
            }
            let mut second = package.start(command, &folder);
            let said = second.until(&[WAITS[0], WAITS[1], "Compiling"]);
            put(&package.0.join("go"), "");
            first.ends_well();
            second.ends_well();
            assert!(!said.contains("Compiling"), "{case}, two at once: {}", package.log());
            assert_eq!(package.log(), "start end start end ", "{case}");
            assert!(done.is_ok(), "{case}: {done:?}");
            assert_eq!(paddock_testkit::path::is_file(profile.join(PROGRAM)), command == "build", "{case}");
            w.age();
            assert!(w.remove(ORPHAN).is_ok_and(|g| g.freed > Some(0)) && w.went(ORPHAN), "{case}");
        }
    }
}

const PROGRAM: &str = if cfg!(windows) { "a.exe" } else { "a" };

fn host() -> String {
    let out = paddock_testkit::process::TestCommand::new("cargo").arg("-vV").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    text.lines().find_map(|l| l.strip_prefix("host: ")).unwrap().to_string()
}

/// A folder that real cargo has built in, as old as a clean wants it. The program holds a text of its build script, which cargo does not run
/// again when it takes it for finished, and a text of its source.
struct Built {
    dir: tempfile::TempDir,
    root: PathBuf,
    folder: PathBuf,
    package: Package,
}

impl Built {
    fn new() -> Built {
        let dir = tempfile::tempdir().unwrap();
        let root = winpath::real(dir.path()).unwrap().join("dev-targets");
        let b = Built {
            folder: root.join("real"),
            package: Package::new(root.join("package")),
            root,
            dir,
        };
        put(
            &b.package.0.join("build.rs"),
            "fn main() {\n    println!(\"cargo::rerun-if-changed=build.rs\");\n    let out = std::env::var(\"OUT_DIR\").unwrap();\n    std::fs::write(out + \"/made\", \"made\").unwrap();\n}\n",
        );
        b.source("old");
        b.build();
        assert_eq!(b.says(), "old made");
        copy_tree(&b.folder, &b.dir.path().join("kept"));
        b.make_old();
        b
    }

    /// Folder and source are again as the first build left them, without a build. The path stays the same, because cargo knows it. The old
    /// folder is put aside as `round`.
    fn again(&self, round: &str) {
        std::fs::rename(&self.folder, self.dir.path().join(round)).unwrap();
        copy_tree(&self.dir.path().join("kept"), &self.folder);
        self.source("old");
        self.make_old();
    }

    fn source(&self, text: &str) {
        let made = "include_str!(concat!(env!(\"OUT_DIR\"), \"/made\"))";
        put(
            &self.package.0.join("src/main.rs"),
            &format!("fn main() {{\n    print!(\"{text} {{}}\", {made});\n}}\n"),
        );
    }

    /// The sources are older than the folder, and all in the folder has one time. Cargo builds again what is older than its source or than
    /// what it is made from; then it would never take anything here for finished, and no test would see a wrong "finished".
    fn make_old(&self) {
        age(&self.package.0, 9);
        age(&self.folder, 8);
    }

    /// What cargo said.
    fn build(&self) -> String {
        self.package.start("build", &self.folder).ends_well()
    }

    /// What the program says.
    fn says(&self) -> String {
        let out = paddock_testkit::process::TestCommand::new(self.folder.join("debug").join(PROGRAM))
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    }
}

/// Every file below `dir` with its size, and every folder.
fn files(dir: &Path) -> BTreeMap<PathBuf, u64> {
    let mut out = BTreeMap::new();
    for e in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap()) {
        if e.file_type().unwrap().is_dir() {
            out.insert(e.path(), 0);
            out.extend(files(&e.path()));
        } else {
            out.insert(e.path(), e.metadata().unwrap().len());
        }
    }
    out
}

/// The control of the next test: cargo takes this folder for finished when nothing is missing in it, and the build script also when its
/// result is gone and cargo's notes of it are not. So the next test sees a removal that leaves such a folder.
#[test]
fn build_in_an_untouched_folder_starts_nothing() {
    let b = Built::new();
    let said = b.build();
    assert!(!said.contains("Compiling"), "{said}");
    assert_eq!(b.says(), "old made");

    let all = files(&b.folder);
    let made: Vec<_> = all.keys().filter(|p| p.ends_with("made")).collect();
    assert_eq!(made.len(), 1, "{all:?}");
    std::fs::remove_file(made[0]).unwrap();
    let (well, said) = b.package.start("build", &b.folder).ends();
    assert!(!well && said.contains("couldn't read") && said.contains("made"), "{said}");
}

/// Real cargo after a removal that stopped at any step: what is left never passes for finished. Every stop is tried. Cargo builds again
/// only when the folder is another one than at the stop before: the first two stops leave it alike, and so do the last three.
#[test]
fn build_after_a_removal_that_stopped_makes_the_right_program() {
    let b = Built::new();
    for change in [false, true] {
        let mut built: Vec<BTreeMap<PathBuf, u64>> = Vec::new();
        for stop in 0.. {
            b.again(&format!("{change}-{stop}"));
            // How many there are depends on the system and on cargo.
            let parts = beside_locks(&b.folder).unwrap().len();
            let steps = Cell::new(0);
            let ended = catch_unwind(AssertUnwindSafe(|| {
                let look = Look {
                    now: crate::worktree::note::now_secs(),
                    open: &|| Ok(Vec::new()),
                    step: &|_| assert!(steps.replace(steps.get() + 1) != stop, "the process ends here"),
                };
                remove(What::Build, &b.folder, std::slice::from_ref(&b.root), &look).unwrap()
            }));
            // A removal that refuses is no stop.
            assert!(ended.is_ok() || steps.get() == stop + 1, "refused after {} steps", steps.get());
            let left = files(&b.folder);
            if built.last() != Some(&left) {
                if change {
                    b.source("new");
                }
                let said = b.build();
                assert_eq!(b.says(), if change { "new made" } else { "old made" }, "stopped at {stop}");
                // Nothing has been moved yet.
                if stop == 0 {
                    assert_eq!(said.contains("Compiling"), change, "{said}");
                }
                built.push(left);
            }
            if ended.is_ok() {
                // Before the second look, before each part, before the last question and before the two deletes in `tt`.
                assert!(parts > 3 && stop == parts + 4, "{parts} parts, {stop} stops");
                assert_eq!(built.len(), parts + 1, "one folder more with each part that is moved");
                break;
            }
        }
    }
}
