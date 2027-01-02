//! list and clean: only unlocked, merged, clean, unused worktrees go; never `rm`, never a forced removal.
use super::{Fixture, run_of};
use paddock_testkit::{Actions, Case, Exec};
use serde_json::Value;
use std::path::Path;
use std::process::{Child, Command, Stdio};

fn p(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn row<'a>(list: &'a Value, path: &Path) -> &'a Value {
    list["worktrees"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["path"] == p(path))
        .unwrap_or_else(|| panic!("{path:?} not listed in {list}"))
}

/// Makes the worktree `name` with one commit, unlocks it and (when `merged`) lands the commit on origin/main.
fn finished(fx: &Fixture, name: &str, merged: bool) -> std::path::PathBuf {
    let path = fx.add(name);
    fx.commit_in(&path, &format!("{name}.txt"));
    if merged {
        fx.land(name);
    }
    assert_eq!(fx.dev(&["worktree", "release", p(&path)]).code, 0);
    path
}

/// A process whose current folder is `dir`, ended when dropped.
pub(super) struct Inside(Child);
impl Inside {
    pub(super) fn at(dir: &Path) -> Inside {
        #[expect(
            clippy::disallowed_methods,
            reason = "a child stands for a live process; it is ended by its handle in Drop"
        )]
        Inside(
            Command::new("sleep")
                .arg("120")
                .current_dir(dir)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }
}
impl Drop for Inside {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn list_reports_every_worktree_with_owner_lock_merged_and_dirty() {
    let fx = Fixture::new();
    let locked = fx.add("locked");
    assert_eq!(fx.claim(&locked, "agent-A").code, 0);
    fx.commit_in(&locked, "a.txt");
    let merged = finished(&fx, "done", true);
    let unmerged = finished(&fx, "open", false);
    let empty = fx.add("fresh");
    assert_eq!(fx.dev(&["worktree", "release", p(&empty)]).code, 0);
    std::fs::write(unmerged.join("dirty.txt"), "x").unwrap();
    let r = fx.dev(&["worktree", "list"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert_eq!(r.json["base"], "origin/main");
    let list = &r.json;
    assert_eq!(list["worktrees"].as_array().unwrap().len(), 5);
    let primary = row(list, &fx.primary);
    assert_eq!(
        (primary["primary"].clone(), primary["branch"].clone(), primary["locked"].clone()),
        (true.into(), "main".into(), false.into())
    );
    let l = row(list, &locked);
    assert_eq!(l["locked"], true);
    assert_eq!(l["agent_id"], "agent-A");
    assert_eq!(l["owner_note"], "implementer:locked");
    assert_eq!(l["merged"], "no");
    assert_eq!(l["stale_lock"], false);
    assert!(l["lock_age_secs"].as_u64().unwrap() < 600);
    let m = row(list, &merged);
    assert_eq!(
        (m["locked"].clone(), m["merged"].clone(), m["dirty"].clone(), m["agent_id"].clone()),
        (false.into(), "yes".into(), false.into(), Value::Null)
    );
    let u = row(list, &unmerged);
    assert_eq!((u["merged"].clone(), u["dirty"].clone()), ("no".into(), true.into()));
    assert_eq!(row(list, &empty)["merged"], "empty");
}

#[test]
fn list_shows_a_detached_review_copy_and_a_missing_folder() {
    let fx = Fixture::new();
    let copy = fx.path("copy");
    let r = fx.dev(&[
        "worktree",
        "add",
        "copy",
        "--base",
        "origin/main",
        "--detach",
        "--owner",
        "reviewer:t",
        "--agent",
        "agent-R",
    ]);
    assert_eq!(r.code, 0, "{}", r.err);
    let gone = fx.add("gone");
    std::fs::remove_dir_all(&gone).unwrap();
    let list = fx.dev(&["worktree", "list"]).json;
    let c = row(&list, &copy);
    assert_eq!(
        (c["detached"].clone(), c["branch"].clone(), c["merged"].clone()),
        (true.into(), Value::Null, "yes".into())
    );
    let g = row(&list, &gone);
    assert_eq!((g["prunable"].clone(), g["dirty"].clone()), (true.into(), Value::Null));
}

#[test]
fn list_flags_a_lock_older_than_seven_days_and_clean_keeps_it_while_its_work_is_unpushed() {
    let fx = Fixture::new();
    let path = fx.path("old");
    let note = "owner=implementer:old; branch=old; base=abc; created=2026-01-01T00:00:00Z; by=coordinator";
    fx.git(
        &fx.primary,
        &["worktree", "add", "--lock", "--reason", note, "-b", "old", p(&path), "origin/main"],
    );
    let list = fx.dev(&["worktree", "list"]).json;
    let o = row(&list, &path);
    assert_eq!(o["stale_lock"], true);
    assert!(o["lock_age_secs"].as_u64().unwrap() > 7 * 24 * 3600);
    // User decision 380: an old lock with no named owner is released once its work is pushed (tests/it/worktree/expiry.rs); with a
    // commit no remote has it is listed and kept.
    fx.commit_in(&path, "mine.txt");
    assert_eq!(fx.dev(&["worktree", "clean"]).code, 0);
    assert!(
        path.try_exists().unwrap(),
        "an old lock over unpushed work is reported, never removed"
    );
}

#[test]
fn clean_removes_only_unlocked_merged_clean_unused_worktrees_and_their_branch() {
    let fx = Fixture::new();
    let gone = finished(&fx, "gone", true);
    let locked = fx.add("locked");
    fx.commit_in(&locked, "l.txt");
    fx.land("locked");
    let unmerged = finished(&fx, "unmerged", false);
    let dirty = finished(&fx, "dirty", true);
    std::fs::write(dirty.join("wip.txt"), "x").unwrap();
    let fresh = fx.add("fresh");
    assert_eq!(fx.dev(&["worktree", "release", p(&fresh)]).code, 0);
    let busy = finished(&fx, "busy", true);
    let _proc = Inside::at(&busy);
    let r = fx.dev(&["worktree", "clean"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    let removed: Vec<&str> = r.json["removed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["path"].as_str().unwrap())
        .collect();
    assert_eq!(removed, vec![p(&gone)], "{}", r.json);
    assert!(!gone.try_exists().unwrap());
    assert!(
        !fx.git_ok(&fx.primary, &["rev-parse", "--verify", "-q", "refs/heads/gone"]),
        "its merged branch goes with it"
    );
    for (kept, why) in [
        (&locked, "locked"),
        (&unmerged, "not merged"),
        (&dirty, "uncommitted"),
        (&fresh, "no commits yet"),
        (&busy, "current folder"),
    ] {
        assert!(kept.try_exists().unwrap(), "{kept:?} must stay");
        let entry = r.json["kept"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["path"] == p(kept))
            .unwrap_or_else(|| panic!("{kept:?} not in kept: {}", r.json));
        assert!(entry["reason"].as_str().unwrap().contains(why), "{kept:?}: {entry}");
    }
    assert!(dirty.join("wip.txt").try_exists().unwrap(), "uncommitted work survives");
    assert!(fx.lock_reason(&locked).is_some());
}

#[test]
fn clean_keeps_staged_untracked_and_unpushed_work_and_says_which() {
    let fx = Fixture::new();
    let staged = finished(&fx, "staged", true);
    std::fs::write(staged.join("s.txt"), "s").unwrap();
    fx.git(&staged, &["add", "s.txt"]);
    let untracked = finished(&fx, "untracked", true);
    std::fs::write(untracked.join("u.txt"), "u").unwrap();
    // Merged into a base that is a local branch: the commit is "merged" but no remote has it.
    let local = finished(&fx, "local", false);
    let tip = fx.git(&local, &["rev-parse", "HEAD"]);
    let ahead = fx.git(&fx.primary, &["commit-tree", "-p", &tip, "-m", "x", &format!("{tip}^{{tree}}")]);
    fx.git(&fx.primary, &["branch", "localbase", &ahead]);
    let r = fx.dev(&["worktree", "clean", "--base", "localbase"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    let reason = |path: &std::path::Path| {
        r.json["kept"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["path"] == p(path))
            .unwrap_or_else(|| panic!("{path:?} not kept: {}", r.json))["reason"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert!(reason(&staged).contains("1 staged"), "{}", reason(&staged));
    assert!(reason(&untracked).contains("1 untracked"), "{}", reason(&untracked));
    assert!(reason(&local).contains("1 commit(s) on no remote branch"), "{}", reason(&local));
    for kept in [&staged, &untracked, &local] {
        assert!(kept.try_exists().unwrap(), "{kept:?} must stay");
    }
    assert!(staged.join("s.txt").try_exists().unwrap() && untracked.join("u.txt").try_exists().unwrap());
}

/// A git that ends well and says nothing did not say that the folder is clean.
#[test]
fn a_status_without_an_answer_keeps_the_worktree() {
    let fx = Fixture::new();
    let (cleaned, dropped) = (finished(&fx, "cleaned", true), finished(&fx, "dropped", true));
    let silent = vec![(Case::new().args_text_contains("status --porcelain"), Actions::new())];
    let git = fx.fake_git("silent", Actions::new(), silent);
    let clean = run_of(fx.cmd(&fx.primary, &["worktree", "clean"]).path_first(&git).output().unwrap());
    assert!(clean.json["removed"].as_array().unwrap().is_empty(), "{}", clean.json);
    let kept = clean.json["kept"].to_string();
    assert!(
        kept.contains("is not known") && kept.contains("not where the checkout stands"),
        "{kept}"
    );
    let drop = ["worktree", "drop", p(&dropped)];
    let refused = run_of(fx.cmd(&fx.primary, &drop).path_first(&git).output().unwrap());
    assert!(
        refused.code != 0 && refused.err.contains("The state of the worktree is unknown"),
        "{}",
        refused.err
    );
    assert!(cleaned.try_exists().unwrap() && dropped.try_exists().unwrap());
    // The control: with a git that answers, the same worktree goes.
    assert_eq!(fx.dev(&drop).code, 0);
    assert!(!dropped.try_exists().unwrap());
}

/// With `status.showUntrackedFiles = no` in the repository's settings git calls a folder with a new file in it clean, and removes it.
#[test]
fn a_setting_of_the_repository_hides_no_new_file_from_a_removal() {
    let fx = Fixture::new();
    let (cleaned, dropped) = (finished(&fx, "cleaned", true), finished(&fx, "dropped", false));
    for path in [&cleaned, &dropped] {
        std::fs::write(path.join("only-here.txt"), "u").unwrap();
    }
    fx.git(&fx.primary, &["config", "status.showUntrackedFiles", "no"]);
    assert_eq!(
        fx.git(&cleaned, &["status", "--porcelain"]),
        "",
        "the control: git names no new file"
    );
    let r = fx.dev(&["worktree", "clean"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    let kept = r.json["kept"].as_array().unwrap().iter().find(|v| v["path"] == p(&cleaned));
    let reason = kept.unwrap_or_else(|| panic!("not kept: {}", r.json))["reason"].as_str().unwrap();
    assert!(reason.contains("1 untracked"), "{reason}");
    let r = fx.dev(&["worktree", "drop", p(&dropped)]);
    assert!(r.code == 4 && r.err.contains("1 untracked"), "{} {}", r.code, r.err);
    for path in [&cleaned, &dropped] {
        assert!(path.join("only-here.txt").try_exists().unwrap());
    }
}

/// Runs both removals on their worktree, each first as a dry run: both stay, and the reason has `says` in it.
fn both_stay(fx: &Fixture, cleaned: &Path, dropped: &Path, says: &str) {
    for dry in [&["--dry-run"][..], &[]] {
        let r = fx.dev(&[&["worktree", "clean"], dry].concat());
        let kept = r.json["kept"].as_array().unwrap().iter().find(|v| v["path"] == p(cleaned));
        let reason = kept.unwrap_or_else(|| panic!("not kept: {}", r.json))["reason"].as_str().unwrap();
        assert!(reason.contains(says), "{says:?} is not in {reason}");
        let r = fx.dev(&[&["worktree", "drop", p(dropped)], dry].concat());
        assert!(r.code != 0 && r.err.contains(says), "{} {}", r.code, r.err);
    }
    assert!(cleaned.try_exists().unwrap() && dropped.try_exists().unwrap());
}

/// Git calls a changed file unchanged when it was told not to look at it, for one file or for all, and removes the worktree with it.
#[test]
fn a_changed_file_that_git_was_told_not_to_look_at_keeps_the_worktree() {
    for mark in ["--assume-unchanged", "--skip-worktree", "core.ignoreStat"] {
        let fx = Fixture::new();
        let (cleaned, dropped) = (finished(&fx, "cleaned", true), finished(&fx, "dropped", true));
        if mark == "core.ignoreStat" {
            fx.git(&fx.primary, &["config", mark, "true"]);
        }
        for path in [&cleaned, &dropped] {
            let file = format!("{}.txt", path.file_name().unwrap().to_str().unwrap());
            if mark == "core.ignoreStat" {
                std::fs::remove_file(path.join(&file)).unwrap();
                fx.git(path, &["checkout", "-q", "HEAD", "--", &file]);
            } else {
                fx.git(path, &["update-index", mark, &file]);
            }
            std::fs::write(path.join(&file), "the only copy").unwrap();
            assert_eq!(
                fx.git(path, &["status", "--porcelain"]),
                "",
                "the control: git says nothing of {mark}"
            );
        }
        both_stay(
            &fx,
            &cleaned,
            &dropped,
            "1 file(s) in it are in no commit, though git was told not to look",
        );
        for path in [&cleaned, &dropped] {
            let file = path.join(format!("{}.txt", path.file_name().unwrap().to_str().unwrap()));
            assert_eq!(std::fs::read_to_string(file).unwrap(), "the only copy", "{mark}");
        }
    }
}

/// Git's own refusal is the second barrier in front of the only copy of a new file. This setting in the repository takes it away, but not from
/// the git that the tool starts.
#[test]
fn a_setting_of_the_repository_takes_nothing_from_gits_own_refusal() {
    let fx = Fixture::new();
    let path = finished(&fx, "refused", true);
    std::fs::write(path.join("new.txt"), "the only copy").unwrap();
    fx.git(&fx.primary, &["config", "status.showUntrackedFiles", "no"]);
    let out = paddock_dev::git_env::git()
        .args(["worktree", "remove", p(&path)])
        .current_dir(&fx.primary)
        .output()
        .unwrap();
    let why = String::from_utf8_lossy(&out.stderr);
    assert!(why.contains("contains modified or untracked files"), "{why}");
    assert!(path.join("new.txt").try_exists().unwrap());
}

/// A file monitor that always says "nothing changed" hides a new file from `git status`, and git removes the worktree with it.
#[test]
fn a_new_file_that_a_file_monitor_does_not_name_keeps_the_worktree() {
    let fx = Fixture::new();
    let (cleaned, dropped) = (finished(&fx, "cleaned", true), finished(&fx, "dropped", true));
    // Git takes whatever follows the NUL for a name that changed, a newline too, and then it looks.
    let quiet = fx.root.join("quiet");
    paddock_testkit::exe::write_program(&quiet, "#!/bin/sh\nprintf 'tok\\0'\n").unwrap();
    fx.git(&fx.primary, &["config", "core.fsmonitor", &p(&quiet).replace('\\', "/")]);
    for path in [&cleaned, &dropped] {
        fx.git(path, &["update-index", "--untracked-cache"]);
        fx.git(path, &["update-index", "--fsmonitor"]);
        fx.git(path, &["status", "--porcelain"]);
        fx.git(path, &["status", "--porcelain"]);
        std::fs::write(path.join("new.txt"), "the only copy").unwrap();
        assert_eq!(fx.git(path, &["status", "--porcelain"]), "", "the control: git names no new file");
    }
    both_stay(&fx, &cleaned, &dropped, "uncommitted");
    assert!(cleaned.join("new.txt").try_exists().unwrap() && dropped.join("new.txt").try_exists().unwrap());
}

/// A file that a sparse checkout leaves out is no work: such a worktree goes.
#[test]
fn a_sparse_worktree_goes() {
    let fx = Fixture::new();
    let path = finished(&fx, "sparse", true);
    fx.git(&path, &["sparse-checkout", "set", "nowhere"]);
    std::fs::create_dir(path.join("nowhere")).unwrap();
    fx.git(&path, &["update-index", "--skip-worktree", "sparse.txt"]);
    std::fs::remove_file(path.join("sparse.txt")).unwrap();
    let r = fx.dev(&["worktree", "drop", p(&path)]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(!path.try_exists().unwrap());
}

/// A repository of its own in an ignored folder: git goes over it without a word, and its commits may be nowhere else.
#[test]
fn a_repository_in_an_ignored_folder_with_commits_of_its_own_keeps_the_worktree() {
    let fx = Fixture::new();
    let (cleaned, dropped) = (finished(&fx, "cleaned", true), finished(&fx, "dropped", true));
    // `worktree add` has its own lines in this file.
    let ignored = fx.primary.join(".git/info/exclude");
    let before = std::fs::read_to_string(&ignored).unwrap();
    std::fs::write(&ignored, format!("{before}\n/tmp/\n")).unwrap();
    for path in [&cleaned, &dropped] {
        let own = path.join("tmp/own");
        std::fs::create_dir_all(&own).unwrap();
        fx.git(&own, &["init", "-q"]);
        fx.git(&own, &["commit", "-q", "--allow-empty", "-m", "nowhere else"]);
        assert_eq!(fx.git(path, &["status", "--porcelain"]), "", "the control: git doesn't name it");
    }
    both_stay(&fx, &cleaned, &dropped, "tmp/own is a git repository of its own");
}

/// Git names a folder that it cannot open only on its error output, says nothing else and ends well.
#[test]
fn a_word_on_gits_error_output_makes_clean_not_known() {
    let fx = Fixture::new();
    let (cleaned, dropped) = (finished(&fx, "cleaned", true), finished(&fx, "dropped", true));
    let warns = Actions::new()
        .stdout("## x")
        .stderr("warning: could not open directory 'new/': Permission denied");
    let git = fx.fake_git(
        "warns",
        Actions::new(),
        vec![(Case::new().args_text_contains("status --porcelain"), warns)],
    );
    let clean = run_of(fx.cmd(&fx.primary, &["worktree", "clean"]).path_first(&git).output().unwrap());
    assert!(
        clean.json["kept"].to_string().contains("could not open directory"),
        "{}",
        clean.json
    );
    let refused = run_of(
        fx.cmd(&fx.primary, &["worktree", "drop", p(&dropped)])
            .path_first(&git)
            .output()
            .unwrap(),
    );
    assert!(
        refused.code != 0 && refused.err.contains("could not open directory"),
        "{}",
        refused.err
    );
    assert!(cleaned.try_exists().unwrap() && dropped.try_exists().unwrap());
}

#[test]
fn clean_names_the_owner_note_of_a_locked_worktree_it_keeps() {
    let fx = Fixture::new();
    let w = fx.add("w1");
    assert_eq!(fx.claim(&w, "agent-A").code, 0);
    fx.commit_in(&w, "a.txt");
    fx.land("w1");
    let r = fx.dev(&["worktree", "clean"]);
    let reason = r.json["kept"].as_array().unwrap().iter().find(|v| v["path"] == p(&w)).unwrap()["reason"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(reason.contains("implementer:w1") && reason.contains("agent-A"), "{reason}");
    assert!(r.json["removed"].as_array().unwrap().is_empty());
}

#[test]
fn clean_dry_run_changes_nothing() {
    let fx = Fixture::new();
    let gone = finished(&fx, "gone", true);
    let r = fx.dev(&["worktree", "clean", "--dry-run"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(r.json["dry_run"], true);
    assert_eq!(r.json["removed"][0]["path"], p(&gone));
    assert!(gone.try_exists().unwrap());
    assert!(fx.git_ok(&fx.primary, &["rev-parse", "--verify", "-q", "refs/heads/gone"]));
}

#[test]
fn clean_keeps_a_worktree_whose_folder_is_missing_and_never_touches_the_primary() {
    let fx = Fixture::new();
    let gone = finished(&fx, "gone", true);
    std::fs::remove_dir_all(&gone).unwrap();
    let r = fx.dev(&["worktree", "clean"]);
    assert_eq!(r.code, 0, "{}", r.err);
    let reason = r.json["kept"].as_array().unwrap().iter().find(|v| v["path"] == p(&gone)).unwrap()["reason"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(reason.contains("prune"), "{reason}");
    assert!(fx.primary.join("README.md").try_exists().unwrap());
}

#[test]
fn clean_removes_a_released_detached_copy_at_the_base() {
    let fx = Fixture::new();
    let copy = fx.path("copy");
    assert_eq!(
        fx.dev(&[
            "worktree",
            "add",
            "copy",
            "--base",
            "origin/main",
            "--detach",
            "--owner",
            "reviewer:t"
        ])
        .code,
        0
    );
    assert_eq!(fx.dev(&["worktree", "release", p(&copy)]).code, 0);
    let r = fx.dev(&["worktree", "clean"]);
    assert_eq!(r.json["removed"][0]["path"], p(&copy), "{}", r.json);
    assert!(!copy.try_exists().unwrap());
}

#[test]
fn clean_with_an_unknown_base_keeps_everything() {
    let fx = Fixture::new();
    let gone = finished(&fx, "gone", true);
    let r = fx.dev(&["worktree", "clean", "--base", "origin/nope"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(gone.try_exists().unwrap());
    assert!(r.json["removed"].as_array().unwrap().is_empty());
}

#[test]
fn clean_deletes_a_branch_only_at_the_head_it_looked_at() {
    // The branch moves between the snapshot and the delete (the seam runs `update-ref` first): git refuses, the commit is safe.
    let fx = Fixture::new();
    let gone = finished(&fx, "gone", true);
    let moved_to = fx.git(
        &fx.primary,
        &["commit-tree", "-p", "origin/main", "-m", "later", "origin/main^{tree}"],
    );
    let path_env = fx.fake_git(
        "move",
        Actions::new(),
        vec![(
            Case::new().args_text_contains("update-ref -d"),
            Actions::new()
                .runs(
                    &Exec::real("git")
                        .unwrap()
                        .args(["update-ref", "refs/heads/gone", &moved_to])
                        .without_call_arguments(),
                )
                .execs(&Exec::real("git").unwrap()),
        )],
    );
    let r = run_with_path(&fx, &["worktree", "clean"], &path_env);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert!(!gone.try_exists().unwrap(), "the worktree itself was removed");
    assert_eq!(
        fx.git(&fx.primary, &["rev-parse", "refs/heads/gone"]),
        moved_to,
        "the moved branch survives"
    );
    let kept = r.json["removed"][0]["branch"].as_str();
    assert_eq!(kept, Some("gone"));
}

fn run_with_path(fx: &Fixture, args: &[&str], path: &std::path::Path) -> super::Run {
    let out = fx.cmd(&fx.primary, args).path_first(path).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    super::Run {
        code: out.status.code().unwrap(),
        json: serde_json::from_str(text.trim()).unwrap_or(Value::Null),
        err: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}
