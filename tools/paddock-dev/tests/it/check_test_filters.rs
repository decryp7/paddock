//! A test never decides which findings it counts or ignores by reading their message text (ER-42, user decision 236, 2026-12-03).
//!
//! The class (ER-21): a typed fact was re-matched as words. C173's live test, C186's fixture tests and then C186's live test (two red
//! nightlies, 9578 and 9661) each filtered the "shrink-only rule is not enforced here" note with `message.contains(..)`; the "grew" match
//! did the same for a growth finding. A finding carries the fact in a field instead: `Finding::base` ([`BaseFinding`]), `outcome`,
//! `severity`, `unwaivable`, or `ci_job_model::Finding::part`, and a test selects on that.
//!
//! What this guard reads: a selecting call (`filter`, `find`, `partition`, `position`, `retain`, `filter_map`, `find_map`, `skip_while`,
//! `take_while`) whose closure tests a `message` with `contains`, `starts_with`, `ends_with`, `matches`, `find`, `==` or `!=`, and a
//! selecting call over a list named `msgs` or `messages` whose closure tests the text. An assertion on the wording the user reads
//! (`assert!(f.message.contains(..))`, `any(..)` over findings) is not a selection and is not flagged. A selection that really is about
//! words (a hand-written parser's error text, a git commit message) carries a `// message-filter: <why>` comment on its line, the line
//! above it, or inside the call.
//!
//! Where it reads: the integration tests (`tests/it`) and the source of the checks, the job model and the gates (`src/check`,
//! `src/ci_job_model.rs`, `src/gates`), the places whose tests handle findings.
//!
//! First green run on the real tree (ER-41): the day it was written, 2026-12-03, branch refactor/check-tests-typed-filters. It blocks from
//! then: the tree has no selection of that kind (the instances it found were fixed in the same change), and the positive control below
//! goes red when the detector goes blind (ER-33). A test is not a `[[report_only]]` register entry (those name checks and CI steps), so
//! there is no 14-day entry to flip.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use regex::Regex;
use std::path::{Path, PathBuf};

/// The comment that allows a selection by words, with the reason after it.
const ALLOW: &str = "message-filter:";

/// The iterator methods that pick or drop items.
const SELECTORS: [&str; 9] = [
    "filter",
    "find",
    "partition",
    "position",
    "retain",
    "filter_map",
    "find_map",
    "skip_while",
    "take_while",
];

/// A closure body that tests a finding's message text.
fn message_test() -> Regex {
    Regex::new(
        r"\bmessage\b\s*(\(\))?\s*(\.(as_str|to_lowercase|trim)\(\))?\s*(\.(contains|starts_with|ends_with|matches|find|eq)\(|[!=]=[^=>])",
    )
    .unwrap()
}

/// A closure body that tests the text of a message list's items (`msgs.iter().filter(|m| m.contains(..))`).
fn list_text_test() -> Regex {
    Regex::new(r"\|\s*&?&?[a-z_]+\s*\|\s*[a-z_]+\s*(\.[a-z_]+\(\))?\s*\.(contains|starts_with|ends_with|matches)\(").unwrap()
}

/// The text of the call whose `(` is at byte `open` of `text`, up to its matching `)`: strings, characters and line comments are skipped
/// when matching brackets, and the text is returned whole.
fn call_span(text: &str, open: usize) -> &str {
    let b = text.as_bytes();
    let (mut depth, mut i) = (0usize, open);
    while i < b.len() {
        match b[i] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return &text[open..=i];
                }
            }
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'\'' if i + 2 < b.len() && (b[i + 2] == b'\'' || (b[i + 1] == b'\\' && i + 3 < b.len() && b[i + 3] == b'\'')) => {
                i += if b[i + 1] == b'\\' { 3 } else { 2 };
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    &text[open..]
}

