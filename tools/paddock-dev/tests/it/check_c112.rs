//! C112 (Markdown tables render as tables), ported from the JavaScript host (decision 371): the Rust check against the JavaScript
//! check's answers, on fixture repositories and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{git, hold, live_tree_sound, tree_of};

const OLD_CRATES_README: &str = include_str!("../fixtures/check/ported/crates-readme-broken-table.md.txt");

fn t(rows: &[&str]) -> String {
    format!("{}\n", rows.join("\n"))
}

#[test]
fn c112_tracked_md_files_only_one_error_per_finding_with_file_line_and_the_fix() {
    let shapes = [
        t(&["| a | b |", "|:--|--:|", "| `x\\|y` | 2 |", "| 3 | 4 |"]),
        t(&["a | b", "--|--", "1 | 2"]),
        t(&["| a | b |", "|---|---|", "| 1 | 2 |", "- list item"]),
        t(&["| Format | Notes |", "|---|---|", "| CSV `a|b` | delimited |"]),
        t(&["| a | b | c |", "|---|---|---|", "| 1 | 2 |"]),
        t(&["| a | b |", "|---|---|---|", "| 1 | 2 |"]),
        t(&["| a | b |", "|---|---|", "| 1 | 2 |", "text glued to the table"]),
        t(&["| a | b |", "|---|---|", "| 1 | 2"]),
        t(&["|---|---|", "| 1 | 2 |"]),
        t(&["```", "| a | b |", "", "| 1 | 2 |", "```"]),
        t(&["> | a | b |", "> |---|---|", "> | 1 | 2 | 3 |"]),
        "| a | b |\r\n|---|---|\r\n| 1 | 2 | 3 |\r\n".to_string(),
    ];
    let names: Vec<String> = (0..shapes.len()).map(|i| format!("docs/shape-{i:02}.md")).collect();
    let mut files: Vec<(&str, &str)> = names.iter().map(String::as_str).zip(shapes.iter().map(String::as_str)).collect();
    files.extend([
        ("ok.md", "| a |\n|---|\n| 1 |\n"),
        ("docs/bad.md", OLD_CRATES_README),
        ("x.txt", "| a |\n\n| b |\n"),
    ]);
    let d = tree_of(&files);
    std::fs::write(d.path().join("untracked.md"), "| a |\n\n| b |\n").unwrap();
    git(d.path(), &["init", "-q"]);
    let mut tracked: Vec<&str> = files.iter().map(|(p, _)| *p).collect();
    tracked.insert(0, "add");
    git(d.path(), &tracked);
    hold("c112-repository", "C112", d.path());
}

/// ER-33: a folder git cannot read. The JavaScript check answered "not applicable (an export)"; the port is "not measured" with the cause.
#[test]
fn c112_a_folder_git_cannot_read_is_not_measured_where_the_javascript_said_not_applicable() {
    crate::ported::unmeasured(
        "c112-not-git",
        "C112",
        tree_of(&[("a.md", "| a |\n\n| b |\n")]).path(),
        "git rev-parse --show-toplevel",
    );
}

#[test]
fn live_c112_tree_run_is_sound() {
    live_tree_sound("C112");
}
