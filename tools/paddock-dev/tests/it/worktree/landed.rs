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

/// The branches (`refs/heads/...`) that still exist, of `names`.
fn branches_left(fx: &Fixture, names: &[&str]) -> Vec<String> {
    names
        .iter()
        .filter(|b| fx.git_ok(&fx.primary, &["rev-parse", "--verify", "-q", &format!("refs/heads/{b}")]))
        .map(|b| b.to_string())
        .collect()
}

/// Decision 357: the landing also drops the train's own sync worktrees and the sync branches (`sync/<member>`, `sync/<member>/<sha>`,
/// `wip/integrator-<train label>-sync-*`) of every member it names, landed or not: they are rebuilt per train. A dirty one and one
/// with a commit no remote has stay, each with its reason; another train's and an unnamed member's are not touched.
#[test]
fn a_landing_drops_the_trains_sync_worktrees_and_branches_of_every_named_member_landed_or_not() {
    let fx = Fixture::new();
    let m1 = member(&fx, "m1");
    let late = member(&fx, "late");
    fx.git(&late, &["push", "-q", "origin", "HEAD:refs/heads/late"]);
    let train = landed_train(&fx, "train-bh", &["m1"]);
    let train_tip = fx.git(&train, &["rev-parse", "HEAD"]);
    // `late` was pulled from the train: its sync worktree merges the train into it, is pushed as its sync ref and is not in main.
    let sync = fx.path("sync-late");
    fx.git(
        &fx.primary,
        &[
            "worktree",
            "add",
            "--lock",
            "--reason",
            "owner=integrator:sync",
            "-b",
            "wip/integrator-bh-sync-m2",
            p(&sync),
            "late",
        ],
    );
    fx.git(
        &sync,
        &["merge", "-q", "--no-ff", "-m", "Merge train-bh into sync/late", &train_tip],
    );
    let sync_tip = fx.git(&sync, &["rev-parse", "HEAD"]);
    fx.git(
        &sync,
        &["push", "-q", "origin", &format!("HEAD:refs/heads/sync/late/{}", &sync_tip[..9])],
    );
    std::fs::write(sync.join("wip.txt"), "x").unwrap();
    // Branches with no worktree: pushed or in main (they go), one with a commit no remote has, and others the landing does not name.
    let m1_tip = fx.git(&m1, &["rev-parse", "HEAD"]);
    let nested = format!("sync/m1/{}", &m1_tip[..9]);
    fx.git(&fx.primary, &["branch", &nested, &m1_tip]);
    fx.git(&fx.primary, &["branch", "wip/integrator-bh-sync-m1", &train_tip]);
    fx.git(&fx.primary, &["branch", "sync/late", "late"]);
    fx.git(&fx.primary, &["branch", "wip/integrator-zz-sync-m1", &train_tip]);
    fx.git(&fx.primary, &["branch", "sync/other/abcdef123", &train_tip]);
    let lone = fx.path("lone");
    fx.git(
        &fx.primary,
        &["worktree", "add", "-q", "-b", "wip/integrator-bh-sync-m3", p(&lone), &train_tip],
    );
    fx.commit_in(&lone, "unpushed.txt");
    fx.git(&fx.primary, &["worktree", "remove", p(&lone)]);

    let r = landing(&fx, "train-bh", &["m1", "late"], &[]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert!(reason(&r, &sync).contains("uncommitted"), "a dirty sync worktree stays: {}", r.json);
    assert!(sync.exists());
    assert_eq!(
        branches_left(
            &fx,
            &[
                &nested,
                "wip/integrator-bh-sync-m1",
                "sync/late",
                "wip/integrator-bh-sync-m3",
                "wip/integrator-zz-sync-m1",
                "sync/other/abcdef123"
            ]
        ),
        vec!["wip/integrator-bh-sync-m3", "wip/integrator-zz-sync-m1", "sync/other/abcdef123"],
        "{}",
        r.json
    );
    let kept: Vec<&str> = r.json["kept_branches"]
        .as_array()
        .unwrap_or_else(|| panic!("no kept_branches: {}", r.json))
        .iter()
        .map(|b| b["branch"].as_str().unwrap())
        .collect();
    assert_eq!(kept, vec!["wip/integrator-bh-sync-m3"], "{}", r.json);
    assert!(
        r.json["kept_branches"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("on no remote branch"),
        "{}",
        r.json
    );

    // Positive control (ER-33): once its work is gone the pulled member's sync worktree goes too, although it is not in main.
    std::fs::remove_file(sync.join("wip.txt")).unwrap();
    let again = landing(&fx, "train-bh", &["m1", "late"], &[]);
    assert_eq!(again.code, 0, "{} {}", again.json, again.err);
    assert!(!sync.exists(), "{}", again.json);
    assert!(branches_left(&fx, &["wip/integrator-bh-sync-m2"]).is_empty(), "{}", again.json);
    assert!(
        late.exists(),
        "the pulled member's own worktree is not in main and stays: {}",
        again.json
    );
}

/// The folder name `kept_folders::test_tmp_folder` gives a worktree: 8 hex digits of an FNV-1a hash of its resolved path.
fn test_tmp_name(worktree: &Path) -> String {
    let path = paddock_env::winpath::real(worktree).unwrap();
    let hash = path
        .to_string_lossy()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("{:08x}", hash & 0xffff_ffff)
}

/// A worktree's test temp folder with a test clone inside, as `./dev throttle` leaves it.
fn test_tmp_with_clone(fx: &Fixture, w: &Path) -> PathBuf {
    let dir = fx.root.join("tt").join(test_tmp_name(w));
    std::fs::create_dir_all(dir.join("full-checkout-abc")).unwrap();
    fx.git(&dir.join("full-checkout-abc"), &["init", "-q"]);
    let link = paddock_env::winpath::real(w).unwrap();
    std::fs::write(
        dir.join(".paddock-owner.toml"),
        format!(
            "version = 1\nkind = \"build\"\nowner = \"dev:test-tmp\"\nbranch = \"\"\nhead = \"\"\ncreated = \"2026-12-01T00:00:00Z\"\n\
             last_used = \"2026-12-01T00:00:00Z\"\nrepo = \"\"\nlink = \"{}\"\n",
            link.display()
        ),
    )
    .unwrap();
    dir
}

/// Sets the modification time of everything under `dir` (and `dir`) five days back, so that nothing counts as recently used.
fn age(dir: &Path) {
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(5 * 24 * 3600);
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                stack.push(e.path());
            } else {
                std::fs::File::options()
                    .write(true)
                    .open(e.path())
                    .unwrap()
                    .set_modified(old)
                    .unwrap();
            }
        }
        std::fs::File::open(&d).unwrap().set_modified(old).unwrap();
    }
}

