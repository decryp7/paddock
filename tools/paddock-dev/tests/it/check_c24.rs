//! C24 (documentation images are reviewed, and the review matches the current image), ported from the JavaScript host (decision 371): the
//! Rust check against the JavaScript check's answers, on the cases of the JavaScript test and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#[cfg(unix)]
use crate::ported::{blind, unreadable_or_skip};
use crate::ported::{hold, live_tree_sound, rust_answer, tree_of};
use paddock_dev::check::c24::parse_reviewed;
use sha2::{Digest, Sha256};

fn sha(s: &str) -> String {
    Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn row(name: &str, content: &str, who: &str, date: &str) -> String {
    format!("| {name} | {} | {who} | {date} |", sha(content))
}

fn reviewed(rows: &[String]) -> String {
    format!(
        "# Reviewed\n\n| Image | SHA-256 | Reviewer | Date |\n|---|---|---|---|\n{}\n",
        rows.join("\n")
    )
}

const A: &str = "image a";
const B: &str = "image b";

/// The good tree as `(path, text)` pairs; a test replaces or drops entries.
fn good() -> Vec<(String, String)> {
    vec![
        ("docs/screenshots/dark/a.png".into(), A.into()),
        ("docs/screenshots/light/b.png".into(), B.into()),
        (
            "docs/screenshots/hashes.json".into(),
            format!(r#"{{"dark/a.png":"{}","light/b.png":"{}"}}"#, sha(A), sha(B)),
        ),
        (
            "docs/screenshots/REVIEWED.md".into(),
            reviewed(&[
                row("dark/a.png", A, "Ada", "2026-10-25"),
                row("light/b.png", B, "Ada", "2026-10-25"),
            ]),
        ),
    ]
}

fn with(mut files: Vec<(String, String)>, path: &str, text: Option<&str>) -> Vec<(String, String)> {
    files.retain(|(p, _)| p != path);
    if let Some(t) = text {
        files.push((path.to_string(), t.to_string()));
    }
    files
}

fn held(case: &str, files: &[(String, String)]) {
    let refs: Vec<(&str, &str)> = files.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    hold(case, "C24", tree_of(&refs).path());
}

#[test]
fn c24_hashes_and_reviews_that_match_pass_and_no_images_is_fine() {
    held("c24-good", &good());
    held("c24-no-images", &[("README.md".into(), "x".into())]);
}

#[test]
fn c24_a_changed_image_fails_the_hash_and_the_review() {
    held("c24-changed", &with(good(), "docs/screenshots/dark/a.png", Some("regenerated")));
}

#[test]
fn c24_missing_manifest_entry_review_and_files() {
    held(
        "c24-no-entry",
        &with(
            good(),
            "docs/screenshots/hashes.json",
            Some(&format!(r#"{{"dark/a.png":"{}"}}"#, sha(A))),
        ),
    );
    held(
        "c24-no-review-row",
        &with(
            good(),
            "docs/screenshots/REVIEWED.md",
            Some(&reviewed(&[row("dark/a.png", A, "Ada", "2026-10-25")])),
        ),
    );
    held("c24-no-reviewed-file", &with(good(), "docs/screenshots/REVIEWED.md", None));
    held("c24-no-hashes-file", &with(good(), "docs/screenshots/hashes.json", None));
}

#[test]
fn c24_a_row_without_reviewer_or_date_a_stale_row_a_stale_entry_and_a_manifest_that_is_not_an_object() {
    held(
        "c24-row-incomplete",
        &with(
            good(),
            "docs/screenshots/REVIEWED.md",
            Some(&reviewed(&[
                row("dark/a.png", A, "", "2026-10-25"),
                row("light/b.png", B, "Ada", "yesterday"),
            ])),
        ),
    );
    held(
        "c24-stale-row",
        &with(
            good(),
            "docs/screenshots/REVIEWED.md",
            Some(&reviewed(&[
                row("dark/a.png", A, "Ada", "2026-10-25"),
                row("light/b.png", B, "Ada", "2026-10-25"),
                row("gone.png", A, "Ada", "2026-10-25"),
            ])),
        ),
    );
    held(
        "c24-stale-entry",
        &with(
            good(),
            "docs/screenshots/hashes.json",
            Some(&format!(
                r#"{{"dark/a.png":"{}","light/b.png":"{}","old.png":"x"}}"#,
                sha(A),
                sha(B)
            )),
        ),
    );
    held("c24-manifest-array", &with(good(), "docs/screenshots/hashes.json", Some("[]")));
}

#[test]
fn c24_a_manifest_that_is_not_json_is_one_error_in_the_parsers_own_words() {
    // Not held to the JavaScript host: V8 and serde_json word a syntax error differently (only the leading words are shared).
    let d = tree_of(&[
        ("docs/screenshots/dark/a.png", A),
        ("docs/screenshots/hashes.json", "{ nope"),
        (
            "docs/screenshots/REVIEWED.md",
            &reviewed(&[row("dark/a.png", A, "Ada", "2026-10-25")]),
        ),
    ]);
    let r = rust_answer("C24", d.path(), "fixture");
    let f = r["findings"].as_array().unwrap();
    // As in the JavaScript check, the unreadable manifest stays empty, so the image also has no entry.
    assert_eq!(f.len(), 2, "{f:?}");
    assert_eq!(f[0]["file"], "docs/screenshots/hashes.json");
    assert!(f[0]["message"].as_str().unwrap().starts_with("cannot be read: "), "{f:?}");
    assert_eq!(f[1]["message"], "has no entry in hashes.json");
}

#[test]
fn c24_diagrams_under_docs_images_need_only_the_review_row() {
    let ok = vec![
        ("docs/images/d.svg".to_string(), "<svg/>".to_string()),
        (
            "docs/images/REVIEWED.md".to_string(),
            reviewed(&[row("d.svg", "<svg/>", "Ada", "2026-10-25")]),
        ),
    ];
    held("c24-diagram-good", &ok);
    held("c24-diagram-unreviewed", &[("docs/images/d.svg".into(), "<svg/>".into())]);
}

#[test]
fn c24_captured_outside_images_need_the_review_row_but_no_manifest_entry() {
    let dialog = "docs/screenshots/os/dialog.png";
    let mut files = with(good(), dialog, Some(A));
    files = with(
        files,
        "docs/screenshots/REVIEWED.md",
        Some(&reviewed(&[
            row("dark/a.png", A, "Ada", "2026-10-25"),
            row("light/b.png", B, "Ada", "2026-10-25"),
            row("os/dialog.png", A, "Ada", "2026-10-25"),
        ])),
    );
    let config = |list: &str| format!(r#"{{"capturedOutside":{list}}}"#);
    held("c24-outside-not-listed", &files);
    held(
        "c24-outside-folder",
        &with(
            files.clone(),
            "paddock.conformance.json",
            Some(&config(
                r#"[{"path":"docs/screenshots/os/","reason":"a real OS dialog, captured by hand"}]"#,
            )),
        ),
    );
    held(
        "c24-outside-no-reason",
        &with(
            files.clone(),
            "paddock.conformance.json",
            Some(&config(r#"[{"path":"docs/screenshots/os/","reason":" "}]"#)),
        ),
    );
    let no_row = with(
        files,
        "docs/screenshots/REVIEWED.md",
        Some(&reviewed(&[
            row("dark/a.png", A, "Ada", "2026-10-25"),
            row("light/b.png", B, "Ada", "2026-10-25"),
        ])),
    );
    held(
        "c24-outside-no-row",
        &with(
            no_row,
            "paddock.conformance.json",
            Some(&config(
                r#"[{"path":"docs/screenshots/os/dialog.png","reason":"a real OS dialog"}]"#,
            )),
        ),
    );
}

#[test]
fn c24_checks_the_folders_named_in_screenshot_dirs() {
    let base = vec![
        ("ui/docs/screenshots/dark/a.png".to_string(), A.to_string()),
        (
            "ui/docs/screenshots/hashes.json".to_string(),
            format!(r#"{{"dark/a.png":"{}"}}"#, sha(A)),
        ),
        ("ui/docs/screenshots/REVIEWED.md".to_string(), reviewed(&[])),
    ];
    let dirs = r#"{"screenshotDirs":["ui/docs/screenshots"]}"#;
    held("c24-dirs-unreviewed", &with(base.clone(), "paddock.conformance.json", Some(dirs)));
    let reviewed_ok = with(
        base.clone(),
        "ui/docs/screenshots/REVIEWED.md",
        Some(&reviewed(&[row("dark/a.png", A, "Ada", "2026-10-25")])),
    );
    held("c24-dirs-good", &with(reviewed_ok.clone(), "paddock.conformance.json", Some(dirs)));
    held("c24-dirs-not-set", &with(base, "paddock.conformance.json", Some("{}")));
}

#[test]
fn parse_reviewed_reads_rows_ignores_headers_and_malformed_rows_lowercases_and_the_last_row_wins() {
    let text = format!(
        "| Image | SHA-256 |\n|---|---|\n| a.png | {} | Ada | 2026-10-25 |\n| a.png | {} | Bo | 2026-10-26 |\n| x | short | y | z |\n",
        "A".repeat(64),
        "b".repeat(64)
    );
    let rows = parse_reviewed(Some(&text));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].reviewer, "Bo");
    assert!(parse_reviewed(None).is_empty());
    let quoted = parse_reviewed(Some(&format!("| `a.png` | {} | Ada | 2026-10-25 |", "a".repeat(64))));
    assert_eq!(quoted[0].hash, "a".repeat(64));
}

// ER-33: an image, manifest or review list that is there but cannot be read is `not measured` (the JavaScript check threw, or took the file
// for a missing one); recorded as deliberate differences in recorded/<case>.json.
#[cfg(unix)]
fn blind_case(case: &str, path: &str) {
    let files = good();
    let refs: Vec<(&str, &str)> = files.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    let d = tree_of(&refs);
    unreadable_or_skip!(d.path(), path);
    blind(case, "C24", d.path());
}

#[cfg(unix)]
#[test]
fn c24_an_unreadable_image_is_not_measured_not_a_wrong_hash() {
    blind_case("c24-blind-unreadable-image", "docs/screenshots/dark/a.png");
}

#[cfg(unix)]
#[test]
fn c24_an_unreadable_manifest_is_not_measured_not_missing() {
    blind_case("c24-blind-unreadable-manifest", "docs/screenshots/hashes.json");
}

#[cfg(unix)]
#[test]
fn c24_an_unreadable_review_list_is_not_measured_not_missing() {
    blind_case("c24-blind-unreadable-reviewed", "docs/screenshots/REVIEWED.md");
}

#[test]
fn live_c24_tree_run_is_sound() {
    live_tree_sound("C24");
}

/// ER-27: a hash mismatch on a text image that holds CRLF names it. A checkout writes LF everywhere (`.gitattributes`), so a CRLF
/// copy is the checkout's doing, not an edit; the message says whether the review matches once the line endings are LF. This case has
/// no JavaScript twin (the JavaScript check only said "changed").
#[test]
fn c24_a_changed_hash_names_crlf_line_endings_and_whether_lf_matches_the_review() {
    let lf = "<svg>\n<g/>\n</svg>\n";
    let crlf = lf.replace('\n', "\r\n");
    let review = reviewed(&[row("a.svg", lf, "Ada", "2026-10-25")]);
    let message = |image: &str| {
        let d = tree_of(&[("docs/images/a.svg", image), ("docs/images/REVIEWED.md", &review)]);
        let a = rust_answer("C24", d.path(), "fixture");
        let findings = a["findings"].as_array().unwrap();
        assert_eq!(findings.len(), 1, "{a}");
        findings[0]["message"].as_str().unwrap().to_string()
    };
    let m = message(&crlf);
    assert!(m.contains("CRLF") && m.contains("matches the review with LF"), "{m}");
    let edited = message("<svg>\r\n<g id='x'/>\r\n</svg>\r\n");
    assert!(edited.contains("CRLF") && !edited.contains("matches the review"), "{edited}");
    let plain = message("<svg>\n<g id='x'/>\n</svg>\n");
    assert!(!plain.contains("CRLF"), "{plain}");
}

/// ER-27: in a git work tree the CRLF note also says what git reports for the image and the settings that decide line endings, read for
/// that one file only (a whole-tree `--eol` over a partial clone fetches every missing blob).
#[test]
fn c24_a_crlf_image_in_a_work_tree_gets_gits_own_words_and_settings() {
    let lf = "<svg>\n<g/>\n</svg>\n";
    let review = reviewed(&[row("a.svg", lf, "Ada", "2026-10-25")]);
    let d = tree_of(&[("docs/images/a.svg", lf), ("docs/images/REVIEWED.md", &review)]);
    crate::ported::git(d.path(), &["init", "-q"]);
    crate::ported::git(d.path(), &["add", "-A"]);
    crate::ported::git(d.path(), &["commit", "-q", "-m", "x"]);
    std::fs::write(d.path().join("docs/images/a.svg"), lf.replace('\n', "\r\n")).unwrap();
    let a = rust_answer("C24", d.path(), "fixture");
    let message = a["findings"][0]["message"].as_str().unwrap().to_string();
    assert!(message.contains("git says `i/lf") && message.contains("w/crlf"), "{message}");
    assert!(message.contains("settings:"), "{message}");
}
