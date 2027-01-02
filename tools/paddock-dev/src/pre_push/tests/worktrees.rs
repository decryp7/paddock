use super::super::{BUILDS, Builds, Detached, remove_tree, sweep_stale};
use super::*;
use std::path::{Path, PathBuf};

#[test]
fn a_shell_word_is_quoted_so_the_printed_rerun_can_be_pasted() {
    assert_eq!(super::super::gates::shell_quote("a b"), "'a b'");
    assert_eq!(super::super::gates::shell_quote("it's"), "'it'\\''s'");
    assert_eq!(super::super::gates::shell_quote("plain-1.2/x"), "plain-1.2/x");
}

#[test]
fn the_override_names_full_row_ids_and_is_announced() {
    let state = tempfile::tempdir().unwrap();
    let mut rows = run_all(
        &crates_gates(),
        &Fake {
            no_tools: vec!["cargo-xwin".into()],
            ..Fake::default()
        },
    );
    // A first word (`clippy-windows`) or another row's id accepts nothing: only the exact row.
    accept_not_measured(
        &mut rows,
        &["clippy-windows".into(), "clippy-windows apps/dyno".into()],
        state.path(),
    );
    assert_eq!(render("h", &rows).exit, Exit::NotMeasured);
    let ids = super::super::accepted_ids(
        &["a b".into()],
        &std::collections::HashMap::from([("PADDOCK_ACCEPT_NOT_MEASURED".to_string(), " x , y,,".to_string())]),
    );
    assert_eq!(ids, ["a b", "x", "y"]);
}

/// A pushed commit is checked out on its own and removed after: a dirty main tree cannot change what is checked.
#[test]
fn a_pushed_commit_is_checked_out_in_a_throw_away_worktree_that_is_removed() {
    use crate::git::git_text;
    let d = tempfile::tempdir().unwrap();
    let main = d.path().join("main");
    std::fs::create_dir(&main).unwrap();
    let git = |args: &[&str]| git_text(&main, args).unwrap_or_else(|| panic!("git {args:?}"));
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "t@t"]);
    git(&["config", "user.name", "t"]);
    // The test is about which commit is checked out, not line endings: a Windows machine's `core.autocrlf=true` would give CRLF.
    git(&["config", "core.autocrlf", "false"]);
    std::fs::write(main.join("a.txt"), "pushed\n").unwrap();
    git(&["add", "a.txt"]);
    git(&["commit", "-q", "-m", "one"]);
    let sha = git(&["rev-parse", "HEAD"]).trim().to_string();
    std::fs::write(main.join("a.txt"), "dirty\n").unwrap();
    let path;
    {
        let c = super::super::Detached::new(&main, &d.path().join("wts"), &sha, BUILDS).unwrap();
        path = c.path.clone();
        assert_eq!(
            std::fs::read_to_string(path.join("a.txt")).unwrap(),
            "pushed\n",
            "the commit, not the dirty tree"
        );
    }
    assert!(!path.try_exists().unwrap(), "removed after the run");
    assert_eq!(
        std::fs::read_to_string(main.join("a.txt")).unwrap(),
        "dirty\n",
        "the main tree was not touched"
    );
}

#[test]
fn a_kept_build_folder_per_workspace_is_used_when_the_caller_sets_none() {
    let mut f = facts();
    f.target_dir = None;
    f.builds = BuildsIn::Shared("/work/pre-push/targets".into());
    let planned = plan_gates(&plan(), &change(&["crates/a.rs", "apps/dyno/src/a.rs"]), &f);
    let args = |id: &str| run_gates(&planned).into_iter().find(|g| g.id == id).unwrap().args.join(" ");
    assert!(args("clippy crates").contains(&format!("--config build.target-dir='/work/pre-push/targets{SEP}crates'")));
    assert!(args("clippy apps/dyno").contains(&format!("--config build.target-dir='/work/pre-push/targets{SEP}apps-dyno'")));
    assert!(args("clippy-windows apps/dyno").contains(&format!("--config build.target-dir='/work/pre-push/targets{SEP}apps-dyno/xwin'")));
    assert!(
        run_gates(&planned)
            .iter()
            .all(|g| g.env.iter().all(|(k, _)| !k.starts_with("CARGO_"))),
        "never a CARGO_TARGET_DIR variable"
    );
    // The caller's own CARGO_TARGET_DIR is used as the configured folder (and dropped from the child's environment, see exec).
    f.target_dir = Some("/mine".into());
    let planned = plan_gates(&plan(), &change(&["crates/a.rs"]), &f);
    let g = run_gates(&planned).into_iter().find(|g| g.id == "clippy crates").unwrap().clone();
    assert!(g.env.is_empty() && g.args.join(" ").contains("--config build.target-dir='/mine'"));
}