/// Decision of 2026-12-20: a test temp folder of a worktree that is gone is judged by one rule, a command of its own. While the rule
/// is off a drop leaves the folder and says why; a plain `disk clean` does not touch it; `--only orphan-test-temp` lists it in a dry
/// run (and writes the list), and `--apply` removes only the paths of a list it is given, each judged again.
#[test]
fn a_dropped_worktrees_test_clone_folder_is_listed_by_a_dry_run_and_removed_only_from_a_reviewed_list() {
    let fx = Fixture::new();
    let w = fx.add("w1");
    let dir = test_tmp_with_clone(&fx, &w);
    let other = fx.add("w2");
    let alive = test_tmp_with_clone(&fx, &other);
    age(&dir);
    age(&alive);
    assert_eq!(fx.dev(&["worktree", "claim", p(&w), "--agent", "a"]).code, 0);
    fx.commit_in(&w, "x.txt");
    fx.git(&w, &["push", "-q", "origin", "HEAD:refs/heads/w1"]);
    let r = fx.dev(&["worktree", "drop", p(&w), "--agent", "a"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert!(!w.exists());
    assert!(dir.exists(), "the rule is off for a drop: it only reports: {}", r.json);
    assert!(r.json.to_string().contains("left for"), "{}", r.json);

    let index = fx.root.join("index.sqlite");
    let list = fx.root.join("reviewed.txt");
    let clean = |extra: &[&str]| {
        let mut args = vec!["disk", "clean"];
        args.extend_from_slice(extra);
        args.extend(["--root", p(&fx.root), "--index", p(&index), "--live-hours", "0", "--jobs", "2"]);
        super::run_of(fx.cmd(&fx.primary, &args).output().unwrap())
    };
    let only = ["--only", "orphan-test-temp"];

    // A plain clean, applied, leaves the folder alone as before.
    assert_eq!(clean(&["--apply"]).code, 0);
    assert!(dir.exists(), "a plain clean does not use the rule");

    // The dry run lists and writes the list; it removes nothing.
    let dry = clean(&[only[0], only[1], "--dry-run", "--write-list", p(&list)]);
    assert_eq!(dry.code, 0, "{} {}", dry.json, dry.err);
    assert_eq!(dry.json["removed"].as_array().unwrap().len(), 1, "{}", dry.json);
    assert_eq!(dry.json["removed"][0]["path"], p(&dir), "{}", dry.json);
    assert!(dry.json["removed"][0]["worktree"].as_str().unwrap().ends_with("w1"), "{}", dry.json);
    let live = dry.json["kept"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["path"] == p(&alive))
        .expect("the live one is listed as kept");
    assert!(live["reason"].as_str().unwrap().contains("still exists"), "{}", dry.json);
    assert!(std::fs::read_to_string(&list).unwrap().lines().any(|l| l == p(&dir)));
    assert!(dir.exists() && alive.exists(), "a dry run removes nothing");

    // Neither `--list` without `--apply`, nor `--apply` without a list, removes anything.
    assert_eq!(clean(&[only[0], only[1], "--list", p(&list)]).code, 0);
    assert!(dir.exists(), "--list without --apply is a dry run");
    let no_list = clean(&[only[0], only[1], "--apply"]);
    assert_ne!(no_list.code, 0, "{}", no_list.json);
    assert!(dir.exists(), "--apply without a list is refused");

    // A list that does not name the folder removes nothing, and a path that is not a test temp folder is kept with its reason.
    let other_list = fx.root.join("other.txt");
    std::fs::write(&other_list, format!("{}\n{}\n", p(&alive), p(&fx.root.join("wt"))).as_str()).unwrap();
    let wrong = clean(&[only[0], only[1], "--apply", "--list", p(&other_list)]);
    assert_eq!(wrong.code, 0, "{} {}", wrong.json, wrong.err);
    assert!(dir.exists() && alive.exists() && fx.root.join("wt").exists(), "{}", wrong.json);
    assert_eq!(wrong.json["removed"].as_array().unwrap().len(), 0, "{}", wrong.json);

    // The reviewed list removes its folder, and only that one; a path that is already gone is not counted as removed.
    std::fs::write(&list, format!("{}\n{}\n", p(&dir), p(&fx.root.join("tt/00000000")))).unwrap();
    let go = clean(&[only[0], only[1], "--apply", "--list", p(&list)]);
    assert_eq!(go.code, 0, "{} {}", go.json, go.err);
    assert!(!dir.exists(), "{}", go.json);
    assert_eq!(go.json["removed"].as_array().unwrap().len(), 1, "{}", go.json);
    assert_eq!(go.json["not_there"].as_array().unwrap().len(), 1, "{}", go.json);
    assert!(alive.exists() && other.exists(), "the folder of a worktree that exists stays");
}

/// ER-21 (the second time a trailing `/` led a delete through a link, review of 2026-11-15 and of 2026-12-20): a reviewed list line
/// that is not an exact path, or that names a link, never reaches a delete, and nothing behind the link is touched.
#[cfg(unix)]
#[test]
fn a_listed_link_or_a_path_that_is_not_in_its_exact_form_is_refused_and_nothing_behind_it_is_removed() {
    let fx = Fixture::new();
    let w = fx.add("w3");
    let name = test_tmp_name(&w);
    let link = paddock_env::winpath::real(&w).unwrap();
    assert_eq!(fx.dev(&["worktree", "claim", p(&w), "--agent", "a"]).code, 0);
    fx.commit_in(&w, "x.txt");
    fx.git(&w, &["push", "-q", "origin", "HEAD:refs/heads/w3"]);
    assert_eq!(fx.dev(&["worktree", "drop", p(&w), "--agent", "a"]).code, 0);
    // A folder that looks exactly like this worktree's test temp folder, but is somewhere else, and a link to it where it should be.
    let moved = fx.root.join("outside").join("moved");
    std::fs::create_dir_all(&moved).unwrap();
    std::fs::write(moved.join("precious"), "x").unwrap();
    std::fs::write(
        moved.join(".paddock-owner.toml"),
        format!(
            "version = 1\nkind = \"build\"\nowner = \"dev:test-tmp\"\nbranch = \"\"\nhead = \"\"\ncreated = \"2026-12-01T00:00:00Z\"\n\
             last_used = \"2026-12-01T00:00:00Z\"\nrepo = \"\"\nlink = \"{}\"\n",
            link.display()
        ),
    )
    .unwrap();
    age(&moved);
    let tt = fx.root.join("tt");
    std::fs::create_dir_all(&tt).unwrap();
    std::os::unix::fs::symlink(&moved, tt.join(&name)).unwrap();
    let index = fx.root.join("index.sqlite");
    for line in [
        format!("{}/{name}/", p(&tt)),
        format!("{}/{name}/.", p(&tt)),
        format!("{}//{name}", p(&tt)),
        format!("{}/./{name}", p(&tt)),
        format!("{}/{name}/../{name}", p(&tt)),
        format!("{}/{name}", p(&tt)),
    ] {
        let list = fx.root.join("l.txt");
        std::fs::write(&list, format!("{line}\n")).unwrap();
        let args = [
            "disk",
            "clean",
            "--only",
            "orphan-test-temp",
            "--apply",
            "--list",
            p(&list),
            "--root",
            p(&fx.root),
            "--index",
            p(&index),
        ];
        let r = super::run_of(fx.cmd(&fx.primary, &args).output().unwrap());
        assert!(
            moved.join("precious").exists(),
            "{line:?} reached a delete behind the link: {} {}",
            r.json,
            r.err
        );
        assert!(moved.join(".paddock-owner.toml").exists(), "{line:?}");
    }
}
