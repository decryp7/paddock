//! Every question, at the real removal, with the thing there and with an answer that cannot be had; a stop after every step; and what
//! happens to something that starts meanwhile. Everything is made below a temp folder of the test. Unix only: a real clean is refused on
//! Windows, where the open files of other processes cannot be read (`disk::clean`'s own test).
#![cfg(unix)]

use super::*;
use crate::disk::record::Record;
use crate::worktree::git::Repo;
use paddock_env::held_lock::{HeldLock, Mode};
use paddock_testkit::git_fixture::{LF_CONFIG, copy_tree, template};
use std::cell::Cell;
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
            config + LF_CONFIG + "[user]\n\tname = t\n\temail = t@example.invalid\n",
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
    put(&at.join("debug/.cargo-lock"), "");
    put(&at.join("debug/.fingerprint/a/x"), "x");
    put(&at.join("debug/deps/lib.rlib"), &"x".repeat(9000));
}

fn record(dir: &Path, kind: Kind, owner: &str, link: Option<&Path>) {
    let mut r = Record::new(kind, owner);
    r.link = link.map_or(String::new(), |l| l.display().to_string());
    record::write(dir, &r).unwrap();
}

/// Gives everything at and below `path` the time `days` ago; a link keeps its own.
fn age(path: &Path, days: u64) {
    let m = path.symlink_metadata().unwrap();
    if m.is_symlink() {
        return;
    }
    if m.is_dir() {
        for e in std::fs::read_dir(path).unwrap() {
            age(&e.unwrap().path(), days);
        }
    }
    let at = std::time::SystemTime::now() - Duration::from_secs(days * 86_400 + 3_600);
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

    fn remove_with(&self, kind: &str, open: &dyn Fn() -> ProcessFolders, step: &dyn Fn(&Path)) -> Result<u64, Stays> {
        let wt = self.wt();
        let what = match kind {
            TARGET | NPM => What::InWorktree(&wt),
            TESTS => What::TestTmp,
            _ => What::Build,
        };
        let now = crate::worktree::note::now_secs();
        remove(what, &self.at(kind), std::slice::from_ref(&self.root), &Look { now, open, step })
    }

    fn remove(&self, kind: &str) -> Result<u64, Stays> {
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
        assert!(w.at(kind).exists(), "{kind}: a check deletes nothing");
        assert_eq!(w.remove(kind), Ok(would), "{kind}");
        assert!(would > 0 && !w.at(kind).exists(), "{kind}");
        for other in ALL.iter().filter(|o| **o != kind) {
            assert!(w.at(other).exists(), "{kind} took {other}");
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
            |w| git(&w.wt(), &["add", "-f", "crates/target/debug/deps/lib.rlib"]),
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
            "cargo's lock can't be opened",
            |w| {
                for k in [TARGET, ORPHAN, RECORDED] {
                    std::fs::set_permissions(w.at(k).join("debug/.cargo-lock"), std::fs::Permissions::from_mode(0o000)).unwrap();
                }
            },
            &[TARGET, ORPHAN, RECORDED],
            "it cannot be read",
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
            |w| git(&w.at(ORPHAN).join("debug/deps"), &["init", "-q"]),
            &[ORPHAN],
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
        // The change writes: the age is set again, so that no row is kept as "young". Root opens every file.
        if words.contains("it cannot be read") && paddock_proc::effective_uid() == 0 {
            continue;
        }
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
            assert!(w.at(kind).exists(), "{name}, {kind}");
        }
    }
}

/// A worktree that is gone holds nothing: what was made for it goes.
#[test]
fn what_belongs_to_a_worktree_that_is_gone_goes() {
    let w = world("w");
    git(&w.primary, &["worktree", "remove", "--force", w.wt().to_str().unwrap()]);
    for kind in [RECORDED, KEYED, TESTS] {
        let look = Look {
            now: crate::worktree::note::now_secs(),
            open: &|| Ok(Vec::new()),
            step: &|_| {},
        };
        let what = if kind == TESTS { What::TestTmp } else { What::Build };
        assert!(remove(what, &w.at(kind), std::slice::from_ref(&w.root), &look).is_ok(), "{kind}");
    }
}

/// Somebody wrote one file: for an output in a worktree anywhere in it, for the others in the folder.
#[test]
fn one_new_file_at_any_depth_or_a_checkout_keeps_the_folder() {
    for (kind, file) in [
        (TARGET, "wt/w/src/deep/new.rs"),
        (NPM, "wt/w/crates/target/debug/deps/new.rlib"),
        (ORPHAN, "no-record/debug/deps/new.rlib"),
        (RECORDED, "recorded/debug/deps/new.rlib"),
        (KEYED, "gen-check/keyed/crates/debug/deps/new.rlib"),
        (TESTS, "tt/keyed/.tmpA/clone/new.txt"),
        (TARGET, "../primary/.git/worktrees/w/HEAD"),
        (NPM, "../primary/.git/worktrees/w/logs/HEAD"),
    ] {
        let w = world("w");
        let file = w.root.join(file);
        let text = std::fs::read_to_string(&file).unwrap_or("x".into());
        put(&file, &text);
        assert_eq!(w.remove(kind), Err(Stays::Young), "{kind}: {}", file.display());
        assert!(w.at(kind).exists());
    }
}

