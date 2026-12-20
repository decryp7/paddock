//! The rule for a gone worktree's test temp folder: each condition alone keeps the folder, and the folder goes when all hold.
use super::*;
use crate::kept_folders::{TEST_TMP_OWNER, record_owner, test_tmp_folder};
use std::cell::Cell;
use std::rc::Rc;

struct Fx {
    _d: tempfile::TempDir,
    dt: PathBuf,
    /// The worktree that is gone (its parent folder exists).
    wt: PathBuf,
    dir: PathBuf,
}

/// A test temp folder of a gone worktree with a marked, clean test repository inside.
fn fx() -> Fx {
    let d = tempfile::tempdir().unwrap();
    let dt = paddock_env::winpath::real(d.path()).unwrap();
    std::fs::create_dir_all(dt.join("wt")).unwrap();
    let wt = dt.join("wt").join("alpha");
    let dir = test_tmp_folder(&dt, &wt);
    record_owner(&dir, TEST_TMP_OWNER, &wt).unwrap();
    let clone = dir.join("full-checkout-abc");
    std::fs::create_dir_all(&clone).unwrap();
    git(&clone, &["init", "-q"]);
    paddock_env::test_fixture::mark(&clone).unwrap();
    Fx { _d: d, dt, wt, dir }
}

/// Removes a folder or file of the test through the one guarded delete.
fn rm(path: &Path) {
    crate::safe_remove::remove_under(path.parent().unwrap(), path, None).unwrap();
}

/// [`judge`] for a path the test names (checked below `tt` first, as every caller does).
fn judge_at(dt: &Path, dir: &Path, facts: &Facts) -> Result<Orphan, String> {
    let checked = CheckedPath::below(&container(dt), dir).map_err(|e| e.to_string())?;
    judge(dt, &checked, facts)
}

/// [`remove`] for a path the test names.
fn remove_at(dt: &Path, dir: &Path, facts: &mut Fresh) -> Result<Removal, String> {
    match CheckedPath::below(&container(dt), dir) {
        Ok(c) => remove(dt, &c, facts),
        Err(CheckError::NotThere) => Ok(Removal::AlreadyGone),
        Err(e) => Err(e.to_string()),
    }
}

fn now() -> u64 {
    crate::worktree::note::now_secs()
}

/// Facts at which nothing is recent, nothing is listed and no process is anywhere.
fn facts() -> Facts {
    Facts {
        listed: Ok(Listed::default()),
        folders: Ok(Vec::new()),
        open: Ok(Vec::new()),
        now: now() + 3 * RECENT_SECS,
    }
}

fn kept(f: &Fx, facts: &Facts, needle: &str) {
    let why = judge_at(&f.dt, &f.dir, facts).expect_err("it must be kept");
    assert!(why.contains(needle), "{why}");
    assert!(f.dir.exists());
}

fn git(dir: &Path, args: &[&str]) {
    let out = crate::worktree::git::git_at(dir).text(args);
    assert!(out.is_ok(), "{args:?}: {:?}", out.err());
}

/// An unmarked repository in `dir` with one commit by `author`.
fn repo_by(dir: &Path, author: &str) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q"]);
    let name = format!("user.name={author}");
    git(
        dir,
        &[
            "-c",
            &name,
            "-c",
            "user.email=a@b.c",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "x",
        ],
    );
}

#[test]
fn a_folder_that_meets_every_condition_may_go_and_goes_with_its_record_last() {
    let f = fx();
    let o = judge_at(&f.dt, &f.dir, &facts()).unwrap();
    assert_eq!(o.path, f.dir);
    assert_eq!(o.worktree, key(&f.wt));
    let done = remove_at(&f.dt, &f.dir, &mut Fresh::fixed(facts())).unwrap();
    assert!(matches!(done, Removal::Removed(_)));
    assert!(!f.dir.exists());
    assert!(f.dt.join("tt").is_dir(), "only the folder goes, not the container");
}