#[test]
fn worktree_folders_name_their_run_by_pid_and_start_time_and_only_ended_runs_are_swept() {
    use super::super::{parse_tree_name, stale_trees, tree_name};
    let name = tree_name(4242, 1_700_000_000_123, "0123456789abcdef");
    assert_eq!(name, "pp-4242-1700000000123-0123456789ab");
    assert_eq!(parse_tree_name(&name), Some((4242, 1_700_000_000_123)));
    assert_eq!(parse_tree_name("not-ours"), None);
    let names = vec![name.clone(), tree_name(7, 99, "aaa"), "other".to_string()];
    // A pid that is alive with another start time is a different process: the leftover is stale.
    let alive = |pid: u32, start: u64| pid == 4242 && start == 1_700_000_000_123;
    assert_eq!(stale_trees(&names, &alive), [tree_name(7, 99, "aaa")]);
}

#[test]
fn the_pre_push_folder_is_never_in_the_home_folder() {
    use super::super::refuse_home;
    let d = tempfile::tempdir().unwrap();
    let home = d.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let h = home.to_str().unwrap();
    assert!(refuse_home(&home.join("work/pre-push"), Some(h)).is_err());
    assert!(refuse_home(&home, Some(h)).is_err());
    assert!(refuse_home(&d.path().join("disk/pre-push"), Some(h)).is_ok());
    assert!(refuse_home(&d.path().join("anywhere"), None).is_ok());
}

/// A crashed run's locked worktree is found and removed by the next run, a live one is left alone.
#[test]
fn a_leftover_locked_worktree_of_an_ended_run_is_swept_and_a_live_ones_is_kept() {
    use crate::git::git_text;
    let d = tempfile::tempdir().unwrap();
    let main = d.path().join("main");
    std::fs::create_dir(&main).unwrap();
    let git = |args: &[&str]| git_text(&main, args).unwrap_or_else(|| panic!("git {args:?}"));
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "t@t"]);
    git(&["config", "user.name", "t"]);
    std::fs::write(main.join("a.txt"), "x\n").unwrap();
    git(&["add", "a.txt"]);
    git(&["commit", "-q", "-m", "one"]);
    let sha = git(&["rev-parse", "HEAD"]).trim().to_string();
    let trees = d.path().join("trees");
    let crashed = super::super::Detached::new(&main, &trees, &sha, BUILDS).unwrap();
    let path = crashed.path.clone();
    std::mem::forget(crashed); // the process died: no Drop ran
    assert!(
        git(&["worktree", "list", "--porcelain"]).contains("locked"),
        "it is locked while its run lives"
    );
    assert_eq!(
        super::super::sweep_stale(&main, &trees, BUILDS, &|_, _| true).0,
        0,
        "a run that may be alive keeps its folder"
    );
    assert!(path.try_exists().unwrap());
    assert_eq!(super::super::sweep_stale(&main, &trees, BUILDS, &|_, _| false).0, 1);
    assert!(!path.try_exists().unwrap());
    assert!(!git(&["worktree", "list", "--porcelain"]).contains("pp-"));
}

#[test]
fn extra_pushed_refs_are_not_measured_rows_and_never_passes() {
    let rows = super::super::extra_ref_rows(&["aaaaaaaaaaaaaaaa".to_string(), "bbb".to_string()]);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].0, "pushed commit aaaaaaaaaaaa");
    assert!(
        rows.iter()
            .all(|(_, v)| matches!(nm(v), Some((_, next)) if next.contains("one at a time")))
    );
    assert_eq!(render("h", &rows).exit, Exit::NotMeasured);
}

