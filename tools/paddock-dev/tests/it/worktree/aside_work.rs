//! Somebody works in what was set aside, moves it, or stops half way: nothing of his goes, and there is a way on.

use super::Fixture;
use super::aside::{as_if, command, disk, dropped, folder, id, only, pushed, s, said};
use super::removal_rules::{age_tree, long_ago};
use paddock_testkit::stand_in::{Actions, Case, Exec};
use serde_json::Value;
use std::path::{Path, PathBuf};

fn at(item: &Value) -> PathBuf {
    PathBuf::from(item["at"].as_str().unwrap())
}

/// Commits a file in a worktree that git no longer lists, or lists elsewhere, too.
fn head(fx: &Fixture, dir: &Path) -> String {
    fx.git(dir, &["rev-parse", "HEAD"])
}

/// Its week is over and nothing was written since: only what somebody did in it keeps it. The commits have no branch and are on no
/// remote; git's entry of the worktree is all that holds them.
#[test]
fn a_set_aside_worktree_somebody_worked_in_is_not_deleted() {
    type Work = fn(&Fixture, &Path);
    let rows: [(&str, Work); 5] = [
        ("a commit", |fx, at| fx.commit_in(at, "new.txt")),
        ("a branch with a commit", |fx, at| {
            fx.git(at, &["switch", "-q", "-c", "mine"]);
            fx.commit_in(at, "new.txt");
        }),
        ("a changed file", |_, at| std::fs::write(at.join("mine.txt"), "changed\n").unwrap()),
        ("a new file", |_, at| std::fs::write(at.join("new.txt"), "new\n").unwrap()),
        ("a lock of his own", |fx, at| {
            fx.git(&fx.primary, &["worktree", "unlock", s(at)]);
            fx.git(&fx.primary, &["worktree", "lock", "--reason", "mine", s(at)]);
        }),
    ];
    for (what, work) in rows {
        let fx = Fixture::new();
        let w = pushed(&fx);
        let item = dropped(&fx, &w);
        work(&fx, &at(&item));
        let worked = (head(&fx, &at(&item)), fx.git(&at(&item), &["status", "--porcelain"]));
        as_if(&item, 8);
        let dry = disk(&fx, &["clean"]);
        assert_eq!(dry.json["finished"], serde_json::json!([]), "{what}: {}", dry.json);
        let got = said(&fx, &["clean", "--apply"]);
        assert!(at(&item).join("mine.txt").is_file(), "{what}: {got}");
        assert!(fx.porcelain().contains(id(&item)), "{what}: {got}");
        assert!(got.contains(id(&item)), "{what}: the clean says that it stays: {got}");
        // It comes back with the work, not at the commit it was set aside with.
        let back = disk(&fx, &["back", id(&item)]);
        assert_eq!(back.code, 0, "{what}: {} {}", back.json, back.err);
        assert_eq!(
            (head(&fx, &w), fx.git(&w, &["status", "--porcelain"])),
            worked,
            "{what}: {}",
            back.json
        );
    }
}

/// The advice was to move it by hand. Then git still lists it where it lay, and that entry holds the new commits.
#[test]
fn a_worktree_that_was_moved_out_by_hand_keeps_gits_entry() {
    let fx = Fixture::new();
    let w = pushed(&fx);
    let item = dropped(&fx, &w);
    let moved = fx.wt.join("moved");
    std::fs::rename(at(&item), &moved).unwrap();
    fx.commit_in(&moved, "new.txt");
    let new = head(&fx, &moved);
    let got = said(&fx, &["clean", "--apply"]);
    assert!(fx.porcelain().contains(id(&item)), "{got}");
    assert_eq!(head(&fx, &moved), new, "{got}");
    assert!(
        got.contains(id(&item)) && got.contains("worktree repair"),
        "it says what to do: {got}"
    );
    fx.git(&fx.primary, &["worktree", "repair", s(&moved)]);
    let back = disk(&fx, &["back", id(&item)]);
    assert_eq!(back.code, 0, "{} {}", back.json, back.err);
    assert_eq!(head(&fx, &moved), new, "{}", back.json);
    assert_eq!(disk(&fx, &["aside"]).json["items"], serde_json::json!([]));
}

