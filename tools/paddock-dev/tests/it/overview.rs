//! `./dev overview` as a person types it, in a small repository without a server: nothing here can reach one, for there is no token.
#![allow(clippy::unwrap_used)]

use crate::roadmap_sample::{dev, ok, tide_tables};

#[test]
fn the_page_is_written_without_a_server_and_never_over_another_file() {
    let (_dir, at) = tide_tables();
    ok(&at, &["roadmap", "init"]);
    ok(&at, &["roadmap", "add", "Neap tides are an hour late", "--next"]);
    let said = ok(&at, &["overview"]);
    // What cannot be read is printed, and the page is there all the same.
    assert!(said.contains("the overview is in ") && said.contains("overview.html"), "{said}");
    assert!(said.contains("not known: ") && said.contains("GITEA_TOKEN"), "{said}");
    let file = at.join(".git/overview.html");
    let page = std::fs::read_to_string(&file).unwrap();
    assert!(page.starts_with("<!doctype html><!-- dev overview -->"), "{page}");
    assert!(page.contains("GITEA_TOKEN"), "the reason stands on the page too: {page}");
    // Over an older overview, never over another file, the board included.
    std::fs::write(&file, "<!doctype html><!-- dev overview -->\nold").unwrap();
    ok(&at, &["overview"]);
    assert!(!std::fs::read_to_string(&file).unwrap().ends_with("old"));
    ok(&at, &["roadmap", "--board"]);
    for other in ["tides.py", ".git/roadmap-board.html"] {
        let before = std::fs::read(at.join(other)).unwrap();
        let no = dev(&at, &["overview", "--out", other]);
        assert!(no.code == 4 && no.out.contains("is no such page"), "{other}: {}", no.out);
        assert_eq!(std::fs::read(at.join(other)).unwrap(), before, "{other}");
    }
}

/// The value of a variable whose name says secret, in a text that the page shows.
#[test]
fn a_secret_of_the_environment_stands_nowhere() {
    let (_dir, at) = tide_tables();
    let secret = "seven-bells-and-a-gale";
    ok(&at, &["roadmap", "init"]);
    ok(
        &at,
        &[
            "roadmap",
            "add",
            &format!("Ask the harbour with {secret}"),
            "--next",
            "--owner",
            "Ann Tide",
        ],
    );
    let out = crate::dev_bin::command()
        .arg("overview")
        .current_dir(&at)
        .env("PADDOCK_PREPUSH_STATE", at.parent().unwrap().join("state"))
        .env("HARBOUR_PASSWORD", secret)
        .output()
        .unwrap();
    assert!(out.status.success());
    let page = std::fs::read_to_string(at.join(".git/overview.html")).unwrap();
    assert!(page.contains("Ask the harbour with ***"), "{page}");
    assert!(!page.contains(secret) && !String::from_utf8_lossy(&out.stdout).contains(secret));
}