/// The sweep touches only its own `pp-*` entries under its own base: another agent's worktree whose folder is missing (an unmounted
/// drive) keeps its record, and a leftover of ours whose folder is gone is removed.
#[test]
fn the_sweep_never_drops_a_foreign_worktree_whose_folder_is_missing() {
    use crate::git::git_text;
    let d = tempfile::tempdir().unwrap();
    let main = d.path().join("main");
    std::fs::create_dir(&main).unwrap();
    let git = |args: &[&str]| git_text(&main, args).unwrap_or_else(|| panic!("git {args:?}"));
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "t@t"]);
    git(&["config", "user.name", "t"]);
    std::fs::write(main.join("a.txt"), "x\n").unwrap();
    git(&["add", "a.txt"]);
    git(&["commit", "-q", "-m", "one"]);
    let sha = git(&["rev-parse", "HEAD"]).trim().to_string();
    // Somebody else's worktree, unlocked, on a drive that is not mounted now.
    let foreign = d.path().join("other-drive").join("agent-wt");
    git(&["worktree", "add", "--detach", foreign.to_str().unwrap(), &sha]);
    std::fs::remove_dir_all(&foreign).unwrap();
    // Our own leftover, whose folder is gone too.
    let trees = d.path().join("trees");
    let crashed = super::super::Detached::new(&main, &trees, &sha, BUILDS).unwrap();
    let ours = crashed.path.clone();
    std::mem::forget(crashed);
    std::fs::remove_dir_all(&ours).unwrap();
    assert_eq!(super::super::sweep_stale(&main, &trees, BUILDS, &|_, _| false).0, 1);
    let list = git(&["worktree", "list", "--porcelain"]);
    assert!(list.contains("agent-wt"), "the foreign worktree's record survives:\n{list}");
    assert!(!list.contains("pp-"), "our leftover is removed:\n{list}");
}

/// A look that failed is not "gone": git's entry of a leftover stays while its folder cannot be looked at, and the sweep says so. A link to
/// itself can be followed by nobody, root included. Once the folder is gone the entry goes (the control).
#[cfg(unix)]
#[test]
fn the_sweep_keeps_gits_entry_of_a_folder_that_cannot_be_looked_at() {
    use crate::git::git_text;
    let d = tempfile::tempdir().unwrap();
    let main = d.path().join("main");
    std::fs::create_dir(&main).unwrap();
    let git = |args: &[&str]| git_text(&main, args).unwrap_or_else(|| panic!("git {args:?}"));
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "t@t"]);
    git(&["config", "user.name", "t"]);
    std::fs::write(main.join("a.txt"), "x\n").unwrap();
    git(&["add", "a.txt"]);
    git(&["commit", "-q", "-m", "one"]);
    let sha = git(&["rev-parse", "HEAD"]).trim().to_string();
    let trees = d.path().join("trees");
    let crashed = Detached::new(&main, &trees, &sha, BUILDS).unwrap();
    let ours = crashed.path.clone();
    std::mem::forget(crashed);
    crate::safe_remove::delete_folder(&ours).unwrap();
    std::os::unix::fs::symlink(&ours, &ours).unwrap();
    let said = sweep_stale(&main, &trees, BUILDS, &|_, _| false).1.join(" ");
    let listed = git(&["worktree", "list", "--porcelain"]);
    assert!(
        listed.contains("pp-") && listed.contains("\nlocked"),
        "nothing of it was touched: {listed}{said}"
    );
    assert!(said.contains("git's entry") && said.contains("is gone is not known"), "{said}");
    assert!(said.contains("stays, with its build folder"), "{said}");
    std::fs::remove_file(&ours).unwrap();
    sweep_stale(&main, &trees, BUILDS, &|_, _| false);
    assert!(!git(&["worktree", "list", "--porcelain"]).contains("pp-"));
}

