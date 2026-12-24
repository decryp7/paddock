use super::*;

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
        let c = super::super::Detached::new(&main, &d.path().join("wts"), &sha, &|_| None).unwrap();
        path = c.path.clone();
        assert_eq!(
            std::fs::read_to_string(path.join("a.txt")).unwrap(),
            "pushed\n",
            "the commit, not the dirty tree"
        );
    }
    assert!(!path.exists(), "removed after the run");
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
    f.kept_targets = Some("/work/pre-push/targets/".into());
    let planned = plan_gates(&plan(), &change(&["crates/a.rs", "apps/dyno/src/a.rs"]), &f);
    let args = |id: &str| run_gates(&planned).into_iter().find(|g| g.id == id).unwrap().args.join(" ");
    assert!(args("clippy crates").contains("--config build.target-dir='/work/pre-push/targets/crates'"));
    assert!(args("clippy apps/dyno").contains("--config build.target-dir='/work/pre-push/targets/apps-dyno'"));
    assert!(args("clippy-windows apps/dyno").contains("--config build.target-dir='/work/pre-push/targets/apps-dyno/xwin'"));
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
    let crashed = super::super::Detached::new(&main, &trees, &sha, &|_| None).unwrap();
    let path = crashed.path.clone();
    std::mem::forget(crashed); // the process died: no Drop ran
    assert!(
        git(&["worktree", "list", "--porcelain"]).contains("locked"),
        "it is locked while its run lives"
    );
    assert_eq!(
        super::super::sweep_stale(&main, &trees, &|_, _| true, &|_| None),
        0,
        "a run that may be alive keeps its folder"
    );
    assert!(path.exists());
    assert_eq!(super::super::sweep_stale(&main, &trees, &|_, _| false, &|_| None), 1);
    assert!(!path.exists());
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
    let crashed = super::super::Detached::new(&main, &trees, &sha, &|_| None).unwrap();
    let ours = crashed.path.clone();
    std::mem::forget(crashed);
    std::fs::remove_dir_all(&ours).unwrap();
    assert_eq!(super::super::sweep_stale(&main, &trees, &|_, _| false, &|_| None), 1);
    let list = git(&["worktree", "list", "--porcelain"]);
    assert!(list.contains("agent-wt"), "the foreign worktree's record survives:\n{list}");
    assert!(!list.contains("pp-"), "our leftover is removed:\n{list}");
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
    assert!(outside.exists(), "an allowed folder is created");
    // A refused folder is not created, not even empty.
    let inside = home.join("work/never/pre-push");
    assert!(refuse_home(&inside, Some(h)).is_err());
    assert!(!home.join("work/never").exists(), "nothing was made inside home");
    let through_link = link.join("also-never");
    assert!(refuse_home(&through_link, Some(h)).is_err());
    assert!(!home.join("work/also-never").exists());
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
    for (target_dir, kept) in [(None, None), (Some("/t/"), None), (None, Some("/kept/"))] {
        let mut f = facts();
        f.target_dir = target_dir.map(String::from);
        f.kept_targets = kept.map(String::from);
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

/// Roadmap 1116: the gen check in a throw-away worktree builds into a folder keyed by that worktree, which nothing ever uses again.
/// It goes with the worktree, on the run's end and when a later run sweeps a killed one; another worktree's folder stays.
#[cfg(unix)]
#[test]
fn a_throw_away_worktrees_own_gen_check_folder_goes_with_it() {
    use crate::git::git_text;
    use std::path::Path;
    let d = tempfile::tempdir().unwrap();
    let root = paddock_env::winpath::real(d.path()).unwrap();
    let main = root.join("main");
    std::fs::create_dir(&main).unwrap();
    let git = |args: &[&str]| git_text(&main, args).unwrap_or_else(|| panic!("git {args:?}"));
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "t@t"]);
    git(&["config", "user.name", "t"]);
    std::fs::write(main.join("a.txt"), "x\n").unwrap();
    git(&["add", "a.txt"]);
    git(&["commit", "-q", "-m", "one"]);
    let sha = git(&["rev-parse", "HEAD"]).trim().to_string();
    let targets = root.join("targets");
    let trees = root.join("trees");
    let env = {
        let t = targets.to_string_lossy().into_owned();
        move |k: &str| (k == "PADDOCK_DEV_TARGETS").then(|| t.clone())
    };
    let gen_check = |tree: &Path| {
        let dir = targets.join("gen-check").join(crate::kept_folders::worktree_key(tree));
        crate::kept_folders::record_owner(&dir, "dev:gen-check", tree).unwrap();
        std::fs::create_dir_all(dir.join("crates")).unwrap();
        dir
    };
    let other = gen_check(&root.join("another-worktree"));
    let run = super::super::Detached::new(&main, &trees, &sha, &env).unwrap();
    let mine = gen_check(&run.path);
    drop(run);
    assert!(!mine.exists(), "the run's gen-check folder is gone with its worktree");
    assert!(other.is_dir(), "control");
    let killed = super::super::Detached::new(&main, &trees, &sha, &env).unwrap();
    let left = gen_check(&killed.path);
    std::mem::forget(killed);
    assert_eq!(super::super::sweep_stale(&main, &trees, &|_, _| false, &env), 1);
    assert!(!left.exists(), "the sweep of a killed run removes its folder too");
    assert!(other.is_dir());
}