#[cfg(unix)]
#[test]
fn a_delete_that_stops_halfway_leaves_the_folder_with_its_record_and_judged_again_next_time() {
    use std::os::unix::fs::PermissionsExt;
    let f = fx();
    let stuck = f.dir.join("zz-stuck");
    std::fs::create_dir_all(&stuck).unwrap();
    std::fs::write(stuck.join("file"), "x").unwrap();
    std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o555)).unwrap();
    let r = remove_at(&f.dt, &f.dir, &mut Fresh::fixed(facts()));
    std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o755)).unwrap();
    if r.is_ok() {
        return; // running with rights that ignore the mode: nothing to show
    }
    assert!(f.dir.join(record::FILE).exists(), "the record goes last: {r:?}");
    assert!(!f.dir.join("full-checkout-abc").exists() || f.dir.join("zz-stuck").exists());
    assert!(judge_at(&f.dt, &f.dir, &facts()).is_ok(), "next time it is judged again and may go");
    assert!(matches!(
        remove_at(&f.dt, &f.dir, &mut Fresh::fixed(facts())),
        Ok(Removal::Removed(_))
    ));
}

#[test]
fn a_folder_that_is_already_gone_is_not_counted_as_removed() {
    let f = fx();
    rm(&f.dir);
    assert_eq!(remove_at(&f.dt, &f.dir, &mut Fresh::fixed(facts())), Ok(Removal::AlreadyGone));
}

#[test]
fn no_record_another_owner_no_link_or_a_broken_record_keeps_the_folder() {
    let f = fx();
    let rec = f.dir.join(record::FILE);
    let good = std::fs::read_to_string(&rec).unwrap();
    std::fs::remove_file(&rec).unwrap();
    kept(&f, &facts(), "no owner record");
    std::fs::write(&rec, "not toml [").unwrap();
    kept(&f, &facts(), "unreadable");
    std::fs::write(&rec, good.replace(TEST_TMP_OWNER, "implementer:x")).unwrap();
    kept(&f, &facts(), "not a test temp folder");
    std::fs::write(&rec, good.replace("kind = \"build\"", "kind = \"scratch\"")).unwrap();
    kept(&f, &facts(), "not a test temp folder");
    let link_line = good.lines().find(|l| l.starts_with("link = ")).unwrap().to_string();
    std::fs::write(&rec, good.replace(&link_line, "link = \"\"")).unwrap();
    kept(&f, &facts(), "names no worktree");
    std::fs::write(&rec, good.replace(&link_line, "link = \"relative/alpha\"")).unwrap();
    kept(&f, &facts(), "not an absolute path");
    std::fs::write(&rec, &good).unwrap();
    assert!(judge_at(&f.dt, &f.dir, &facts()).is_ok(), "the control: the good record passes");
}

#[test]
fn a_name_that_is_not_the_hash_of_the_recorded_worktree_keeps_the_folder() {
    let f = fx();
    let other = f.dt.join("tt").join("deadbeef");
    std::fs::rename(&f.dir, &other).unwrap();
    assert!(judge_at(&f.dt, &other, &facts()).unwrap_err().contains("does not match"));
    let odd = f.dt.join("tt").join("not-a-hash");
    std::fs::rename(&other, &odd).unwrap();
    assert!(judge_at(&f.dt, &odd, &facts()).unwrap_err().contains("8 hex digits"));
}

#[test]
fn a_worktree_that_still_exists_on_disk_or_in_git_s_list_keeps_the_folder() {
    let f = fx();
    std::fs::create_dir_all(&f.wt).unwrap();
    kept(&f, &facts(), "still exists");
    rm(&f.wt);
    let mut listed = Listed::default();
    listed.keys.insert(key(&f.wt));
    kept(
        &f,
        &Facts {
            listed: Ok(listed),
            ..facts()
        },
        "git still lists",
    );
    assert!(judge_at(&f.dt, &f.dir, &facts()).is_ok());
}

#[test]
fn a_worktree_git_lists_at_or_below_the_folder_keeps_it() {
    let f = fx();
    let mut listed = Listed::default();
    listed.keys.insert(key(&f.dir.join("full-checkout-abc")));
    let why = judge_at(
        &f.dt,
        &f.dir,
        &Facts {
            listed: Ok(listed),
            ..facts()
        },
    )
    .unwrap_err();
    assert!(why.contains("lists a worktree at or below"), "{why}");
    // The folder's own sibling is not below it.
    let mut other = Listed::default();
    other.keys.insert(key(&f.dt.join("tt").join("deadbeef").join("w")));
    assert!(
        judge_at(
            &f.dt,
            &f.dir,
            &Facts {
                listed: Ok(other),
                ..facts()
            }
        )
        .is_ok()
    );
}