/// The same with lost rights, on the worktree and on the folder around it: `git worktree remove` ends well there, forgets the worktree and
/// leaves its folder, so git is not asked. With the rights back both go.
#[cfg(unix)]
#[test]
fn the_sweep_asks_git_nothing_about_a_folder_it_may_not_look_into() {
    use crate::git::git_text;
    if !paddock_testkit::file_rights_hold() {
        paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
    }
    let d = tempfile::tempdir().unwrap();
    let main = d.path().join("main");
    std::fs::create_dir(&main).unwrap();
    let git = |args: &[&str]| git_text(&main, args).unwrap_or_else(|| panic!("git {args:?}"));
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "t@t"]);
    git(&["config", "user.name", "t"]);
    git(&["commit", "-q", "--allow-empty", "-m", "one"]);
    let sha = git(&["rev-parse", "HEAD"]).trim().to_string();
    let trees = d.path().join("trees");
    let crashed = Detached::new(&main, &trees, &sha, BUILDS).unwrap();
    let ours = crashed.path.clone();
    std::mem::forget(crashed);
    for (shut, mode) in [(&ours, 0o000), (&trees, 0o600)] {
        let rights = paddock_testkit::shut_folder(shut, mode);
        let said = super::super::remove_tree(&main, &ours, BUILDS).join(" ");
        drop(rights);
        let listed = git(&["worktree", "list", "--porcelain"]);
        assert!(
            listed.contains("pp-") && listed.contains("\nlocked"),
            "{}: {listed}{said}",
            shut.display()
        );
        assert!(said.contains("cannot be looked at"), "{said}");
    }
    sweep_stale(&main, &trees, BUILDS, &|_, _| false);
    assert!(!git(&["worktree", "list", "--porcelain"]).contains("pp-") && !ours.try_exists().unwrap());
}

/// Git forgot the worktree when one file could not be deleted, so no later push found what was left of it.
#[cfg(unix)]
#[test]
fn a_push_that_could_not_delete_all_of_its_tree_leaves_it_to_the_next_one() {
    if !paddock_testkit::file_rights_hold() {
        paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
    }
    let runs = Runs::new();
    let (run, folder) = runs.start(NEAR);
    let tree = run.path.clone();
    std::mem::forget(run);
    std::fs::create_dir(tree.join("held")).unwrap();
    std::fs::write(tree.join("held/f"), "x").unwrap();
    let rights = paddock_testkit::shut_folder(&tree.join("held"), 0o555);
    for _ in 0..2 {
        let said = sweep_stale(&runs.main(), &runs.trees(), NEAR, &|_, _| false).1.join(" ");
        assert!(said.contains("a later push tries again"), "{said}");
        assert!(crate::git::git_text(&runs.main(), &["worktree", "list"]).unwrap().contains("pp-"));
        assert!(folder.try_exists().unwrap());
    }
    drop(rights);
    sweep_stale(&runs.main(), &runs.trees(), NEAR, &|_, _| false);
    assert!(!crate::git::git_text(&runs.main(), &["worktree", "list"]).unwrap().contains("pp-"));
    assert_eq!(runs.trees().read_dir().unwrap().count(), 0, "nothing is left");
    assert!(!folder.try_exists().unwrap());
}