/// `disk back` was stopped after git moved the worktree: git lists it at its old place, detached and locked.
#[test]
fn a_way_back_that_stopped_is_finished_by_the_next_one() {
    let fx = Fixture::new();
    let w = pushed(&fx);
    let item = dropped(&fx, &w);
    fx.git(&fx.primary, &["worktree", "move", "--force", "--force", s(&at(&item)), s(&w)]);
    let clean = said(&fx, &["clean", "--apply"]);
    assert!(clean.contains("disk back"), "it says what to do: {clean}");
    let back = disk(&fx, &["back", id(&item)]);
    assert!(back.code == 0 && back.json["branch"] == "w", "{} {}", back.json, back.err);
    assert_eq!(fx.git(&w, &["branch", "--show-current"]), "w");
    assert!(!at(&item).parent().unwrap().exists());
}

/// Git renamed it and then failed, as on a full disk, before it wrote its link or half way: it gets its place back, and git knows it there.
#[test]
fn a_rename_that_git_did_not_finish_is_taken_back() {
    for cut in [false, true] {
        let fx = Fixture::new();
        let w = pushed(&fx);
        let script = "for a; do from=$to; to=$a; done; mv \"$from\" \"$to\"";
        let mut half = Actions::new().runs(&Exec::program("sh").args(["-c", script, "sh"]));
        if cut {
            half = half.writes(&fx.primary.join(".git/worktrees/w/gitdir"), "");
        }
        let half = half.stderr("fatal: no space left on device").exit(128);
        let git = fx.fake_git(
            "half",
            Actions::new(),
            vec![(Case::new().args_text_contains("worktree move"), half)],
        );
        let out = fx.cmd(&fx.primary, &["worktree", "drop", s(&w)]).path_first(&git).output().unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(!out.status.success() && text.contains("no space left"), "{cut}: {text}");
        assert!(w.join("notes.local").is_file(), "{cut}: {text}");
        assert!(
            fx.porcelain().contains(&format!("worktree {}\n", s(&w))),
            "{cut}: {}",
            fx.porcelain()
        );
        assert_eq!(fx.git(&w, &["branch", "--show-current"]), "w", "{cut}");
        assert_eq!(disk(&fx, &["aside"]).json["items"], serde_json::json!([]), "{cut}");
    }
}

/// Letting go of the branch failed, or was stopped: the worktree still has it, and no other one does.
#[test]
fn a_worktree_that_kept_its_branch_comes_back_with_it() {
    for gone in [false, true] {
        let fx = Fixture::new();
        let w = pushed(&fx);
        let tip = head(&fx, &w);
        let item = dropped(&fx, &w);
        fx.git(&at(&item), &["symbolic-ref", "HEAD", "refs/heads/w"]);
        if gone {
            fx.git(&fx.primary, &["update-ref", "-d", "refs/heads/w"]);
        }
        let back = disk(&fx, &["back", id(&item)]);
        assert!(back.code == 0 && back.json["branch"] == "w", "{gone}: {} {}", back.json, back.err);
        assert_eq!(head(&fx, &w), tip, "{gone}");
    }
}

/// What keeps it changes nothing about it: its folders open and close as before.
#[test]
fn what_stays_keeps_its_rights() {
    use std::os::unix::fs::PermissionsExt;
    let fx = Fixture::new();
    folder(&fx, "mixed", false);
    disk(&fx, &["clean", "--apply"]);
    let item = only(&fx);
    as_if(&item, 8);
    let debug = at(&item).join("debug");
    std::fs::set_permissions(&debug, std::fs::Permissions::from_mode(0o500)).unwrap();
    let mut sleeper = paddock_testkit::TestCommand::new("sleep")
        .arg("600")
        .current_dir(at(&item))
        .spawn()
        .unwrap();
    let got = said(&fx, &["clean", "--apply"]);
    sleeper.kill().unwrap();
    sleeper.wait().unwrap();
    assert_eq!(debug.metadata().unwrap().permissions().mode() & 0o777, 0o500, "{got}");
    // Nor when a new file keeps it, which is looked for last.
    std::fs::write(at(&item).join("new"), "x").unwrap();
    let got = said(&fx, &["clean", "--apply"]);
    assert!(got.contains("written in the last 7 days"), "{got}");
    assert_eq!(debug.metadata().unwrap().permissions().mode() & 0o777, 0o500, "{got}");
}