#[test]
fn a_repository_inside_that_is_not_a_fixture_is_named_and_kept_unless_every_commit_is_a_test_identity_s() {
    let f = fx();
    let real = f.dir.join("real-work");
    repo_by(&real, "decryp7");
    let why = judge_at(&f.dt, &f.dir, &facts()).unwrap_err();
    assert!(why.contains(real.to_str().unwrap()) && why.contains("decryp7"), "{why}");
    rm(&real);
    repo_by(&real, "t");
    assert!(
        judge_at(&f.dt, &f.dir, &facts()).is_ok(),
        "an unmarked repository of a test identity goes"
    );
    rm(&real);
    // A repository with no commit at all has no work in it.
    std::fs::create_dir_all(&real).unwrap();
    git(&real, &["init", "-q"]);
    assert!(judge_at(&f.dt, &f.dir, &facts()).is_ok());
    // A bare repository is looked at too.
    let bare = f.dir.join("origin.git");
    std::fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "-q", "--bare"]);
    assert!(judge_at(&f.dt, &f.dir, &facts()).is_ok());
    // A repository that cannot be read keeps the folder.
    std::fs::write(real.join(".git").join("HEAD"), "garbage").unwrap();
    assert!(judge_at(&f.dt, &f.dir, &facts()).unwrap_err().contains("cannot be read"));
}

#[test]
fn a_folder_used_in_the_last_two_days_is_kept() {
    let f = fx();
    let recent = Facts { now: now(), ..facts() };
    kept(&f, &recent, "used in the last 48 hours");
    let just_inside = Facts {
        now: now() + RECENT_SECS - 120,
        ..facts()
    };
    kept(&f, &just_inside, "used in the last 48 hours");
    assert!(
        judge_at(
            &f.dt,
            &f.dir,
            &Facts {
                now: now() + RECENT_SECS + 120,
                ..facts()
            }
        )
        .is_ok()
    );
}

#[test]
fn a_list_or_a_process_scan_that_cannot_be_read_keeps_the_folder() {
    let f = fx();
    kept(
        &f,
        &Facts {
            listed: Err("no git".into()),
            ..facts()
        },
        "worktree list cannot be read",
    );
    kept(
        &f,
        &Facts {
            folders: Err("no lsof".into()),
            ..facts()
        },
        "process list cannot be read",
    );
    kept(
        &f,
        &Facts {
            open: Err("no lsof".into()),
            ..facts()
        },
        "open files cannot be read",
    );
}

#[test]
fn a_process_inside_keeps_the_folder() {
    let f = fx();
    kept(
        &f,
        &Facts {
            folders: Ok(vec![f.dir.join("full-checkout-abc")]),
            ..facts()
        },
        "a process",
    );
    kept(
        &f,
        &Facts {
            open: Ok(vec![f.dir.join("full-checkout-abc").join("untracked.txt")]),
            ..facts()
        },
        "a process",
    );
    let sibling = Facts {
        folders: Ok(vec![f.dt.join("tt").join("other")]),
        ..facts()
    };
    assert!(judge_at(&f.dt, &f.dir, &sibling).is_ok(), "a process elsewhere does not keep it");
}

#[cfg(unix)]
#[test]
fn a_worktree_on_another_disk_than_dev_targets_may_be_an_unmounted_disk_and_is_kept() {
    let f = fx();
    // Its parent folders are missing but the nearest one that exists is on the dev-targets disk: gone, so it may go.
    rm(&f.dt.join("wt"));
    let r = judge_at(&f.dt, &f.dir, &facts());
    assert!(r.is_ok(), "{r:?}");
    let rec = f.dir.join(record::FILE);
    let good = std::fs::read_to_string(&rec).unwrap();
    let link_line = good.lines().find(|l| l.starts_with("link = ")).unwrap().to_string();
    let elsewhere = Path::new("/dev/not-a-disk/wt/alpha");
    std::fs::write(&rec, good.replace(&link_line, &format!("link = \"{}\"", elsewhere.display()))).unwrap();
    let renamed = f.dt.join("tt").join(worktree_key(elsewhere).rsplit('-').next().unwrap());
    std::fs::rename(&f.dir, &renamed).unwrap();
    let why = judge_at(&f.dt, &renamed, &facts()).unwrap_err();
    assert!(why.contains("not mounted"), "{why}");
}

