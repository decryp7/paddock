//! A lock whose owner is gone (user decision 380, ER-21): `worktree clean` releases it when the owner's session is proven gone and the
//! work is pushed, clean, unstashed and unused; `disk clean` does the same and keeps the gen-check folders under their cap.
//! Throw-away repositories only (ER-14); the "owner" is a `sleep` the test starts and ends.
use super::Fixture;
use super::list_clean::Inside;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

fn p(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// A stand-in for the agent's session: a process that runs until the test ends it.
struct Session(Child);
impl Session {
    fn start() -> Session {
        #[expect(
            clippy::disallowed_methods,
            reason = "a child stands for a live process; it is ended by its handle in Drop"
        )]
        Session(
            Command::new("sleep")
                .arg("300")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }
    fn pid(&self) -> String {
        self.0.id().to_string()
    }
    /// The session ends: killed and reaped, so its pid is free.
    fn end(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.end();
    }
}

/// `worktree add` naming `session` as the owner's process.
fn add_owned(fx: &Fixture, name: &str, session: &Session) -> PathBuf {
    let r = fx.dev(&[
        "worktree",
        "add",
        name,
        "--base",
        "origin/main",
        "--owner",
        &format!("implementer:{name}"),
        "--session-pid",
        &session.pid(),
    ]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    fx.path(name)
}

/// A locked worktree with one commit, pushed to origin.
fn pushed(fx: &Fixture, name: &str, session: &Session) -> PathBuf {
    let path = add_owned(fx, name, session);
    fx.commit_in(&path, &format!("{name}.txt"));
    fx.git(&path, &["push", "-q", "origin", name]);
    path
}

fn removed(r: &super::Run) -> Vec<String> {
    r.json["removed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["path"].as_str().unwrap().to_string())
        .collect()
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

#[test]
fn the_lock_note_names_the_session_by_pid_and_start_time() {
    let fx = Fixture::new();
    let s = Session::start();
    let path = add_owned(&fx, "noted", &s);
    let note = fx.lock_reason(&path).unwrap();
    let want = format!("session={}@", s.pid());
    assert!(note.contains(&want), "{note}");
    let micros = note.split("session=").nth(1).unwrap().split('@').nth(1).unwrap();
    assert!(micros.parse::<u64>().is_ok_and(|m| m > 0), "a start time follows the pid: {note}");
    assert_eq!(
        fx.dev(&[
            "worktree",
            "add",
            "x",
            "--base",
            "origin/main",
            "--owner",
            "implementer:x",
            "--session-pid",
            "4294967294"
        ])
        .code,
        2,
        "a pid no process holds is refused, not recorded"
    );
}

#[test]
fn an_owner_gone_and_pushed_clean_work_is_released_and_dropped_with_its_branch_and_build_folder() {
    let fx = Fixture::new();
    let mut s = Session::start();
    let path = pushed(&fx, "done", &s);
    let build = fx.dev_in(&path, &["worktree", "build-dir", "crates"]);
    let dir = PathBuf::from(build.json["path"].as_str().unwrap());
    std::fs::write(dir.join("artifact"), vec![1u8; 4096]).unwrap();
    s.end();

    let dry = fx.dev(&["worktree", "clean", "--dry-run"]);
    assert_eq!(removed(&dry), vec![p(&path).to_string()], "{}", dry.json);
    assert!(path.try_exists().unwrap(), "a dry run removes nothing");

    let r = fx.dev(&["worktree", "clean"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert_eq!(removed(&r), vec![p(&path).to_string()], "{}", r.json);
    assert!(
        r.json["removed"][0]["lock_released"].as_str().unwrap().contains("session is gone"),
        "{}",
        r.json
    );
    assert!(
        !path.try_exists().unwrap() && !dir.try_exists().unwrap(),
        "the worktree and its recorded build folder go"
    );
    assert!(fx.lock_reason(&path).is_none());
    assert!(
        !fx.git_ok(&fx.primary, &["rev-parse", "--verify", "-q", "refs/heads/done"]),
        "the local branch goes; origin keeps it"
    );
    assert!(fx.git_ok(&fx.primary, &["rev-parse", "--verify", "-q", "refs/remotes/origin/done"]));
}

#[test]
fn an_owner_that_still_runs_keeps_its_lock() {
    let fx = Fixture::new();
    let s = Session::start();
    let path = pushed(&fx, "busy", &s);
    let r = fx.dev(&["worktree", "clean"]);
    assert!(removed(&r).is_empty(), "{}", r.json);
    assert!(reason(&r, &path).contains("still runs"), "{}", r.json);
    assert!(path.try_exists().unwrap() && fx.lock_reason(&path).is_some());
}

#[test]
fn a_pid_handed_on_to_another_process_is_not_the_owner() {
    // The note names this very test process by a start time that is not its own: the pid is held now, by someone else.
    let fx = Fixture::new();
    let path = fx.path("reused");
    let base = fx.git(&fx.primary, &["rev-parse", "origin/main"]);
    let note = format!(
        "owner=implementer:reused; branch=reused; base={base}; created=2026-12-11T00:00:00Z; by=coordinator; session={}@1",
        std::process::id()
    );
    fx.git(
        &fx.primary,
        &["worktree", "add", "--lock", "--reason", &note, "-b", "reused", p(&path), &base],
    );
    let r = fx.dev(&["worktree", "clean"]);
    assert_eq!(
        removed(&r),
        vec![p(&path).to_string()],
        "the recorded identity is not this process: {}",
        r.json
    );
}

#[test]
fn a_commit_of_the_fixture_starts_no_maintenance_that_stays_in_the_worktree() {
    // `git commit` starts `git maintenance run --auto --detach`, which outlives it with the worktree as its current folder, and `clean` then
    // rightly says "a process has its current folder inside" (landing run 11219: one try of the test below). git's trace names the start
    // before the commit returns, so nothing is waited for.
    let fx = Fixture::new();
    let s = Session::start();
    let path = add_owned(&fx, "quiet", &s);
    let starts = |config: &[&str]| {
        let trace = fx.root.join("trace.txt");
        let _ = std::fs::remove_file(&trace);
        let mut git = fx.git_cmd(&path);
        for c in config {
            git.args(["-c", c]);
        }
        let commit = git.args(["commit", "-q", "--allow-empty", "-m", "more"]).env("GIT_TRACE", &trace);
        assert!(commit.status().unwrap().success());
        std::fs::read_to_string(&trace).unwrap().contains("git maintenance run")
    };
    assert!(!starts(&[]));
    // Control: the trace does show it where it is on (in the foreground here, so that nothing is left behind).
    assert!(starts(&["maintenance.auto=true", "maintenance.autoDetach=false"]));
}

#[test]
fn commits_no_remote_has_are_listed_with_their_reason_and_never_removed() {
    let fx = Fixture::new();
    let mut s = Session::start();
    let path = add_owned(&fx, "unpushed", &s);
    fx.commit_in(&path, "only-here.txt");
    s.end();
    let r = fx.dev(&["worktree", "clean"]);
    assert!(removed(&r).is_empty(), "{}", r.json);
    assert!(reason(&r, &path).contains("no remote branch"), "{}", r.json);
    assert!(
        path.try_exists().unwrap() && fx.lock_reason(&path).is_some(),
        "the lock is back or never left"
    );
}

#[test]
fn uncommitted_work_a_stash_or_a_process_inside_keeps_the_worktree() {
    let fx = Fixture::new();
    let mut s = Session::start();
    let dirty = pushed(&fx, "dirty", &s);
    std::fs::write(dirty.join("wip.txt"), "x\n").unwrap();
    let used = pushed(&fx, "used", &s);
    let _inside = Inside::at(&used);
    let stashed = pushed(&fx, "stashed", &s);
    // A stash names the branch (made by hand: the tool never stashes, ER-3).
    std::fs::write(stashed.join("stashed.txt"), "y\n").unwrap();
    fx.git(&stashed, &["add", "stashed.txt"]);
    fx.git(&stashed, &["stash", "push", "-q"]);
    s.end();
    let r = fx.dev(&["worktree", "clean"]);
    assert!(removed(&r).is_empty(), "{}", r.json);
    assert!(reason(&r, &dirty).contains("uncommitted changes"), "{}", r.json);
    assert!(reason(&r, &used).contains("process"), "{}", r.json);
    assert!(reason(&r, &stashed).contains("stash"), "{}", r.json);
}

/// A raw lock with the old note (no session): `age_days` old.
fn old_note(fx: &Fixture, name: &str, age_days: u64) -> PathBuf {
    let path = fx.path(name);
    let base = fx.git(&fx.primary, &["rev-parse", "origin/main"]);
    let created = paddock_dev::worktree::note::format_utc(paddock_dev::worktree::note::now_secs() - age_days * 86_400);
    let note = format!("owner=implementer:{name}; branch={name}; base={base}; created={created}; by=coordinator");
    fx.git(
        &fx.primary,
        &["worktree", "add", "--lock", "--reason", &note, "-b", name, p(&path), &base],
    );
    path
}

#[test]
fn an_unknown_owner_is_released_only_when_old_and_pushed() {
    let fx = Fixture::new();
    let old = old_note(&fx, "old", 8);
    let young = old_note(&fx, "young", 6);
    let old_unpushed = old_note(&fx, "old-unpushed", 8);
    fx.commit_in(&old_unpushed, "mine.txt");
    let r = fx.dev(&["worktree", "clean"]);
    assert_eq!(removed(&r), vec![p(&old).to_string()], "{}", r.json);
    assert!(reason(&r, &young).contains("names no session"), "{}", r.json);
    assert!(reason(&r, &old_unpushed).contains("no remote branch"), "{}", r.json);
    assert!(young.try_exists().unwrap() && old_unpushed.try_exists().unwrap());
}
