//! `./dev next` as a person types it, in small repositories without a server.
#![allow(clippy::unwrap_used)]

use crate::roadmap_sample::{dev, ok, tide_tables};
use std::path::Path;

fn git(dir: &Path, args: &[&str]) {
    let done = paddock_dev::git_env::git().arg("-C").arg(dir).args(args).status().unwrap();
    assert!(done.success(), "git {args:?}");
}

/// Every entry of the roadmap got to its stage long ago.
fn long_ago(file: &Path) {
    let text = std::fs::read_to_string(file).unwrap();
    let moved = |line: &str| match line.starts_with("moved = ") {
        true => "moved = 2026-01-01T08:00:00+08:00\n".to_string(),
        false => format!("{line}\n"),
    };
    let old: String = text.lines().map(moved).collect();
    assert_ne!(old, text);
    std::fs::write(file, old).unwrap();
}

/// The checkout of an entry that began long ago on `branch`, and a file that was written there now.
fn checkout(at: &Path, branch: &str) -> std::path::PathBuf {
    long_ago(&at.join("roadmap/roadmap.toml"));
    let tree = at.parent().unwrap().join(branch);
    git(at, &["worktree", "add", "-q", "-b", branch, tree.to_str().unwrap()]);
    let mut commit = paddock_dev::git_env::git();
    commit
        .arg("-C")
        .arg(&tree)
        .args(["-c", "user.name=Ann", "-c", "user.email=ann@example.invalid"]);
    commit.args(["commit", "-q", "--allow-empty", "-m", "docs: tables"]);
    assert!(
        commit
            .env("GIT_COMMITTER_DATE", "2026-01-01T08:00:00+08:00")
            .status()
            .unwrap()
            .success()
    );
    let file = tree.join("tables.txt");
    std::fs::write(&file, "neap").unwrap();
    file
}

fn two_hours_old(file: &Path) {
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(7_260);
    std::fs::File::options().write(true).open(file).unwrap().set_modified(old).unwrap();
}

/// The entry on `branch` was silent for two hours.
pub fn silent_for_two_hours(at: &Path, branch: &str) {
    two_hours_old(&checkout(at, branch));
}

/// The whole command: a file that was written now in the checkout of the entry, the same two hours old, and the setting for the silence.
#[test]
fn a_new_change_in_the_checkout_is_somebody_at_work() {
    let (_dir, at) = tide_tables();
    ok(&at, &["roadmap", "init"]);
    git(&at, &["config", "devkit.hasno", "server, landing"]);
    ok(&at, &["roadmap", "add", "Tables for 2027", "--next"]);
    ok(&at, &["roadmap", "start", "1", "--branch", "tables-2027"]);
    let file = checkout(&at, "tables-2027");
    let works = ok(&at, &["next"]);
    // No command has run here yet, so there is no folder that says that none runs now.
    std::fs::create_dir_all(at.parent().unwrap().join("run/runs")).unwrap();
    assert!(works.starts_with("Nothing stands still ("), "{works}");
    two_hours_old(&file);
    let silent = ok(&at, &["next"]);
    assert!(
        silent.contains("STANDS STILL (1)\n  no sign of work on entry 1 for 2 h, it is in building"),
        "{silent}"
    );
    git(&at, &["config", "devkit.silence", "1m"]);
    assert!(ok(&at, &["next"]).contains("devkit.silence has no effect: it can be a time from 15m"));
    git(&at, &["config", "devkit.silence", "3h"]);
    let maybe = ok(&at, &["next"]);
    assert!(
        maybe.contains("MAY STAND STILL (1)") && maybe.contains("helpers of a session can't be seen"),
        "{maybe}"
    );
}

