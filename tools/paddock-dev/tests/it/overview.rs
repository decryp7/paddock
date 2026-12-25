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