/// Each call to git of a removal ends badly once, and once all after it do too. What can't go now goes with the next push: until the folder is
/// gone, git lists it, and when git has forgotten it nothing is left.
#[test]
fn what_a_bad_answer_of_git_leaves_goes_with_the_next_push() {
    use crate::git_played::{Bad, Plan, watch};
    // One repository for all rounds: each of them leaves nothing that git knows, and a start of git takes long on Windows.
    let runs = Runs::new();
    let left = || {
        let (run, folder) = runs.start(NEAR);
        let tree = run.path.clone();
        std::mem::forget(run);
        (tree, folder)
    };
    let (tree, _) = left();
    let (_, calls) = watch(None, || remove_tree(&runs.main(), &tree, NEAR));
    assert!(calls.len() == 3 && !tree.try_exists().unwrap(), "{calls:?}");
    for at in 0..calls.len() {
        for how in Bad::ALL {
            for and_all_after in [false, true] {
                let what = format!("{how:?} at {at}, all after: {and_all_after}");
                let (tree, folder) = left();
                let (said, seen) = watch(Some(Plan { at, and_all_after, how }), || remove_tree(&runs.main(), &tree, NEAR));
                let listed = || crate::git::git_text(&runs.main(), &["worktree", "list"]).unwrap().contains("pp-");
                let stays = tree.try_exists().unwrap();
                assert!(listed() || !stays, "{what}: git has forgotten a folder that is there: {said:?}");
                assert!(!stays || said.join(" ").contains("a later push tries again"), "{what}: {said:?}");
                sweep_stale(&runs.main(), &runs.trees(), NEAR, &|_, _| false);
                assert!(!listed() && !tree.try_exists().unwrap(), "{what}: after the next push");
                // A build folder whose tree git has forgotten goes by its record, with the daily clean.
                assert!(
                    !folder.try_exists().unwrap() || said.join(" ").contains("its build folder"),
                    "{what}: {said:?}"
                );
                // Nothing was asked after it, so "all after" is the same round.
                if seen.len() == at + 1 {
                    break;
                }
            }
        }
    }
}

/// A folder that git lists as no worktree is not a push's to delete, whatever its name.
#[test]
fn a_folder_that_git_does_not_list_stays() {
    let runs = Runs::new();
    let tree = runs.trees().join("pp-1-1-abc");
    std::fs::create_dir_all(&tree).unwrap();
    std::fs::write(tree.join("f"), "x").unwrap();
    let said = remove_tree(&runs.main(), &tree, NEAR).join(" ");
    assert!(
        said.contains("git lists no worktree there") && tree.join("f").try_exists().unwrap(),
        "{said}"
    );
}

/// A symlink, a relative path and `~` cannot hide a folder inside the home folder.
#[cfg(unix)]
#[test]
fn a_symlink_into_home_a_relative_path_and_a_tilde_are_refused() {
    use super::super::refuse_home;
    let d = tempfile::tempdir().unwrap();
    let home = d.path().join("home");
    std::fs::create_dir_all(home.join("work")).unwrap();
    let link = d.path().join("elsewhere");
    std::os::unix::fs::symlink(home.join("work"), &link).unwrap();
    let h = home.to_str().unwrap();
    assert!(refuse_home(&link.join("pre-push"), Some(h)).is_err(), "through a symlink");
    assert!(refuse_home(std::path::Path::new("relative/pre-push"), Some(h)).is_err());
    assert!(refuse_home(std::path::Path::new("~/pre-push"), Some(h)).is_err());
    let outside = d.path().join("disk").join("pre-push");
    assert!(refuse_home(&outside, Some(h)).is_ok());
    assert!(outside.try_exists().unwrap(), "an allowed folder is created");
    // A refused folder is not created, not even empty.
    let inside = home.join("work/never/pre-push");
    assert!(refuse_home(&inside, Some(h)).is_err());
    assert!(!home.join("work/never").try_exists().unwrap(), "nothing was made inside home");
    let through_link = link.join("also-never");
    assert!(refuse_home(&through_link, Some(h)).is_err());
    assert!(!home.join("work/also-never").try_exists().unwrap());
}