/// A name that was given once is not given again: a second clean that still ends the first one would take the note of the next.
#[test]
fn a_name_is_never_used_twice() {
    let fx = Fixture::new();
    folder(&fx, "mixed", false);
    disk(&fx, &["clean", "--apply"]);
    let first = only(&fx);
    as_if(&first, 8);
    let got = disk(&fx, &["clean", "--apply"]);
    assert!(!at(&first).exists(), "{} {}", got.json, got.err);
    folder(&fx, "mixed", false);
    disk(&fx, &["clean", "--apply"]);
    assert_ne!(id(&only(&fx)), id(&first));
}

/// The worktree is away already when the owner map cannot be written: the command says where it is, and not that nothing happened.
#[test]
fn a_map_that_cannot_be_written_after_the_rename_does_not_hide_it() {
    use std::os::unix::fs::PermissionsExt;
    if !paddock_testkit::denied::modes_bind() {
        paddock_testkit::not_measured!(paddock_testkit::denied::NOT_BOUND);
    }
    let fx = Fixture::new();
    let w = pushed(&fx);
    // A claim, so that the removal has something to write into the map.
    fx.git(&fx.primary, &["worktree", "lock", s(&w)]);
    assert_eq!(fx.claim(&w, "agent-1").code, 0);
    let git = fx.primary.join(".git");
    let mode = |m: u32| std::fs::set_permissions(&git, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    let got = fx.dev(&["worktree", "drop", s(&w), "--agent", "agent-1"]);
    mode(0o755);
    assert!(!w.exists(), "{} {}", got.json, got.err);
    assert!(got.code == 0 && got.json["aside"].is_string(), "{} {}", got.json, got.err);
    // The claim is left over; the step the warning names clears it.
    assert!(
        got.err.contains("./dev worktree reassign") && fx.owner_of(&w).is_some(),
        "{}",
        got.err
    );
    assert_eq!(fx.dev(&["worktree", "reassign", s(&w)]).code, 0);
    assert_eq!(fx.owner_of(&w), None);
    assert_eq!(disk(&fx, &["back", got.json["aside"].as_str().unwrap()]).code, 0);
}

/// The system names open files by their real path. The temp folder of a Mac is reached through a link (`/var`).
#[test]
fn a_temp_folder_behind_a_link_does_not_hide_who_uses_it() {
    let fx = Fixture::new();
    let (tmp, link) = (fx.root.join("runner-tmp"), fx.root.join("link"));
    many_fixtures(&tmp);
    std::os::unix::fs::symlink(&tmp, &link).unwrap();
    let sweep = || fx.dev(&["disk", "temp", "--apply", "--root", s(&link)]);
    sweep();
    let thing = in_home(&tmp);
    as_if(&serde_json::json!({"at": thing}), 8);
    let mut sleeper = paddock_testkit::TestCommand::new("sleep")
        .arg("600")
        .current_dir(&thing)
        .spawn()
        .unwrap();
    let got = sweep();
    sleeper.kill().unwrap();
    sleeper.wait().unwrap();
    assert!(thing.is_dir(), "{} {}", got.json, got.err);
    let got = sweep();
    assert!(!thing.exists(), "{} {}", got.json, got.err);
}

/// One more of our own temp entries than may stay.
fn many_fixtures(tmp: &Path) {
    let limit = paddock_dev::disk::temp::declared()
        .unwrap()
        .claim("x9-fixture-aaaaaa")
        .unwrap()
        .max_count;
    for i in 0..=limit {
        std::fs::create_dir_all(tmp.join(format!("x9-fixture-{i:06}"))).unwrap();
    }
    age_tree(tmp, long_ago());
}

/// The one thing in the set-aside folder of `parent`.
fn in_home(parent: &Path) -> PathBuf {
    let dirs = |p: &Path| {
        std::fs::read_dir(p)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.is_dir())
            .unwrap()
    };
    dirs(&dirs(&parent.join(".paddock-set-aside")))
}