/// A project that has no server, no nightly and no landing says so once, and is judged by the rest.
#[test]
fn a_project_without_a_server_is_judged_by_what_it_has() {
    let (_dir, at) = tide_tables();
    let no = dev(&at, &["next"]);
    assert!(no.code == 1 && no.out.contains("./dev roadmap init"), "{}: {}", no.code, no.out);
    ok(&at, &["roadmap", "init"]);
    git(&at, &["config", "devkit.hasno", "server, landing, moon"]);
    let still = ok(&at, &["next"]);
    assert!(
        still.starts_with("Nothing stands still (") && !still.contains("(0 facts"),
        "{still}"
    );
    assert!(still.contains("it has none: server, nightly, landing"), "{still}");
    assert!(still.contains("nobody here knows: moon"), "{still}");
    assert!(still.contains("WATCHER  watches nobody. Next: `./dev next --here`"), "{still}");
    git(&at, &["config", "devkit.checkin", "45m"]);
    let good = ok(&at, &["next"]);
    assert!(!good.contains("has no effect"), "{good}");
    git(&at, &["config", "devkit.checkin", "$(id)"]);
    let odd = ok(&at, &["next"]);
    assert!(
        odd.contains("devkit.checkin has no effect: it can be a time from 15m to 12h, such as 45m, or off, so 30m holds.\n")
            && !odd.contains("$(id)"),
        "{odd}"
    );
    ok(&at, &["roadmap", "add", "Neap tides are an hour late", "--next"]);
    let free = ok(&at, &["next"]);
    assert!(
        free.contains("STANDS STILL (1)") && free.contains("building is free and 1 entries are ready"),
        "{free}"
    );
    let data: serde_json::Value = serde_json::from_str(ok(&at, &["next", "--json"]).lines().next().unwrap()).unwrap();
    assert!(data.to_string().contains("\"key\":\"free\""), "{data}");
    assert!(data.to_string().contains("\"devkit.checkin\":\"it can"), "{data}");
}

/// Nobody said that there is no server, so the missing token is no answer, and the roadmap is not changed by a look.
#[test]
fn what_cannot_be_read_is_named_and_a_look_writes_nothing() {
    let (_dir, at) = tide_tables();
    ok(&at, &["roadmap", "init"]);
    ok(&at, &["roadmap", "add", "Tables for 2027", "--next"]);
    ok(&at, &["roadmap", "start", "1", "--branch", "tables-2027"]);
    let file = at.join("roadmap/roadmap.toml");
    // It began just now, which is a sign of work, whatever else can't be read.
    let begun = ok(&at, &["next"]);
    assert!(begun.starts_with("Nothing stands still in what could be read"), "{begun}");
    long_ago(&file);
    let before = std::fs::read(&file).unwrap();
    let said = ok(&at, &["next"]);
    assert!(said.starts_with("STANDS STILL (1)"), "{said}");
    assert!(said.contains("no sign of work on entry 1") && said.contains("NOT KNOWN"), "{said}");
    assert!(!said.contains("GITEA_TOKEN"), "the reason is kept for --why: {said}");
    let why = ok(&at, &["next", "--why"]);
    assert!(why.contains("foreign text") && why.contains("GITEA_TOKEN"), "{why}");
    assert_eq!(std::fs::read(&file).unwrap(), before);
    // What landed is over, though the file still has it in building.
    let state = at.parent().unwrap().join("state");
    let landed = r#"{"branch": "tables-2027", "head": "1a2b3c4d5e", "outcome": "landed", "ended_at": "2099-01-01T00:00:00Z"}"#;
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("land-records.jsonl"), format!("{landed}\n")).unwrap();
    let over = ok(&at, &["next"]);
    assert!(!over.contains("work on 1"), "{over}");
    assert_eq!(std::fs::read(&file).unwrap(), before);
    // A damaged roadmap is not an empty one.
    std::fs::write(&file, "format = [").unwrap();
    let lost = ok(&at, &["next"]);
    assert!(lost.contains("what the roadmap says: the roadmap can't be read"), "{lost}");
    git(&at, &["config", "devkit.hasno", "landing"]);
    let nothing = dev(&at, &["next"]);
    assert!(
        nothing.code == 6 && nothing.out.starts_with("Nothing could be read."),
        "{}",
        nothing.out
    );
}