/// User decision 756b: rows that build in one folder run one after the other through the push's own folder lock (held for the
/// whole use, ER-51), so cargo's "Blocking waiting for file lock on build directory" never reaches the hang detector. That needs
/// every building row's lock key to be the folder cargo really builds in. Two did not: the Windows Clippy, with no folder from
/// the caller, locked `<ws>/target/xwin` and built in cargo's default `<ws>/target` beside the host Clippy (Debrief's Windows
/// row hung 900 s behind it, push of fix/one-held-lock, 2026-12-18); the member audits built in `tools/paddock-dev/target`
/// with no lock at all.
#[test]
fn every_building_row_locks_the_folder_cargo_builds_in() {
    // The folder cargo builds in for `g`: its `build.target-dir` (relative to the row's folder), the test cache's `--build-dir`,
    // else cargo's default `<the row's folder>/target`.
    fn cargo_folder(g: &Gate) -> String {
        let a = &g.args;
        // A test-cache row names its workspace (`--workspace <ws>`); a cargo row runs in its own folder (`--workspace` is a flag).
        let ws = if a.starts_with(&["ci".into(), "test-cache".into()]) {
            a.iter()
                .position(|x| x == "--workspace")
                .and_then(|i| a.get(i + 1))
                .cloned()
                .unwrap_or_default()
        } else {
            g.cwd.clone()
        };
        let named = a
            .iter()
            .find_map(|x| x.strip_prefix("build.target-dir="))
            .map(|v| v.trim_matches(['\'', '"']).to_string())
            .or_else(|| a.iter().position(|x| x == "--build-dir").and_then(|i| a.get(i + 1)).cloned());
        match named {
            Some(d) if d.starts_with('/') || d.starts_with(&ws) => d,
            Some(d) => format!("{ws}/{d}"),
            None => format!("{ws}/target"),
        }
    }
    let change = change(&["crates/a.rs", "apps/dyno/src/a.rs", "tools/paddock-dev/src/a.rs"]);
    let own = BuildsIn::Worktree {
        dev_targets: "/dev-targets".into(),
        worktree: "/dev-targets/wt/one".into(),
    };
    for (target_dir, kept) in [
        (None, BuildsIn::Checkout),
        (Some("/t/"), BuildsIn::Checkout),
        (Some("/t/"), own.clone()),
        (None, BuildsIn::Shared("/kept/".into())),
        (None, own),
    ] {
        let mut f = facts();
        f.target_dir = target_dir.map(String::from);
        f.builds = kept.clone();
        let planned = plan_gates(&plan(), &change, &f);
        let building: Vec<&Gate> = run_gates(&planned)
            .into_iter()
            .filter(|g| {
                g.heavy
                    && (g.args.iter().any(|a| a == "clippy" || a == "nextest") || g.args.starts_with(&["ci".into(), "test-cache".into()]))
            })
            .collect();
        assert!(
            building.iter().any(|g| g.id.starts_with("clippy-windows")) && building.iter().any(|g| g.id == "member-audits"),
            "the rows under test are planned ({target_dir:?}, {kept:?}): {:?}",
            building.iter().map(|g| &g.id).collect::<Vec<_>>()
        );
        for g in building {
            assert_eq!(
                g.build_dir.as_deref().map(|d| d.trim_end_matches('/')),
                Some(cargo_folder(g).trim_end_matches('/')),
                "{} ({target_dir:?}, {kept:?}) locks another folder than cargo builds in: {:?}",
                g.id,
                g.args
            );
        }
    }
}

/// No repository is there, so nothing could be made or go even without the barrier.
#[test]
fn a_unit_test_makes_and_removes_no_worktree_of_a_real_repository() {
    let main = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let trees = main.join("trees");
    let made = super::super::Detached::new(&main, &trees, "HEAD", BUILDS).map(|_| ()).unwrap_err();
    let swept = super::super::sweep_stale(&main, &trees, BUILDS, &|_, _| false).1.join(" ");
    let removed = super::super::remove_tree(&main, &trees.join("pp-1-1-a"), BUILDS).join(" ");
    for (what, said) in [("made", format!("{made:?}")), ("swept", swept), ("removed", removed)] {
        assert!(said.contains("is outside the temp folder"), "a worktree is {what}: {said}");
    }
}

/// The build folders of the tests: beside the trees, under the name that `gen check` gives them.
const NEAR: Builds = Builds {
    folder: |tree| {
        let base = tree.parent().and_then(Path::parent).ok_or("no parent")?;
        Ok(base.join("gen-check").join(crate::kept_folders::worktree_key(tree)))
    },
    open: || Ok(Vec::new()),
};

/// A repository with one commit, and a run's tree with the build folder that a generator made for it.
struct Runs(tempfile::TempDir);

