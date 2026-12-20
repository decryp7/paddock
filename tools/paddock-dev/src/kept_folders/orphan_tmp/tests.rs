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

/// A test temp folder of a gone worktree with a marked test repository (with a file git does not know) inside.
fn fx() -> Fx {
    let d = tempfile::tempdir().unwrap();
    let dt = paddock_env::winpath::real(d.path()).unwrap();
    std::fs::create_dir_all(dt.join("wt")).unwrap();
    let wt = dt.join("wt").join("alpha");
    let dir = test_tmp_folder(&dt, &wt);
    record_owner(&dir, TEST_TMP_OWNER, &wt).unwrap();
    let clone = dir.join("full-checkout-abc");
    std::fs::create_dir_all(clone.join(".git")).unwrap();
    paddock_env::test_fixture::mark(&clone).unwrap();
    std::fs::write(clone.join("untracked.txt"), "x").unwrap();
    Fx { _d: d, dt, wt, dir }
}

/// Removes a folder or file of the test through the one guarded delete.
fn rm(path: &Path) {
    crate::safe_remove::remove_under(path.parent().unwrap(), path, None).unwrap();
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
    let why = judge(&f.dt, &f.dir, facts).expect_err("it must be kept");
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
    let o = judge(&f.dt, &f.dir, &facts()).unwrap();
    assert_eq!(o.path, f.dir);
    assert_eq!(o.worktree, key(&f.wt));
    let done = remove(&f.dt, &f.dir, &mut Fresh::fixed(facts())).unwrap();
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
    let r = remove(&f.dt, &f.dir, &mut Fresh::fixed(facts()));
    std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o755)).unwrap();
    if r.is_ok() {
        return; // running with rights that ignore the mode: nothing to show
    }
    assert!(f.dir.join(record::FILE).exists(), "the record goes last: {r:?}");
    assert!(!f.dir.join("full-checkout-abc").exists() || f.dir.join("zz-stuck").exists());
    assert!(judge(&f.dt, &f.dir, &facts()).is_ok(), "next time it is judged again and may go");
    assert!(matches!(remove(&f.dt, &f.dir, &mut Fresh::fixed(facts())), Ok(Removal::Removed(_))));
}

#[test]
fn a_folder_that_is_already_gone_is_not_counted_as_removed() {
    let f = fx();
    rm(&f.dir);
    assert_eq!(remove(&f.dt, &f.dir, &mut Fresh::fixed(facts())), Ok(Removal::AlreadyGone));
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
    assert!(judge(&f.dt, &other, &facts()).unwrap_err().contains("does not match"));
    let odd = f.dt.join("tt").join("not-a-hash");
    std::fs::rename(&other, &odd).unwrap();
    assert!(judge(&f.dt, &odd, &facts()).unwrap_err().contains("8 hex digits"));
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
    assert!(judge(&f.dt, &f.dir, &facts()).is_ok());
}

#[test]
fn a_worktree_git_lists_at_or_below_the_folder_keeps_it() {
    let f = fx();
    let mut listed = Listed::default();
    listed.keys.insert(key(&f.dir.join("full-checkout-abc")));
    let why = judge(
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
        judge(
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
    let why = judge(&f.dt, &f.dir, &facts()).unwrap_err();
    assert!(why.contains(real.to_str().unwrap()) && why.contains("decryp7"), "{why}");
    rm(&real);
    repo_by(&real, "t");
    assert!(
        judge(&f.dt, &f.dir, &facts()).is_ok(),
        "an unmarked repository of a test identity goes"
    );
    rm(&real);
    // A repository with no commit at all has no work in it.
    std::fs::create_dir_all(&real).unwrap();
    git(&real, &["init", "-q"]);
    assert!(judge(&f.dt, &f.dir, &facts()).is_ok());
    // A bare repository is looked at too.
    let bare = f.dir.join("origin.git");
    std::fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "-q", "--bare"]);
    assert!(judge(&f.dt, &f.dir, &facts()).is_ok());
    // A repository that cannot be read keeps the folder.
    std::fs::write(real.join(".git").join("HEAD"), "garbage").unwrap();
    assert!(judge(&f.dt, &f.dir, &facts()).unwrap_err().contains("cannot be read"));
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
        judge(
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
    assert!(judge(&f.dt, &f.dir, &sibling).is_ok(), "a process elsewhere does not keep it");
}

#[cfg(unix)]
#[test]
fn a_worktree_on_another_disk_than_dev_targets_may_be_an_unmounted_disk_and_is_kept() {
    let f = fx();
    // Its parent folders are missing but the nearest one that exists is on the dev-targets disk: gone, so it may go.
    rm(&f.dt.join("wt"));
    let r = judge(&f.dt, &f.dir, &facts());
    assert!(r.is_ok(), "{r:?}");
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
    let why = judge(&f.dt, &renamed, &facts()).unwrap_err();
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
    let why = judge(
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
        judge(&f.dt, &f.dir.join("full-checkout-abc"), &facts())
            .unwrap_err()
            .contains("directly under")
    );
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
    let link = f.dt.join("tt").join("0badf00d");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    assert!(judge(&f.dt, &link, &facts()).unwrap_err().contains("link"));
    std::os::unix::fs::symlink(&outside, f.dir.join("inner-link")).unwrap();
    remove(&f.dt, &f.dir, &mut Fresh::fixed(facts())).unwrap();
    assert!(!f.dir.exists());
    assert!(outside.join("precious").exists(), "the target of a link inside was followed");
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
    assert!(matches!(remove(&f.dt, &f.dir, &mut fresh), Ok(Removal::Removed(_))));
    let why = remove(&f.dt, &g_dir, &mut fresh).unwrap_err();
    assert!(why.contains("a process"), "{why}");
    assert!(g_dir.exists());
    assert_eq!(reads.get(), 2, "one read per delete when the facts are always old");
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
fn the_rule_is_off_for_a_drop_and_a_drop_then_only_reports() {
    // Turning the rule on for a drop is one reviewed change of the constant (decision of 2026-12-20); this test names that.
    const { assert!(!ACTIVE) };
    let f = fx();
    let mut fresh = Fresh::fixed(facts());
    let ev = crate::kept_folders::evict_test_tmp(&f.dt, &f.wt, &mut fresh, true, ACTIVE);
    assert!(ev.removed.is_empty() && f.dir.exists(), "{ev:?}");
    assert!(ev.kept[0].1.contains("not active"), "{ev:?}");
    let plan = crate::kept_folders::evict_test_tmp(&f.dt, &f.wt, &mut fresh, false, ACTIVE);
    assert_eq!(plan.removed.len(), 1, "{plan:?}");
    assert!(f.dir.exists());
    let on = crate::kept_folders::evict_test_tmp(&f.dt, &f.wt, &mut fresh, true, true);
    assert_eq!(on.removed.len(), 1, "{on:?}");
    assert!(!f.dir.exists());
    let g = fx();
    std::fs::create_dir_all(&g.wt).unwrap();
    let live = crate::kept_folders::evict_test_tmp(&g.dt, &g.wt, &mut Fresh::fixed(facts()), true, true);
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
