//! The landing step (user decision 235, 2026-12-03): `worktree clean --landed <train> --member <branch>...` drops the train's own,
//! its members' and their sync worktrees with their recorded build folders, locked or not, once the train is in the base; and
//! `worktree build-dir` records the build folder the documented way. Throw-away repositories only (ER-14).
use super::Fixture;
use super::list_clean::Inside;
use std::path::{Path, PathBuf};

fn p(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// A member worktree with one commit, still locked, as a builder hands it over.
fn member(fx: &Fixture, name: &str) -> PathBuf {
    let path = fx.add(name);
    fx.commit_in(&path, &format!("{name}.txt"));
    path
}

/// The train: a worktree that merges `members` and is landed on origin/main (the integrator's push).
fn landed_train(fx: &Fixture, train: &str, members: &[&str]) -> PathBuf {
    let path = fx.add(train);
    for m in members {
        fx.git(&path, &["merge", "-q", "--no-ff", "-m", &format!("Merge {m} into {train}"), m]);
    }
    fx.land(train);
    path
}

/// `build-dir` run inside `wt`: the folder it printed.
fn build_dir(fx: &Fixture, wt: &Path, workspace: &str) -> PathBuf {
    let r = fx.dev_in(wt, &["worktree", "build-dir", workspace]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    let dir = PathBuf::from(r.json["path"].as_str().unwrap());
    std::fs::write(dir.join("artifact"), vec![1u8; 8192]).unwrap();
    dir
}

fn landing(fx: &Fixture, train: &str, members: &[&str], extra: &[&str]) -> super::Run {
    let mut args = vec!["worktree", "clean", "--landed", train];
    for m in members {
        args.extend(["--member", m]);
    }
    args.extend_from_slice(extra);
    fx.dev(&args)
}

fn reason<'a>(r: &'a super::Run, path: &Path) -> &'a str {
    r.json["kept"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["path"] == p(path))
        .unwrap_or_else(|| panic!("{path:?} not kept: {}", r.json))["reason"]
        .as_str()
        .unwrap()
}