#[test]
fn a_folder_that_cannot_be_read_is_not_known_to_be_old() {
    if paddock_proc::effective_uid() == 0 {
        paddock_testkit::not_measured!("root may read every folder");
    }
    for (kind, shut) in [
        (TARGET, "wt/w/web"),
        (ORPHAN, "no-record/debug/deps"),
        (TESTS, "tt/keyed/.tmpA/clone"),
    ] {
        let w = world("w");
        let mode = |m| std::fs::set_permissions(w.root.join(shut), std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o000);
        let got = w.remove(kind);
        mode(0o755);
        assert!(
            matches!(&got, Err(Stays::Kept(why)) if why.contains("not known")),
            "{kind}: {got:?}"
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
        let got = w.remove_with(kind, &|| Ok(inside.to_vec()), &|_| {});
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
fn a_running_build_and_a_run_that_holds_the_lane_keep_their_folders() {
    let w = world("land-1");
    for kind in [TARGET, ORPHAN, RECORDED] {
        let build = locked(&w.at(kind).join("debug/.cargo-lock"));
        let got = w.remove(kind);
        assert!(
            matches!(&got, Err(Stays::Kept(why)) if why.contains("a build holds")),
            "{kind}: {got:?}"
        );
        drop(build);
    }
    let lock = lanes::land_lock_path(&Repo::discover(&w.primary).unwrap(), 1);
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
    let linked = repo.join("linked/.git");
    put(&linked, "gitdir: /srv/work/.git/worktrees/a\n");
    assert!(outside_of(&linked, &roots).unwrap().unwrap().contains("/srv/work"));
    put(&linked, "junk");
    assert!(outside_of(&linked, &roots).is_err());
}

/// The process may end before any delete. What is left is known to the next clean, which finishes it seven days later.
#[test]
fn a_removal_that_stops_after_any_step_is_finished_by_a_later_one() {
    for kind in ALL {
        for stop in 0.. {
            let w = world("w");
            let step = Cell::new(0);
            let ended = catch_unwind(AssertUnwindSafe(|| {
                w.remove_with(kind, &|| Ok(Vec::new()), &|_| {
                    assert!(step.replace(step.get() + 1) != stop, "the process ends here");
                })
            }));
            if ended.is_ok() {
                assert!(stop > 2, "{kind}: {stop} steps");
                break;
            }
            if kind == NPM && stop > 0 {
                assert!(!w.at(NPM).join(".package-lock.json").exists(), "half of it passes for a whole one");
            }
            w.age();
            let again = w.remove(kind);
            // An empty folder without a record is nobody's any more.
            let empty = || std::fs::read_dir(w.at(kind)).unwrap().next().is_none();
            assert!(again.is_ok() || (kind == ORPHAN && empty()), "{kind}, stopped at {stop}: {again:?}");
        }
    }
}

/// A build or test that starts while the folder goes: what it writes is not deleted, and the removal says that it did not finish.
#[test]
fn what_is_written_while_the_folder_goes_stays() {
    for (kind, new) in [
        (TARGET, "release/deps/new.rlib"),
        (NPM, "new-package/index.js"),
        (ORPHAN, "release/deps/new.rlib"),
        (RECORDED, "release/deps/new.rlib"),
        (KEYED, "tools/debug/new.rlib"),
        (TESTS, ".tmpB/notes"),
    ] {
        let w = world("w");
        let new = w.at(kind).join(new);
        let got = w.remove_with(kind, &|| Ok(Vec::new()), &|_| put(&new, "x"));
        assert!(matches!(&got, Err(Stays::Partly(_))), "{kind}: {got:?}");
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "x", "{kind}");
    }
}

/// Real cargo, started right before the first delete: it waits for the lock the removal holds, and then its build is whole.
#[test]
fn build_that_starts_while_its_folder_goes_waits_and_succeeds() {
    use std::io::{BufRead, BufReader, Read};
    paddock_testkit::build_cost::charge("cargo build");
    let w = world("w");
    put(
        &w.root.join("src/Cargo.toml"),
        "[package]\nname = \"a\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[workspace]\n",
    );
    put(&w.root.join("src/src/main.rs"), "fn main() {}\n");
    let folder = w.at(ORPHAN);
    let build = Cell::new(None);
    let said = Cell::new(String::new());
    let done = w.remove_with(ORPHAN, &|| Ok(Vec::new()), &|_| {
        if let Some(running) = build.take() {
            return build.set(Some(running));
        }
        let mut cmd = paddock_testkit::process::TestCommand::new("cargo");
        cmd.args(["build", "--offline", "--color", "never", "--target-dir"]).arg(&folder);
        cmd.current_dir(w.root.join("src")).stderr(std::process::Stdio::piped());
        let mut child = cmd.spawn().unwrap();
        let mut err = BufReader::new(child.stderr.take().unwrap());
        let mut line = String::new();
        while !line.contains("Blocking") {
            assert!(err.read_line(&mut line).unwrap() > 0, "cargo ended without waiting: {line}");
        }
        said.set(line);
        build.set(Some((child, err)));
    });
    let (mut child, mut err) = build.take().unwrap();
    let mut rest = said.take();
    err.read_to_string(&mut rest).unwrap();
    assert!(child.wait().unwrap().success(), "{rest}");
    assert!(done.is_ok(), "{done:?}");
    assert!(folder.join("debug/a").is_file(), "{rest}");
}