/// What `disk temp --root` sets aside lies where no other command looks: it says the whole path, and `disk back` takes that.
#[test]
fn what_the_sweep_of_a_named_folder_sets_aside_comes_back_by_its_path() {
    let fx = Fixture::new();
    let tmp = fx.root.join("runner-tmp");
    many_fixtures(&tmp);
    let args = ["disk", "temp", "--apply", "--root", s(&tmp)];
    let out = fx.cmd_text(&fx.primary, &args).output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    let thing = in_home(&tmp);
    let slot = thing.parent().unwrap();
    assert!(said.contains(s(slot)), "{said}");
    let back = disk(&fx, &["back", s(slot)]);
    assert!(back.code == 0 && !slot.exists(), "{} {}", back.json, back.err);
    assert!(tmp.join(thing.file_name().unwrap()).is_dir());
}

/// Two set-aside folders may each have one of a name; its path says which one is meant.
#[test]
fn of_two_with_one_name_the_path_brings_back_the_right_one() {
    let fx = Fixture::new();
    let (a, b) = (folder(&fx, "mixed", false), folder(&fx, "wt/mixed", false));
    disk(&fx, &["clean", "--apply"]);
    let slot = |p: &Path| in_home(p.parent().unwrap()).parent().unwrap().to_path_buf();
    let (first, second) = (slot(&a), slot(&b));
    let same = second.with_file_name(first.file_name().unwrap());
    if same != second {
        std::fs::rename(&second, &same).unwrap();
    }
    let name = first.file_name().unwrap().to_str().unwrap();
    let both = disk(&fx, &["back", name]);
    assert!(
        both.code != 0 && both.err.contains(s(&first)) && both.err.contains(s(&same)),
        "{}",
        both.err
    );
    assert_eq!(disk(&fx, &["back", s(&same)]).code, 0);
    assert!(b.is_dir() && !a.exists());
}

/// A name that is no valid text could not be written down, so the way back would be lost.
#[cfg(target_os = "linux")]
#[test]
fn a_folder_whose_name_cannot_be_written_down_stays() {
    use std::os::unix::ffi::OsStrExt;
    let fx = Fixture::new();
    let plain = folder(&fx, "mixed", false);
    let odd = plain.with_file_name(std::ffi::OsStr::from_bytes(b"mi\xffxed"));
    std::fs::rename(&plain, &odd).unwrap();
    let got = said(&fx, &["clean", "--apply"]);
    assert!(odd.join("REPORT.md").is_file(), "{got}");
}

/// `--root` keeps the clean to that folder: what the repository it was started in has set aside is not its business.
#[test]
fn a_clean_of_another_root_leaves_this_repositorys_worktrees_alone() {
    let fx = Fixture::new();
    let w = pushed(&fx);
    let item = dropped(&fx, &w);
    as_if(&item, 8);
    let empty = fx.root.join("empty");
    std::fs::create_dir(&empty).unwrap();
    let index = fx.root.join("i.sqlite");
    let args = ["disk", "clean", "--apply", "--root", s(&empty), "--index", s(&index)];
    let out = fx.cmd(&fx.primary, &args).output().unwrap();
    assert!(at(&item).is_dir(), "{}", String::from_utf8_lossy(&out.stdout));
}

/// What a clean found under `.paddock-set-aside` and could not read is said by all who look there.
#[test]
fn a_set_aside_folder_that_cannot_be_read_is_said() {
    use std::os::unix::fs::PermissionsExt;
    if !paddock_testkit::denied::modes_bind() {
        paddock_testkit::not_measured!(paddock_testkit::denied::NOT_BOUND);
    }
    let fx = Fixture::new();
    folder(&fx, "mixed", false);
    disk(&fx, &["clean", "--apply"]);
    let home = fx.root.join(".paddock-set-aside");
    let mode = |m: u32| std::fs::set_permissions(&home, std::fs::Permissions::from_mode(m)).unwrap();
    for args in [&["aside"][..], &["clean"], &["clean", "--apply"]] {
        mode(0o000);
        let got = command(&fx, args, "0").output().unwrap();
        mode(0o700);
        let text = String::from_utf8_lossy(&got.stdout);
        let line = text.lines().find(|l| l.contains(s(&home))).unwrap_or_default();
        assert!(line.contains("not known") && line.contains("Next step"), "{args:?}: {text}");
    }
}
