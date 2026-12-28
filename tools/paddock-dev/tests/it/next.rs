//! `./dev next` as a person types it, in small repositories without a server.
#![allow(clippy::unwrap_used)]

use crate::roadmap_sample::{dev, ok, tide_tables};
use std::path::Path;

fn git(dir: &Path, args: &[&str]) {
    let done = paddock_dev::git_env::git().arg("-C").arg(dir).args(args).status().unwrap();
    assert!(done.success(), "git {args:?}");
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
    git(&at, &["config", "devkit.checkin", "45m"]);
    assert!(!ok(&at, &["next"]).contains("devkit.checkin"));
    git(&at, &["config", "devkit.checkin", "$(id)"]);
    let odd = ok(&at, &["next"]);
    assert!(
        odd.contains("devkit.checkin has no effect: it can be a time") && !odd.contains("$(id)"),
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
}

/// Nobody said that there is no server, so the missing token is no answer, and the roadmap is not changed by a look.
#[test]
fn what_cannot_be_read_is_named_and_a_look_writes_nothing() {
    let (_dir, at) = tide_tables();
    ok(&at, &["roadmap", "init"]);
    ok(&at, &["roadmap", "add", "Tables for 2027", "--next"]);
    ok(&at, &["roadmap", "start", "1", "--branch", "tables-2027"]);
    let file = at.join("roadmap/roadmap.toml");
    let before = std::fs::read(&file).unwrap();
    let said = ok(&at, &["next"]);
    assert!(said.starts_with("Nothing is certain; 1 may stand still"), "{said}");
    assert!(said.contains("1 is in building") && said.contains("NOT KNOWN"), "{said}");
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
    assert!(!over.contains("1 is in building"), "{over}");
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