impl Runs {
    fn new() -> Runs {
        let runs = Runs(tempfile::tempdir().unwrap());
        std::fs::create_dir(runs.main()).unwrap();
        std::fs::write(runs.main().join("a.txt"), "x\n").unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.email", "t@t"],
            &["config", "user.name", "t"],
            &["add", "a.txt"],
            &["commit", "-q", "-m", "one"],
        ] {
            crate::git::git_text(&runs.main(), args).unwrap_or_else(|| panic!("git {args:?}"));
        }
        runs
    }

    fn main(&self) -> PathBuf {
        self.0.path().join("main")
    }

    fn trees(&self) -> PathBuf {
        self.0.path().join("trees")
    }

    fn start(&self, builds: Builds) -> (Detached, PathBuf) {
        let run = Detached::new(&self.main(), &self.trees(), "HEAD", builds).unwrap();
        (run, self.built(self.trees().read_dir().unwrap().next().unwrap().unwrap().path()))
    }

    fn built(&self, tree: PathBuf) -> PathBuf {
        let folder = (NEAR.folder)(&tree).unwrap();
        crate::kept_folders::record_owner(&folder, "dev:gen-check", &tree).unwrap();
        std::fs::create_dir_all(folder.join("root/debug")).unwrap();
        std::fs::write(folder.join("root/.rustc_info.json"), "{}").unwrap();
        folder
    }
}

/// Also when the run ends in a panic; and a second run at the same time keeps its tree and its folder.
#[test]
fn a_push_takes_its_own_build_folder_with_it_and_no_other_runs() {
    for ends_well in [true, false] {
        let runs = Runs::new();
        let (run, folder) = runs.start(NEAR);
        let other = runs.trees().join("pp-1-1-abc");
        let other_builds = runs.built(other.clone());
        let p = other.to_string_lossy().to_string();
        crate::git::git_text(&runs.main(), &["worktree", "add", "-q", "--detach", "--lock", &p, "HEAD"]).unwrap();
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _run = run;
            assert!(ends_well, "a gate panics");
        }));
        assert_eq!(ended.is_ok(), ends_well);
        assert!(!folder.try_exists().unwrap(), "{ends_well}");
        assert!(
            other.join("a.txt").try_exists().unwrap() && other_builds.join("root/debug").try_exists().unwrap(),
            "{ends_well}"
        );
    }
}

/// The push says why, and it says nothing when there is no build folder.
#[test]
fn a_build_folder_stays_when_its_tree_does_or_when_an_answer_is_missing() {
    let unread = || Err("lsof failed".to_string());
    let cases: [(&str, Builds, bool); 4] = [
        ("stays, with its build folder", NEAR, false),
        ("lsof failed", Builds { open: unread, ..NEAR }, true),
        (
            "is not known (no root)",
            Builds {
                folder: |_| Err("no root".into()),
                ..NEAR
            },
            true,
        ),
        ("removed the build folder", NEAR, true),
    ];
    for (said, builds, git_works) in cases {
        let runs = Runs::new();
        let (run, folder) = runs.start(NEAR);
        let tree = run.path.clone();
        std::mem::forget(run);
        let main = if git_works {
            runs.main()
        } else {
            runs.0.path().join("no-repository")
        };
        let got = remove_tree(&main, &tree, builds);
        assert!(got.len() == 1 && got[0].contains(said), "{said}: {got:?}");
        assert_eq!(tree.try_exists().unwrap(), !git_works, "{said}");
        assert_eq!(folder.try_exists().unwrap(), !said.starts_with("removed"), "{said}");
        // The next run finds it, as long as the tree is there.
        if !git_works {
            assert_eq!(remove_tree(&runs.main(), &tree, NEAR).len(), 1);
            assert!(!tree.try_exists().unwrap() && !folder.try_exists().unwrap());
            assert!(remove_tree(&runs.main(), &tree, NEAR).is_empty());
        }
    }
}