fn removed(r: &super::Run) -> Vec<String> {
    let mut v: Vec<String> = r.json["removed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["path"].as_str().unwrap().to_string())
        .collect();
    v.sort();
    v
}

#[test]
fn a_landed_train_drops_its_locked_worktrees_and_their_recorded_build_folders_and_no_others() {
    let fx = Fixture::new();
    let (m1, m2) = (member(&fx, "m1"), member(&fx, "m2"));
    assert_eq!(fx.claim(&m1, "builder-1").code, 0);
    let train = landed_train(&fx, "train", &["m1", "m2"]);
    // The integrator's sync worktree of m1: a branch `sync/m1/<sha>` at m1's tip.
    let sync = fx.path("sync-m1");
    let tip = fx.git(&m1, &["rev-parse", "HEAD"]);
    fx.git(
        &fx.primary,
        &[
            "worktree",
            "add",
            "--lock",
            "--reason",
            "owner=integrator:sync",
            "-b",
            &format!("sync/m1/{}", &tip[..7]),
            p(&sync),
            &tip,
        ],
    );
    // A bystander: locked, not in main; and a worktree of a branch in main that this landing does not name.
    let other = member(&fx, "other");
    let (b1, b2, bt) = (
        build_dir(&fx, &m1, "crates"),
        build_dir(&fx, &m2, "crates"),
        build_dir(&fx, &train, "tools"),
    );
    let bother = build_dir(&fx, &other, "crates");
    assert!(m1.join(".paddock-owner.toml").exists());
    assert!(
        fx.lock_reason(&m1).is_some() && fx.lock_reason(&train).is_some(),
        "the worktrees are locked before the drop"
    );

    let r = landing(&fx, "train", &["m1", "m2"], &[]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    let mut want = vec![p(&m1).to_string(), p(&m2).to_string(), p(&train).to_string(), p(&sync).to_string()];
    want.sort();
    assert_eq!(removed(&r), want, "{}", r.json);
    for gone in [&m1, &m2, &train, &sync, &b1, &b2, &bt] {
        assert!(!gone.exists(), "{gone:?} must be dropped");
    }
    assert!(
        other.exists() && bother.exists(),
        "a worktree the landing does not name stays, and so does its build folder"
    );
    assert!(fx.lock_reason(&other).is_some(), "its lock too");
    assert_eq!(fx.owner_of(&m1), None, "the owner entry goes with it");
    for b in ["m1", "m2", "train"] {
        assert!(
            !fx.git_ok(&fx.primary, &["rev-parse", "--verify", "-q", &format!("refs/heads/{b}")]),
            "{b}: its landed branch goes"
        );
    }
    let freed: u64 = r.json["removed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["evicted"]["bytes"].as_u64().unwrap())
        .sum();
    assert!(freed >= 3 * 8192, "{}", r.json);
}

#[test]
fn a_lock_alone_keeps_a_worktree_in_plain_clean_but_not_in_the_landing_step() {
    let fx = Fixture::new();
    let m = member(&fx, "m1");
    landed_train(&fx, "train", &["m1"]);
    let plain = fx.dev(&["worktree", "clean"]);
    assert!(
        removed(&plain).is_empty(),
        "ER-2: plain cleanup never removes a locked worktree: {}",
        plain.json
    );
    assert!(reason(&plain, &m).contains("locked"));
    assert!(m.exists());
    let r = landing(&fx, "train", &["m1"], &[]);
    assert!(removed(&r).contains(&p(&m).to_string()), "{}", r.json);
    assert!(!m.exists());
}

#[test]
fn dirty_stashed_busy_and_unlanded_worktrees_are_kept_each_with_its_reason() {
    let fx = Fixture::new();
    let dirty = member(&fx, "dirty");
    let stashed = member(&fx, "stashed");
    let busy = member(&fx, "busy");
    let late = member(&fx, "late");
    let train = landed_train(&fx, "train", &["dirty", "stashed", "busy"]);
    // `late` was never merged into the train, so its tip is not in main.
    std::fs::write(dirty.join("wip.txt"), "x").unwrap();
    std::fs::write(stashed.join("wip.txt"), "x").unwrap();
    fx.git(&stashed, &["stash", "push", "-q", "-u"]);
    let _proc = Inside::at(&busy);
    let members = ["dirty", "stashed", "busy", "late"];
    let r = landing(&fx, "train", &members, &[]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert!(reason(&r, &dirty).contains("1 untracked"), "{}", reason(&r, &dirty));
    assert!(reason(&r, &stashed).contains("stash"), "{}", reason(&r, &stashed));
    assert!(reason(&r, &busy).contains("current folder"), "{}", reason(&r, &busy));
    assert!(reason(&r, &late).contains("not merged"), "{}", reason(&r, &late));
    for kept in [&dirty, &stashed, &busy, &late] {
        assert!(kept.exists(), "{kept:?} must stay");
    }
    assert!(dirty.join("wip.txt").exists(), "uncommitted work survives");
    assert!(fx.lock_reason(&dirty).is_some(), "a kept worktree keeps its lock");
    assert_eq!(removed(&r), vec![p(&train).to_string()], "{}", r.json);

    // Positive control (ER-33): the same worktrees go once what kept them is gone, so each check can see its signal.
    fx.git(&fx.primary, &["stash", "drop", "-q"]);
    std::fs::remove_file(dirty.join("wip.txt")).unwrap();
    drop(_proc);
    let again = landing(&fx, "train", &["dirty", "stashed", "busy"], &[]);
    assert_eq!(again.code, 0, "{} {}", again.json, again.err);
    assert!(
        !dirty.exists() && !stashed.exists() && !busy.exists(),
        "the checks held only while their signal was there: {}",
        again.json
    );
}

#[test]
fn a_commit_no_remote_has_keeps_the_landed_worktree() {
    let fx = Fixture::new();
    let m = member(&fx, "m1");
    let train = fx.add("train");
    fx.git(&train, &["merge", "-q", "--no-ff", "-m", "Merge m1 into train", "m1"]);
    // A base that is a local branch holding the train: the member's commit is "landed" there but no remote has it.
    fx.git(&fx.primary, &["branch", "localbase", "train"]);
    let r = landing(&fx, "train", &["m1"], &["--base", "localbase"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert!(reason(&r, &m).contains("1 commit(s) on no remote branch"), "{}", reason(&r, &m));
    assert!(m.exists() && train.exists());
    // Positive control: once a remote has the commits, the same call drops both.
    fx.git(&train, &["push", "-q", "origin", "HEAD:refs/heads/train"]);
    fx.git(&fx.primary, &["fetch", "-q", "origin"]);
    let again = landing(&fx, "train", &["m1"], &["--base", "localbase"]);
    assert!(!m.exists() && !train.exists(), "{}", again.json);
}

#[test]
fn a_train_not_in_the_base_refuses_everything() {
    let fx = Fixture::new();
    let m = member(&fx, "m1");
    let train = fx.add("train");
    fx.git(&train, &["merge", "-q", "--no-ff", "-m", "Merge m1", "m1"]);
    let r = landing(&fx, "train", &["m1"], &[]);
    assert_eq!(r.code, 4, "{} {}", r.json, r.err);
    assert!(r.err.contains("not in origin/main"), "{}", r.err);
    assert!(m.exists() && train.exists());
    // A train whose branch is gone (an earlier call dropped it) still lets each member go by its own tip: m1 is not in main, so it stays.
    let none = landing(&fx, "no-such-train", &["m1"], &[]);
    assert_eq!(none.code, 0, "{} {}", none.json, none.err);
    assert!(reason(&none, &m).contains("not merged"), "{}", none.json);
    assert!(m.exists());
}

#[test]
fn only_the_integrator_that_owns_the_train_or_the_coordinator_runs_the_landing_drop() {
    let fx = Fixture::new();
    let m = member(&fx, "m1");
    let train = landed_train(&fx, "train", &["m1"]);
    assert_eq!(fx.claim(&train, "integrator-A").code, 0);
    let other = fx.dev(&["worktree", "clean", "--landed", "train", "--member", "m1", "--agent", "builder-B"]);
    assert_eq!(other.code, 4, "{} {}", other.json, other.err);
    assert!(m.exists() && train.exists());
    let owner = fx.dev(&[
        "worktree",
        "clean",
        "--landed",
        "train",
        "--member",
        "m1",
        "--agent",
        "integrator-A",
    ]);
    assert_eq!(owner.code, 0, "{} {}", owner.json, owner.err);
    assert!(!m.exists() && !train.exists());
}

#[test]
fn a_dry_run_names_what_would_go_and_changes_nothing() {
    let fx = Fixture::new();
    let m = member(&fx, "m1");
    let b = build_dir(&fx, &m, "crates");
    landed_train(&fx, "train", &["m1"]);
    let r = landing(&fx, "train", &["m1"], &["--dry-run"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(removed(&r).contains(&p(&m).to_string()));
    assert!(m.exists() && b.exists() && fx.lock_reason(&m).is_some());
}

#[test]
fn build_dir_records_the_folder_for_its_worktree_and_drop_removes_it() {
    let fx = Fixture::new();
    let w = fx.add("w1");
    let dir = build_dir(&fx, &w, "crates");
    assert!(dir.starts_with(&fx.root) && dir.to_string_lossy().ends_with("-crates"), "{dir:?}");
    let rec = std::fs::read_to_string(dir.join(".paddock-owner.toml")).unwrap();
    assert!(rec.contains("kind = \"build\"") && rec.contains(p(&w)), "{rec}");
    assert_eq!(
        build_dir(&fx, &w, "crates"),
        dir,
        "the same worktree and workspace always give the same folder"
    );
    assert_ne!(build_dir(&fx, &w, "debrief"), dir, "one folder per workspace");
    assert_eq!(fx.dev(&["worktree", "claim", p(&w), "--agent", "a"]).code, 0);
    fx.commit_in(&w, "x.txt");
    fx.git(&w, &["push", "-q", "origin", "HEAD:refs/heads/w1"]);
    let r = fx.dev(&["worktree", "drop", p(&w), "--agent", "a"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert!(!dir.exists(), "drop removes the recorded folder: {}", r.json);
}

#[test]
fn build_dir_refuses_the_primary_checkout_and_a_bad_workspace_name() {
    let fx = Fixture::new();
    let r = fx.dev_in(&fx.primary, &["worktree", "build-dir", "crates"]);
    assert_eq!(r.code, 4, "{} {}", r.json, r.err);
    let w = fx.add("w1");
    let bad = fx.dev_in(&w, &["worktree", "build-dir", "../x"]);
    assert_eq!(bad.code, 2, "{}", bad.json);
    assert!(bad.json["error"].as_str().unwrap().contains("not a worktree name"), "{}", bad.json);
}
