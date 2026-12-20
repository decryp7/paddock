//! The rule for a gone worktree's test temp folder: each condition alone keeps the folder, and the folder goes when all hold.
use super::*;
use crate::kept_folders::{TEST_TMP_OWNER, record_owner, test_tmp_folder};

struct Fx {
    _d: tempfile::TempDir,
    dt: PathBuf,
    /// The worktree that is gone (its parent folder exists).
    wt: PathBuf,
    dir: PathBuf,
}

fn fx() -> Fx {
    let d = tempfile::tempdir().unwrap();
    let dt = paddock_env::winpath::real(d.path()).unwrap();
    std::fs::create_dir_all(dt.join("wt")).unwrap();
    let wt = dt.join("wt").join("alpha");
    let dir = test_tmp_folder(&dt, &wt);
    record_owner(&dir, TEST_TMP_OWNER, &wt).unwrap();
    // A test repository with uncommitted files inside, which is what `safe_remove` takes for real work.
    let clone = dir.join("full-checkout-abc");
    std::fs::create_dir_all(clone.join(".git")).unwrap();
    std::fs::write(clone.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(clone.join("untracked.txt"), "x").unwrap();
    Fx { _d: d, dt, wt, dir }
}

fn facts() -> Facts {
    Facts {
        listed: Ok(HashSet::new()),
        folders: Ok(Vec::new()),
        open: Ok(Vec::new()),
    }
}

fn kept(f: &Fx, facts: &Facts, needle: &str) {
    let why = judge(&f.dt, &f.dir, facts).expect_err("it must be kept");
    assert!(why.contains(needle), "{why}");
    assert!(f.dir.exists());
}

#[test]
fn a_folder_that_meets_every_condition_may_go_even_with_a_test_repository_inside() {
    let f = fx();
    let o = judge(&f.dt, &f.dir, &facts()).unwrap();
    assert_eq!(o.path, f.dir);
    assert_eq!(o.worktree, key(&f.wt));
    let done = remove(&f.dt, &f.dir, &facts()).unwrap();
    assert_eq!(done.path, f.dir);
    assert!(!f.dir.exists());
    assert!(f.dt.join("tt").is_dir(), "only the folder goes, not the container");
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
    assert!(judge(&f.dt, &f.dir, &facts()).is_ok(), "the control: the good record passes");
}

#[test]
fn a_name_that_is_not_the_hash_of_the_recorded_worktree_keeps_the_folder() {
    let f = fx();
    let other = f.dt.join("tt").join("deadbeef");
    std::fs::rename(&f.dir, &other).unwrap();
    let why = judge(&f.dt, &other, &facts()).unwrap_err();
    assert!(why.contains("does not match"), "{why}");
    let odd = f.dt.join("tt").join("not-a-hash");
    std::fs::rename(&other, &odd).unwrap();
    assert!(judge(&f.dt, &odd, &facts()).unwrap_err().contains("8 hex digits"));
}

#[test]
fn a_worktree_that_still_exists_on_disk_or_in_git_s_list_keeps_the_folder() {
    let f = fx();
    std::fs::create_dir_all(&f.wt).unwrap();
    kept(&f, &facts(), "still exists");
    std::fs::remove_dir_all(&f.wt).unwrap();
    let listed = Facts {
        listed: Ok(HashSet::from([key(&f.wt)])),
        ..facts()
    };
    kept(&f, &listed, "git still lists");
    assert!(judge(&f.dt, &f.dir, &facts()).is_ok());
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
    let cwd = Facts {
        folders: Ok(vec![f.dir.join("full-checkout-abc")]),
        ..facts()
    };
    kept(&f, &cwd, "a process");
    let file = Facts {
        open: Ok(vec![f.dir.join("full-checkout-abc").join("untracked.txt")]),
        ..facts()
    };
    kept(&f, &file, "a process");
    let sibling = Facts {
        folders: Ok(vec![f.dt.join("tt").join("other")]),
        ..facts()
    };
    assert!(judge(&f.dt, &f.dir, &sibling).is_ok(), "a process elsewhere does not keep it");
}

#[test]
fn a_worktree_on_another_disk_than_dev_targets_may_be_an_unmounted_disk_and_is_kept() {
    let f = fx();
    // Its parent folders are missing but the nearest one that exists is on the dev-targets disk: gone, so it may go.
    std::fs::remove_dir_all(f.dt.join("wt")).unwrap();
    let r = judge(&f.dt, &f.dir, &facts());
    assert!(r.is_ok(), "{r:?}");
    // A link below a root-level folder that is not on that disk (the temp folder of another volume, or `/Volumes/<gone disk>`).
    let rec = f.dir.join(record::FILE);
    let good = std::fs::read_to_string(&rec).unwrap();
    let link_line = good.lines().find(|l| l.starts_with("link = ")).unwrap().to_string();
    let elsewhere = Path::new("/dev/not-a-disk/wt/alpha");
    std::fs::write(&rec, good.replace(&link_line, &format!("link = \"{}\"", elsewhere.display()))).unwrap();
    let renamed = f.dt.join("tt").join(worktree_key(elsewhere).rsplit('-').next().unwrap());
    std::fs::rename(&f.dir, &renamed).unwrap();
    let why = judge(&f.dt, &renamed, &facts()).unwrap_err();
    assert!(why.contains("not mounted"), "{why}");
}

#[test]
fn a_repository_folder_that_is_gone_is_skipped_and_none_readable_is_an_unreadable_list() {
    let d = tempfile::tempdir().unwrap();
    assert!(listed_of(&[]).is_err());
    assert!(listed_of(&[d.path().join("gone/.git")]).unwrap_err().contains("no repository"));
}

#[test]
fn a_folder_that_is_not_directly_under_tt_or_a_file_keeps_the_folder() {
    let f = fx();
    let nested = f.dir.join("full-checkout-abc");
    assert!(judge(&f.dt, &nested, &facts()).unwrap_err().contains("directly under"));
    let elsewhere = f.dt.join("wt").join("x");
    std::fs::create_dir_all(&elsewhere).unwrap();
    assert!(judge(&f.dt, &elsewhere, &facts()).unwrap_err().contains("directly under"));
    let file = f.dt.join("tt").join("0badf00d");
    std::fs::write(&file, "x").unwrap();
    assert!(judge(&f.dt, &file, &facts()).unwrap_err().contains("not a folder"));
}

#[cfg(unix)]
#[test]
fn a_link_is_kept_and_nothing_behind_a_link_is_removed() {
    let f = fx();
    let outside = f.dt.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("precious"), "x").unwrap();
    // A link to a folder as the entry itself.
    let link = f.dt.join("tt").join("0badf00d");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    assert!(judge(&f.dt, &link, &facts()).unwrap_err().contains("link"));
    // A link inside the folder is removed as a link; what it points to stays.
    std::os::unix::fs::symlink(&outside, f.dir.join("inner-link")).unwrap();
    remove(&f.dt, &f.dir, &facts()).unwrap();
    assert!(!f.dir.exists());
    assert!(outside.join("precious").exists(), "the target of a link inside was followed");
    // A `tt` folder that is itself a link.
    let g = fx();
    let real_tt = g.dt.join("real-tt");
    std::fs::rename(g.dt.join("tt"), &real_tt).unwrap();
    std::os::unix::fs::symlink(&real_tt, g.dt.join("tt")).unwrap();
    assert!(judge(&g.dt, &g.dir, &facts()).unwrap_err().contains("link"));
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
fn the_rule_is_off_until_the_user_has_seen_the_list_and_a_drop_then_only_reports() {
    // Turning the rule on is one reviewed change of the constant (decision of 2026-12-20); this test names that.
    const { assert!(!ACTIVE) };
    let f = fx();
    let ev = crate::kept_folders::evict_test_tmp(&f.dt, &f.wt, &facts(), true, ACTIVE);
    assert!(ev.removed.is_empty() && f.dir.exists(), "{ev:?}");
    assert!(ev.kept[0].1.contains("not active"), "{ev:?}");
    let plan = crate::kept_folders::evict_test_tmp(&f.dt, &f.wt, &facts(), false, ACTIVE);
    assert_eq!(plan.removed.len(), 1, "{plan:?}");
    assert!(f.dir.exists());
    // Turned on, the same call removes the folder; a live worktree's folder still stays.
    let on = crate::kept_folders::evict_test_tmp(&f.dt, &f.wt, &facts(), true, true);
    assert_eq!(on.removed.len(), 1, "{on:?}");
    assert!(!f.dir.exists());
    let g = fx();
    std::fs::create_dir_all(&g.wt).unwrap();
    let live = crate::kept_folders::evict_test_tmp(&g.dt, &g.wt, &facts(), true, true);
    assert!(live.removed.is_empty() && g.dir.exists(), "{live:?}");
}

#[test]
fn the_scheduled_clean_never_asks_for_the_rule() {
    use clap::Parser;
    #[derive(Parser)]
    struct W {
        #[command(flatten)]
        a: crate::disk::clean::CleanArgs,
    }
    let w = W::try_parse_from(["x", "--apply", "--scheduled"]).unwrap();
    assert!(!w.a.orphan_test_temp);
    let src = include_str!("../../disk/self_clean.rs");
    let spawn = src.lines().find(|l| l.contains(r#".args(["disk", "clean""#)).unwrap();
    assert!(!spawn.contains("orphan"), "{spawn}");
}