#[test]
fn a_worktree_path_that_cannot_be_read_is_not_gone() {
    let f = fx();
    // A path below a regular file is "not a directory", which is not "no such file".
    let file = f.dt.join("a-file");
    std::fs::write(&file, "x").unwrap();
    let below = file.join("alpha");
    let rec = f.dir.join(record::FILE);
    let good = std::fs::read_to_string(&rec).unwrap();
    let link_line = good.lines().find(|l| l.starts_with("link = ")).unwrap().to_string();
    std::fs::write(&rec, good.replace(&link_line, &format!("link = \"{}\"", below.display()))).unwrap();
    let renamed = f.dt.join("tt").join(worktree_key(&below).rsplit('-').next().unwrap());
    std::fs::rename(&f.dir, &renamed).unwrap();
    let why = judge_at(&f.dt, &renamed, &facts()).unwrap_err();
    assert!(why.contains("cannot be read"), "{why}");
}

#[test]
fn a_repository_that_is_gone_is_recorded_and_keeps_the_worktrees_below_its_missing_folder() {
    let d = tempfile::tempdir().unwrap();
    let dt = paddock_env::winpath::real(d.path()).unwrap();
    assert!(listed_of(&[]).is_err());
    let gone = dt.join("old-disk").join("paddock").join(".git");
    assert!(listed_of(std::slice::from_ref(&gone)).unwrap_err().contains("no repository"));
    // The missing top is the first folder that is not there.
    assert_eq!(missing_top(&gone), dt.join("old-disk"));
    // A worktree below it is kept even though no list names it.
    let f = fx();
    let listed = Listed {
        missing: vec![f.dt.join("wt")],
        ..Listed::default()
    };
    let why = judge_at(
        &f.dt,
        &f.dir,
        &Facts {
            listed: Ok(listed),
            ..facts()
        },
    )
    .unwrap_err();
    assert!(why.contains("could have owned it"), "{why}");
}

#[test]
fn a_repository_path_that_cannot_be_looked_at_makes_the_list_unreadable() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("a-file");
    std::fs::write(&file, "x").unwrap();
    let err = listed_of(&[file.join("below")]).unwrap_err();
    assert!(err.contains("cannot be looked at"), "{err}");
}

#[test]
fn a_folder_that_is_not_directly_under_tt_or_a_file_keeps_the_folder() {
    let f = fx();
    assert!(
        judge_at(&f.dt, &f.dir.join("full-checkout-abc"), &facts())
            .unwrap_err()
            .contains("directly under")
    );
    let elsewhere = f.dt.join("wt").join("x");
    std::fs::create_dir_all(&elsewhere).unwrap();
    assert!(judge_at(&f.dt, &elsewhere, &facts()).unwrap_err().contains("strictly under"));
    let file = f.dt.join("tt").join("0badf00d");
    std::fs::write(&file, "x").unwrap();
    assert!(judge_at(&f.dt, &file, &facts()).unwrap_err().contains("not a folder"));
}

#[cfg(unix)]
#[test]
fn a_link_is_kept_and_nothing_behind_a_link_is_removed() {
    let f = fx();
    let outside = f.dt.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("precious"), "x").unwrap();
    let link = f.dt.join("tt").join("0badf00d");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    assert!(judge_at(&f.dt, &link, &facts()).unwrap_err().contains("link"));
    std::os::unix::fs::symlink(&outside, f.dir.join("inner-link")).unwrap();
    remove_at(&f.dt, &f.dir, &mut Fresh::fixed(facts())).unwrap();
    assert!(!f.dir.exists());
    assert!(outside.join("precious").exists(), "the target of a link inside was followed");
    let g = fx();
    let real_tt = g.dt.join("real-tt");
    std::fs::rename(g.dt.join("tt"), &real_tt).unwrap();
    std::os::unix::fs::symlink(&real_tt, g.dt.join("tt")).unwrap();
    assert!(judge_at(&g.dt, &g.dir, &facts()).unwrap_err().contains("link"));
    assert!(real_tt.join(g.dir.file_name().unwrap()).exists());
}