/// The 1-based line numbers of the selections of `text` that read a finding's message text and carry no allow comment.
fn message_filters(text: &str) -> Vec<usize> {
    let (direct, listed) = (message_test(), list_text_test());
    let message_list = Regex::new(r"\b(msgs|messages)\b").unwrap();
    let lines: Vec<&str> = text.lines().collect();
    let line_of = |at: usize| text[..at].bytes().filter(|c| *c == b'\n').count();
    let mut out = Vec::new();
    for sel in SELECTORS {
        let needle = format!(".{sel}(");
        let mut from = 0;
        while let Some(rel) = text[from..].find(&needle) {
            let at = from + rel;
            from = at + needle.len();
            let span = call_span(text, at + needle.len() - 1);
            let receiver_line = &text[text[..at].rfind('\n').map_or(0, |n| n + 1)..at];
            let over_messages = message_list.is_match(receiver_line);
            if !(direct.is_match(span) || (over_messages && listed.is_match(span))) {
                continue;
            }
            let (first, last) = (line_of(at), line_of(at + span.len()));
            let allowed = (first.saturating_sub(1)..=last).any(|l| lines.get(l).is_some_and(|t| t.contains(ALLOW)));
            if !allowed {
                out.push(first + 1);
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// The `.rs` files under `dir`, sorted (a folder that is not there is not read, and the live test asserts it found some).
fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = read.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for p in entries {
        if paddock_testkit::path::is_dir(&p) {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
}

/// `(file, line)` of every selection by message text under `root` (paddock-dev's own folder), files relative to it.
fn scan(root: &Path) -> Vec<(String, usize)> {
    let mut files = Vec::new();
    rust_files(&root.join("tests/it"), &mut files);
    rust_files(&root.join("src/check"), &mut files);
    rust_files(&root.join("src/gates"), &mut files);
    files.push(root.join("src/ci_job_model.rs"));
    let mut out = Vec::new();
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        // This guard's own samples are the text it must flag.
        if f.ends_with("check_test_filters.rs") {
            continue;
        }
        for line in message_filters(&text) {
            // With `/` between the parts on every OS (Windows joined `tests/it` and the file name with `\`: trial 9795).
            out.push((paddock_testkit::path::text(f.strip_prefix(root).unwrap()), line));
        }
    }
    out
}

/// The forms the class took (and the typed forms that replaced them): each flagged form is flagged, each typed or asserting form is not.
#[test]
fn message_filters_are_found_and_typed_filters_and_assertions_are_not() {
    let flagged = [
        "let n = r.findings.iter().filter(|f| f.message.starts_with(\"new non-Rust\")).count();",
        "let g: Vec<_> = out.findings.iter().filter(|f| f.message.contains(\"the allow list grew\")).collect();",
        "let f = out.findings.iter().find(|f| f.message.contains(self.marker));",
        "let (a, b): (Vec<_>, Vec<_>) = r.findings.iter().partition(|f| f.message == \"x\");",
        "found\n    .iter()\n    .filter(|f| f.message.contains(\"a\") || f.message.contains(\"b\"))\n    .collect::<Vec<_>>();",
        "let grown: Vec<_> = msgs.iter().filter(|m| m.contains(\"the baseline grew\")).collect();",
        "r.findings.iter().filter(|f| f.message.as_str().ends_with(\"x\")).count();",
    ];
    for text in flagged {
        assert_eq!(message_filters(text).len(), 1, "not flagged: {text}");
    }
    let fine = [
        "let g: Vec<_> = out.findings.iter().filter(|f| f.base == Some(BaseFinding::Growth)).collect();",
        "assert!(r.findings.iter().any(|f| f.message.contains(\"cannot look\")));",
        "assert!(r.findings[0].message.contains(\"a disk\"));",
        "let own: Vec<_> = r.findings.iter().filter(|f| f.severity == Severity::Error).collect();",
        "let n = r.findings.iter().filter(|f| f.file == \"a\").map(|f| f.message.clone()).count();",
        "let x = s.iter().filter(|f| f.name == \"message\").count();",
        "let m: Vec<_> = r.findings.iter().filter(|f| f.outcome == Some(Outcome::NotMeasured)).collect();",
        "// r.findings.iter().filter(|f| f.base.is_some()).count(); the string \"message.contains(\" is text\nlet s = \"\";",
    ];
    for text in fine {
        assert!(message_filters(text).is_empty(), "flagged: {text}");
    }
    // The allow comment, on the line, above it or inside the call, with its reason.
    let allowed = [
        "x.iter().filter(|f| f.message.contains(\"a\")).count(); // message-filter: the parser's own error text",
        "// message-filter: a commit message\nx.iter().filter(|f| f.message.contains(\"a\")).count();",
        "x.iter()\n    .filter(|f| {\n        // message-filter: git's text\n        f.message.contains(\"a\")\n    })\n    .count();",
    ];
    for text in allowed {
        assert!(message_filters(text).is_empty(), "the allow comment was not read: {text}");
    }
    // The reported line is the call's.
    assert_eq!(
        message_filters("fn a() {}\nfn b() {\n    x.iter().filter(|f| f.message == \"a\").count();\n}"),
        [3]
    );
}

/// ER-33, the positive control: a planted test file in a fixture tree is found by the tree scan, an allowed one is not, and a tree with
/// no file to read is a failure, so a scan that reads nothing cannot pass.
#[test]
fn the_tree_scan_sees_a_planted_selection_by_message_text() {
    let d = tempfile::tempdir().unwrap();
    let put = |rel: &str, text: &str| {
        let to = d.path().join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    };
    put(
        "tests/it/check_c999.rs",
        "fn t() {\n    let n = r.findings.iter().filter(|f| f.message.contains(\"x\")).count();\n}\n",
    );
    put(
        "src/check/c999.rs",
        "fn t() {\n    // message-filter: x\n    let n = r.findings.iter().filter(|f| f.message.contains(\"x\")).count();\n}\n",
    );
    put(
        "src/gates/ok.rs",
        "fn t() { r.findings.iter().filter(|f| f.base.is_none()).count(); }\n",
    );
    assert_eq!(scan(d.path()), [("tests/it/check_c999.rs".to_string(), 2)]);
    let empty = tempfile::tempdir().unwrap();
    assert!(
        scan(empty.path()).is_empty() && rust_count(empty.path()) == 0,
        "an empty tree has nothing to read; the live test refuses that"
    );
}

fn rust_count(root: &Path) -> usize {
    let mut files = Vec::new();
    rust_files(&root.join("tests/it"), &mut files);
    rust_files(&root.join("src/check"), &mut files);
    files.len()
}

/// The real tree: no test of the checks, the job model or the gates picks findings by their message text.
#[test]
fn live_check_tests_do_not_filter_findings_by_message_text() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(rust_count(root) > 100, "the scan found no test files: {}", rust_count(root));
    let found = scan(root);
    assert!(
        found.is_empty(),
        "these tests select findings by their message text; carry the fact in a typed field of the finding (`Finding::base`, `outcome`, \
         `severity`, `ci_job_model::Part`) and select on it (ER-42), or mark a selection that is about words with `// {ALLOW} <why>`: {found:?}"
    );
}