/// The pid alone does not say that a run is still there: it may be another process by now.
#[test]
fn the_build_folder_of_a_run_that_crashed_goes_with_the_next_push() {
    let runs = Runs::new();
    let (run, folder) = runs.start(NEAR);
    let tree = run.path.clone();
    std::mem::forget(run); // the process died: no Drop ran
    let (count, said) = sweep_stale(&runs.main(), &runs.trees(), NEAR, &super::super::run_may_be_alive);
    assert!(
        count == 0 && said.is_empty() && tree.try_exists().unwrap() && folder.try_exists().unwrap(),
        "it runs: {said:?}"
    );
    // The folder of the tree is gone, its record in git is there: the build folder is still found by its name.
    std::fs::remove_dir_all(&tree).unwrap();
    let (count, said) = sweep_stale(&runs.main(), &runs.trees(), NEAR, &|_, _| false);
    assert!(
        count == 1 && said.len() == 1 && said[0].contains("removed the build folder"),
        "{said:?}"
    );
    assert!(!folder.try_exists().unwrap());
    let me = std::process::id();
    let started = paddock_proc::ProcessId::of(me).unwrap().started().as_micros();
    assert!(super::super::run_may_be_alive(me, started) && !super::super::run_may_be_alive(me, started - 3_600_000_000));
}

thread_local!(static ASKED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });

/// It goes the one way of every build folder: moved away first, asked about again, and put back when somebody uses it by then. So a push
/// that is killed while it deletes leaves a test leftover with its record, which the daily clean finds.
#[test]
fn a_pushs_build_folder_goes_the_way_of_every_build_folder() {
    let runs = Runs::new();
    let (run, folder) = runs.start(NEAR);
    let tree = run.path.clone();
    std::mem::forget(run);
    let used_later = Builds {
        open: || {
            ASKED.set(ASKED.get() + 1);
            if ASKED.get() == 1 {
                Ok(Vec::new())
            } else {
                Err("the second list".into())
            }
        },
        ..NEAR
    };
    let said = remove_tree(&runs.main(), &tree, used_later);
    assert!(said.len() == 1 && said[0].contains("the second list"), "{said:?}");
    assert!(folder.join("root/debug").try_exists().unwrap());
}

/// Whether an entry of git is a leftover of a push is not known: it stays and is named, and the others go. Everything stays when the entries or
/// the folder of the worktrees cannot be looked at.
#[cfg(unix)]
#[test]
fn the_sweep_names_what_it_cannot_look_at_and_goes_on() {
    if !paddock_testkit::file_rights_hold() {
        paddock_testkit::not_measured!("this user may pass over the rights of a folder", "run it as another user");
    }
    let runs = Runs::new();
    let (run, _) = runs.start(NEAR);
    // By hand: two of one process would have one name.
    let trees = [run.path.clone(), runs.trees().join("pp-1-1-abc")];
    std::mem::forget(run);
    runs.built(trees[1].clone());
    let p = trees[1].to_string_lossy().to_string();
    crate::git::git_text(&runs.main(), &["worktree", "add", "-q", "--detach", "--lock", &p, "HEAD"]).unwrap();
    let there = |n: usize| trees[n].try_exists().unwrap();
    let sweep = || sweep_stale(&runs.main(), &runs.trees(), NEAR, &|_, _| false);
    let entries = runs.main().join(".git/worktrees");
    let rights = paddock_testkit::shut_folder(&entries, 0o300);
    let (count, said) = sweep();
    drop(rights);
    assert!(count == 0 && there(0) && there(1), "{said:?}");
    assert!(said.join(" ").contains("were not looked for"), "{said:?}");
    let own = std::fs::read_dir(&entries)
        .unwrap()
        .flatten()
        .map(|e| e.path().join("gitdir"))
        .find(|f| {
            let name = trees[0].file_name().unwrap().to_str().unwrap();
            std::fs::read_to_string(f).unwrap().contains(name)
        })
        .unwrap();
    let text = std::fs::read(&own).unwrap();
    std::fs::remove_file(&own).unwrap();
    std::fs::create_dir(&own).unwrap();
    let (count, said) = sweep();
    assert!(count == 1 && there(0) && !there(1), "{said:?}");
    assert!(
        said.join(" ").contains("whether its worktree is a leftover of a push is not known"),
        "{said:?}"
    );
    crate::safe_remove::delete_folder(&own).unwrap();
    std::fs::write(&own, text).unwrap();
    assert!(sweep().0 == 1 && !there(0), "with the entry back it goes");
}