#[test]
fn a_scan_lists_what_may_go_with_its_size_and_what_stays_with_its_reason() {
    let f = fx();
    let live = f.dt.join("wt").join("beta");
    std::fs::create_dir_all(&live).unwrap();
    let kept_dir = test_tmp_folder(&f.dt, &live);
    record_owner(&kept_dir, TEST_TMP_OWNER, &live).unwrap();
    let found = scan(&f.dt, &facts());
    assert_eq!(found.orphans.len(), 1, "{found:?}");
    assert_eq!(found.orphans[0].0.path, f.dir);
    assert!(found.bytes() > 0);
    assert_eq!(found.kept.len(), 1, "{found:?}");
    assert_eq!(found.kept[0].0, kept_dir);
    assert!(found.kept[0].1.contains("still exists"), "{found:?}");
    assert!(f.dir.exists() && kept_dir.exists(), "a scan removes nothing");
    assert_eq!(scan(&f.dt.join("nowhere"), &facts()), Found::default());
}

#[test]
fn facts_are_read_again_before_a_delete_when_they_are_old_and_a_process_that_came_meanwhile_keeps_the_folder() {
    let f = fx();
    let g_wt = f.dt.join("wt").join("beta");
    let g_dir = test_tmp_folder(&f.dt, &g_wt);
    record_owner(&g_dir, TEST_TMP_OWNER, &g_wt).unwrap();
    let reads = Rc::new(Cell::new(0));
    let busy_dir = g_dir.clone();
    let counter = Rc::clone(&reads);
    // The first read finds nobody; every later one finds a process in the second folder.
    let mut fresh = Fresh::with(Duration::ZERO, move || {
        counter.set(counter.get() + 1);
        Facts {
            folders: Ok(if counter.get() > 1 { vec![busy_dir.clone()] } else { Vec::new() }),
            ..facts()
        }
    });
    assert!(matches!(remove_at(&f.dt, &f.dir, &mut fresh), Ok(Removal::Removed(_))));
    let why = remove_at(&f.dt, &g_dir, &mut fresh).unwrap_err();
    assert!(why.contains("a process"), "{why}");
    assert!(g_dir.exists());
    assert_eq!(
        reads.get(),
        3,
        "two reads for the first delete (before the walk, and after it), one for the second"
    );
    // Facts that are young are not read again, so a batch pays for one read.
    let again = Rc::new(Cell::new(0));
    let c2 = Rc::clone(&again);
    let mut young = Fresh::with(Duration::from_secs(3600), move || {
        c2.set(c2.get() + 1);
        facts()
    });
    let _ = young.get();
    let _ = young.get();
    assert_eq!(again.get(), 1);
}

#[test]
fn the_rule_is_off_for_a_drop_and_a_plan_lists_while_a_call_that_applies_removes() {
    // Turning the rule on for a drop is one reviewed change of the constant (decision of 2026-12-20); this test names that. While it
    // is off `worktree drop` does not call the rule at all (`worktree/ops.rs`), and says "left for --only orphan-test-temp".
    const { assert!(!ACTIVE) };
    let f = fx();
    let mut fresh = Fresh::fixed(facts());
    let plan = crate::kept_folders::evict_test_tmp(&f.dt, &f.wt, &mut fresh, false);
    assert_eq!(plan.removed.len(), 1, "{plan:?}");
    assert!(f.dir.exists());
    let on = crate::kept_folders::evict_test_tmp(&f.dt, &f.wt, &mut fresh, true);
    assert_eq!(on.removed.len(), 1, "{on:?}");
    assert!(!f.dir.exists());
    let g = fx();
    std::fs::create_dir_all(&g.wt).unwrap();
    let live = crate::kept_folders::evict_test_tmp(&g.dt, &g.wt, &mut Fresh::fixed(facts()), true);
    assert!(live.removed.is_empty() && g.dir.exists(), "{live:?}");
}

