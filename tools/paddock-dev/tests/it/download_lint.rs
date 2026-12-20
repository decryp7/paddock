//! No tracked source passes `--retry` to curl (docs/lessons.md, "A tool's exit code changed with the OS"): the macOS 27.3 curl exits 0
//! after a FAILED transfer when `--retry N` is given and the error is not one it retries, so a download read a failure as a success.
//! Downloads go through `paddock_dev::download::fetch` (Rust) or a small bounded loop that also checks the file exists (shell).
//!
//! Read: every tracked file outside the docs, the recorded fixtures and goldens (they quote old text) and this file. A line that is not a
//! comment and holds the flag `--retry` (or `--retry-delay`, `--retry-all-errors`, ... which only act with it) is a finding.
//! Lexical by design: a flag assembled from pieces is not seen. No list of exceptions (ER-41).
#![allow(clippy::unwrap_used)]
use std::path::Path;

/// Whether `line` passes a curl retry setting: the flag `--retry...` at a word start (after a space, quote, bracket, comma, `(` or `=`),
/// or a curl config line `retry = N` (or `retry-delay =`, ...), or `curl_config::line("retry...`. A comment line is not one; a shell
/// `case` arm that starts with `*)` is code, not a block-comment star.
pub fn passes_retry(path: &str, line: &str) -> bool {
    let t = line.trim_start();
    let comment = t.starts_with('#') || t.starts_with("//") || (t.starts_with('*') && !t.starts_with("*)"));
    if comment {
        return false;
    }
    let flag = line.match_indices("--retry").any(|(at, _)| {
        let before = line[..at].chars().next_back();
        before.is_none_or(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '[' | ',' | '(' | '=' | '`'))
    });
    // `retry = x` is a curl setting only in a curl config file (`.curlrc`, `curl.cfg`, a file with `curl` in its name); in code, shell,
    // YAML or TOML it is a variable (`retry=0`, `retryable = true`).
    let name = path.rsplit('/').next().unwrap_or(path);
    let curl_config = name.contains("curl") || name.ends_with(".cfg") || name.ends_with(".conf");
    let config = curl_config
        && t.strip_prefix("retry").is_some_and(|rest| {
            let rest = rest.trim_start_matches(|c: char| c.is_ascii_alphabetic() || c == '-');
            rest.trim_start().starts_with('=')
        });
    flag || config || line.contains("line(\"retry")
}

fn in_scope(path: &str) -> bool {
    if path.ends_with("tests/it/download_lint.rs") || path.contains("/tests/fixtures/") || path.contains("/tests/golden/") {
        return false;
    }
    // The docs are read where code lives in them: scripts. `package.json` holds scripts too; other JSON, locks and prose do not.
    if path.starts_with("docs/") {
        return path.ends_with(".mjs") || path.ends_with(".sh");
    }
    !(path.ends_with(".lock") || (path.ends_with(".json") && !path.ends_with("package.json")) || path.ends_with(".md"))
}

#[test]
fn the_lint_sees_every_form_of_the_flag_and_not_a_comment() {
    for yes in [
        r#"curl -fsSL --retry 3 -o "$f" "$u""#,
        r#"        .args(["-fsSL", "--retry", "3", "-o"])"#,
        r#"curl --connect-timeout 5 --retry-delay 2 -o x y"#,
        r#"run: curl -fsSL --retry 3"#,
        r#"x=$(curl (--retry 3 -o a b)"#,
        r#"OPTS=--retry"#,
        r#"  *) curl --retry 3 -o a b ;;"#,
        r#"    crate::curl_config::line("retry", "3"),"#,
    ] {
        assert!(passes_retry("x.sh", yes), "{yes}");
    }
    for no in [
        "# No `curl --retry`: the macOS 27.3 curl exits 0",
        "//! why not `--retry`",
        r#"let x = "--no-retry-anything";"#,
        "curl -fsSL -o x y",
        " * a block comment line about --retry",
        "let retry_count = 3;",
        "retry the download",
    ] {
        assert!(!passes_retry("x.sh", no), "{no}");
    }
}

#[test]
fn a_retry_assignment_in_source_code_is_not_a_curl_setting() {
    assert!(!passes_retry("a.ts", "  retry = vi.fn();"));
    assert!(!passes_retry("a.rs", "            retry = None;"));
    assert!(passes_retry("curlrc", "retry = 3"));
    assert!(passes_retry("home/.curlrc", "retry-delay = 2"));
    for innocent in ["retry=0", "retry=$((retry+1))", "retryable = true"] {
        for file in ["x.sh", "a.yml", "Cargo.toml"] {
            assert!(!passes_retry(file, innocent), "{file}: {innocent}");
        }
    }
}

/// The positive control on a real input: the lint finds the flag in the text of a file as it was before the fix (ER-33).
#[test]
fn the_lint_finds_the_flag_in_a_whole_file_and_the_tree_has_none() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    // The control on a real file's old text: ci-image/fetch-verified.sh as it was before 3091485e45 held `--retry 3 --retry-delay 2`.
    match paddock_dev::git::Git::new(&root).bytes(&["show", "3091485e45^:ci-image/fetch-verified.sh"]) {
        Ok(old) => assert_eq!(
            String::from_utf8_lossy(&old)
                .lines()
                .filter(|l| passes_retry("ci-image/fetch-verified.sh", l))
                .count(),
            1,
            "the control must see the old line"
        ),
        Err(e) => paddock_testkit::not_measured::record(
            env!("CARGO_PKG_NAME"),
            &format!("the control file's old text is not in this clone: {e:?}"),
            "fetch the full history (`git fetch --unshallow`)",
        ),
    }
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
            if passes_retry(f, l) {
                found.push(format!("{f}:{}", n + 1));
            }
        }
    }
    assert!(
        found.is_empty(),
        "curl `--retry` exits 0 after a failed transfer on macOS 27.3; use `paddock_dev::download::fetch` or the bounded loop of .gitea/actions/setup-rust/action.yml: {found:?}"
    );
}
