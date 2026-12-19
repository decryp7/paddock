//! No tracked source passes `--retry` to curl (docs/lessons.md, "A tool's exit code changed with the OS"): the macOS 27.3 curl exits 0
//! after a FAILED transfer when `--retry N` is given and the error is not one it retries, so a download read a failure as a success.
//! Downloads go through `paddock_dev::download::fetch` (Rust) or a small bounded loop that also checks the file exists (shell).
//!
//! Read: every tracked file outside the docs, the recorded fixtures and goldens (they quote old text) and this file. A line that is not a
//! comment and holds the flag `--retry` (or `--retry-delay`, `--retry-all-errors`, ... which only act with it) is a finding.
//! Lexical by design: a flag assembled from pieces is not seen. No list of exceptions (ER-41).
#![allow(clippy::unwrap_used)]
use std::path::Path;

/// Whether `line` passes a `--retry...` flag: a non-comment line with the flag at a word start.
pub fn passes_retry(line: &str) -> bool {
    let t = line.trim_start();
    if t.starts_with('#') || t.starts_with("//") || t.starts_with('*') {
        return false;
    }
    line.match_indices("--retry").any(|(at, _)| {
        let before = line[..at].chars().next_back();
        before.is_none_or(|c| c.is_whitespace() || c == '"' || c == '\'' || c == '[' || c == ',')
    })
}

fn in_scope(path: &str) -> bool {
    !(path.starts_with("docs/")
        || path.contains("/tests/fixtures/")
        || path.contains("/tests/golden/")
        || path.ends_with("tests/it/download_lint.rs")
        || path.ends_with(".lock")
        || path.ends_with(".json")
        || path.ends_with(".md"))
}

#[test]
fn the_lint_sees_every_form_of_the_flag_and_not_a_comment() {
    for yes in [
        r#"curl -fsSL --retry 3 -o "$f" "$u""#,
        r#"        .args(["-fsSL", "--retry", "3", "-o"])"#,
        r#"curl --connect-timeout 5 --retry-delay 2 -o x y"#,
        r#"run: curl -fsSL --retry 3"#,
    ] {
        assert!(passes_retry(yes), "{yes}");
    }
    for no in [
        "# No `curl --retry`: the macOS 27.3 curl exits 0",
        "//! why not `--retry`",
        r#"let x = "--no-retry-anything";"#,
        "curl -fsSL -o x y",
    ] {
        assert!(!passes_retry(no), "{no}");
    }
}

/// The positive control on a real input: the lint finds the flag in the text of a file as it was before the fix (ER-33).
#[test]
fn the_lint_finds_the_flag_in_a_whole_file_and_the_tree_has_none() {
    let old = "set -eu\ndl=$(mktemp -d)\ncurl -fsSL --retry 3 -o \"$dl/a\" \"$url\"\n";
    assert_eq!(old.lines().filter(|l| passes_retry(l)).count(), 1);
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let files = paddock_dev::git::Git::new(&root).paths(&["ls-files", "-z"]);
    let Ok(files) = files else {
        paddock_testkit::not_measured::record(env!("CARGO_PKG_NAME"), "git ls-files failed", "run the test inside a checkout");
        return;
    };
    assert!(files.len() > 100, "the control: the tracked list is read ({} files)", files.len());
    let mut found = Vec::new();
    for f in files.iter().filter(|f| in_scope(f)) {
        let Ok(text) = std::fs::read_to_string(root.join(f)) else {
            continue;
        };
        for (n, l) in text.lines().enumerate() {
            if passes_retry(l) {
                found.push(format!("{f}:{}", n + 1));
            }
        }
    }
    assert!(
        found.is_empty(),
        "curl `--retry` exits 0 after a failed transfer on macOS 27.3; use `paddock_dev::download::fetch` or the bounded loop of .gitea/actions/setup-rust/action.yml: {found:?}"
    );
}