#[test]
fn the_scheduled_clean_and_a_plain_clean_never_ask_for_the_rule() {
    use clap::Parser;
    #[derive(Parser)]
    struct W {
        #[command(flatten)]
        a: crate::disk::clean::CleanArgs,
    }
    let w = W::try_parse_from(["x", "--apply", "--scheduled"]).unwrap();
    assert!(w.a.only.is_none() && w.a.list.is_none());
    let src = include_str!("../../disk/self_clean.rs");
    let spawn = src.lines().find(|l| l.contains(r#".args(["disk", "clean""#)).unwrap();
    assert!(!spawn.contains("only") && !spawn.contains("orphan"), "{spawn}");
    // `--list` and `--write-list` mean nothing without `--only`, and a list is never written by an applying run.
    assert!(W::try_parse_from(["x", "--list", "f"]).is_err());
    assert!(W::try_parse_from(["x", "--only", "orphan-test-temp", "--apply", "--write-list", "f"]).is_err());
}

#[test]
fn a_process_that_comes_during_the_walk_is_seen_by_the_read_after_it() {
    let f = fx();
    let reads = Rc::new(Cell::new(0));
    let counter = Rc::clone(&reads);
    let busy = f.dir.clone();
    // The first read (before the walk) finds nobody; the second (after it, right before the delete) finds a process inside.
    let mut fresh = Fresh::with(Duration::ZERO, move || {
        counter.set(counter.get() + 1);
        Facts {
            folders: Ok(if counter.get() > 1 { vec![busy.clone()] } else { Vec::new() }),
            ..facts()
        }
    });
    let why = remove_at(&f.dt, &f.dir, &mut fresh).unwrap_err();
    assert!(why.contains("a process"), "{why}");
    assert!(f.dir.exists());
}

#[test]
fn a_missing_repository_keeps_every_folder_whose_worktree_is_not_under_a_repository_that_was_read() {
    let f = fx();
    let mut listed = Listed {
        missing: vec![f.dt.join("old-disk")],
        ..Listed::default()
    };
    // Nothing read the folder `wt` sits in: kept, though the worktree is gone and on this disk.
    let why = judge_at(
        &f.dt,
        &f.dir,
        &Facts {
            listed: Ok(listed.clone()),
            ..facts()
        },
    )
    .unwrap_err();
    assert!(why.contains("not under a repository that was read"), "{why}");
    // A repository that was read has worktrees in that folder: the same folder may go.
    listed.roots.push(f.dt.join("wt"));
    assert!(
        judge_at(
            &f.dt,
            &f.dir,
            &Facts {
                listed: Ok(listed),
                ..facts()
            }
        )
        .is_ok()
    );
    // With no repository missing, nothing more is asked.
    assert!(judge_at(&f.dt, &f.dir, &facts()).is_ok());
}

#[test]
fn a_checked_path_is_exact_below_its_root_and_has_no_link_on_the_way() {
    let f = fx();
    let tt = container(&f.dt);
    let name = f.dir.file_name().unwrap().to_string_lossy().to_string();
    let ok = CheckedPath::below(&tt, &f.dir).unwrap();
    assert_eq!(ok.as_path(), f.dir);
    for bad in [
        format!("{}/", f.dir.display()),
        format!("{}/.", f.dir.display()),
        format!("{}//{name}", tt.display()),
        format!("{}/./{name}", tt.display()),
        format!("{}/{name}/../{name}", tt.display()),
        name.clone(),
    ] {
        assert!(
            matches!(CheckedPath::below(&tt, Path::new(&bad)), Err(CheckError::Refused(_))),
            "{bad}"
        );
    }
    assert!(
        matches!(CheckedPath::below(&tt, &tt), Err(CheckError::Refused(_))),
        "the root itself"
    );
    assert!(
        matches!(CheckedPath::below(&tt, &f.dt.join("wt")), Err(CheckError::Refused(_))),
        "not below the root"
    );
    assert_eq!(CheckedPath::below(&tt, &tt.join("0badf00d")), Err(CheckError::NotThere));
    #[cfg(unix)]
    {
        let outside = f.dt.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let link = tt.join("0badf00d");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert!(
            matches!(CheckedPath::below(&tt, &link), Err(CheckError::Refused(_))),
            "a link as the last part"
        );
        let with_slash = format!("{}/", link.display());
        assert!(matches!(
            CheckedPath::below(&tt, Path::new(&with_slash)),
            Err(CheckError::Refused(_))
        ));
        // A link in the middle.
        std::fs::create_dir_all(outside.join("deep")).unwrap();
        let via = tt.join("via");
        std::os::unix::fs::symlink(&outside, &via).unwrap();
        assert!(matches!(CheckedPath::below(&tt, &via.join("deep")), Err(CheckError::Refused(_))));
        // A root that is a link.
        let root_link = f.dt.join("tt-link");
        std::os::unix::fs::symlink(&tt, &root_link).unwrap();
        assert!(matches!(
            CheckedPath::below(&root_link, &root_link.join(&name)),
            Err(CheckError::Refused(_))
        ));
    }
}

#[test]
fn a_folder_whose_last_use_is_recent_is_kept_before_the_walk() {
    // The record's last use is read before the walk: a folder with an unreadable entry but a fresh record says "used", not "cannot be read".
    let f = fx();
    let why = judge_at(&f.dt, &f.dir, &Facts { now: now(), ..facts() }).unwrap_err();
    assert!(
        why.contains("used in the last 48 hours") || why.contains("was used in the last 48 hours"),
        "{why}"
    );
}

#[test]
fn a_repository_with_unsaved_files_keeps_the_folder_and_the_reason_names_it_and_counts_the_files() {
    let f = fx();
    let clone = f.dir.join("full-checkout-abc");
    std::fs::write(clone.join("untracked.txt"), "x").unwrap();
    std::fs::write(clone.join("second.txt"), "x").unwrap();
    let why = judge_at(&f.dt, &f.dir, &facts()).unwrap_err();
    assert!(
        why.contains(clone.to_str().unwrap()) && why.contains("no commit and 2 changed or untracked"),
        "{why}"
    );
    // With a commit, a changed tracked file and a staged one count as unsaved work too.
    git(
        &clone,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=a@b.c",
            "-c",
            "commit.gpgsign=false",
            "add",
            "-A",
        ],
    );
    let staged = judge_at(&f.dt, &f.dir, &facts()).unwrap_err();
    assert!(staged.contains("no commit and 2"), "{staged}");
    git(
        &clone,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=a@b.c",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "x",
        ],
    );
    assert!(
        judge_at(&f.dt, &f.dir, &facts()).is_ok(),
        "committed by a test identity and clean: it may go"
    );
    std::fs::write(clone.join("untracked.txt"), "changed").unwrap();
    let changed = judge_at(&f.dt, &f.dir, &facts()).unwrap_err();
    assert!(changed.contains("unsaved work: 1 changed"), "{changed}");
}

#[test]
fn a_marked_fixture_with_a_commit_by_a_real_person_keeps_the_folder() {
    let f = fx();
    let clone = f.dir.join("full-checkout-abc");
    git(
        &clone,
        &[
            "-c",
            "user.name=decryp7",
            "-c",
            "user.email=a@b.c",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "x",
        ],
    );
    let why = judge_at(&f.dt, &f.dir, &facts()).unwrap_err();
    assert!(why.contains("marked as a test fixture but has commits by decryp7"), "{why}");
}

#[test]
fn safe_remove_s_own_check_refuses_a_path_that_is_not_in_its_exact_form() {
    let f = fx();
    let slash = format!("{}/", f.dir.display());
    let why = crate::safe_remove::check_with(Path::new(&slash), std::slice::from_ref(&f.dt), Ok(Vec::new())).unwrap_err();
    assert!(why.contains("exact form"), "{why}");
}

#[cfg(unix)]
#[test]
fn a_folder_swapped_for_a_link_after_it_was_checked_is_refused_at_the_delete() {
    let f = fx();
    let checked = CheckedPath::below(&container(&f.dt), &f.dir).unwrap();
    let aside = f.dt.join("aside");
    std::fs::rename(&f.dir, &aside).unwrap();
    std::os::unix::fs::symlink(&aside, &f.dir).unwrap();
    let r = remove(&f.dt, &checked, &mut Fresh::fixed(facts()));
    assert!(r.is_err(), "{r:?}");
    assert!(
        aside.join(record::FILE).exists() && aside.join("full-checkout-abc").exists(),
        "something behind the link was removed"
    );
}
