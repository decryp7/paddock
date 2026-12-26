//! A landing run of its own diff is the base only for a landing and a push to main (decision 884 of 2026-12-22; ER-21, ER-22).
//!
//! The class: the strict answer ("a complete run") and the wider one ("or a green landing run of its own diff") were one function whose
//! flag a caller could turn by accident; a tag, a release or the nightly's hint that took the wider one would count a smoke set as a
//! full test. The wider search is `ci_runs::green::find_landing_base_in` (and `find_landing_base_over`), a name of its own, and only the
//! files in [`READERS`] may call it: the planner's base (`plan_cmd.rs`, which the landing dispatch calls too) and a push's reuse
//! (`ci_runs/reuse.rs`). A new reader needs the user, and the list only shrinks.
//!
//! The positive control below goes red when the scan goes blind (ER-33).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

/// Where the wider search is defined, and the files that may call it.
const DEFINED_IN: &str = "tools/paddock-dev/src/ci_runs/green.rs";
const READERS: &[&str] = &["tools/paddock-dev/src/plan_cmd.rs", "tools/paddock-dev/src/ci_runs/reuse.rs"];

fn production_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = read.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for p in entries {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        if paddock_testkit::path::is_dir(&p) {
            if name != "tests" {
                production_files(&p, out);
            }
        } else if name.ends_with(".rs")
            && name != "tests.rs"
            && !name.starts_with("tests_")
            && !name.ends_with("_tests.rs")
            && name != "replay.rs"
        {
            out.push(p);
        }
    }
}

/// Whether production code (test items blanked, comments skipped) names the wider search.
fn calls_the_landing_search(text: &str) -> bool {
    paddock_dev::check::lex::rust::production_lines(text)
        .iter()
        .any(|l| !l.trim_start().starts_with("//") && l.contains("find_landing_base_"))
}

fn callers(repo: &Path) -> Vec<String> {
    let mut files = Vec::new();
    production_files(&repo.join("tools/paddock-dev/src"), &mut files);
    files
        .into_iter()
        .filter(|f| std::fs::read_to_string(f).is_ok_and(|t| calls_the_landing_search(&t)))
        .map(|f| paddock_testkit::path::text(f.strip_prefix(repo).unwrap()))
        .collect()
}

#[test]
fn only_the_planner_and_the_pushs_reuse_take_a_landing_run_as_a_base() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let found = callers(&repo);
    let outside: Vec<&String> = found
        .iter()
        .filter(|f| f.as_str() != DEFINED_IN && !READERS.contains(&f.as_str()))
        .collect();
    assert!(
        outside.is_empty(),
        "these files take a landing run as a base: {outside:?}. A tag, a release, the nightly and the verdict's hint need a complete run \
         (`green::find_base_in`); only the landing dispatch and the push (`plan_cmd.rs`, `reuse.rs`) may call `find_landing_base_*`."
    );
    for r in READERS {
        assert!(
            found.iter().any(|f| f == r),
            "{r} no longer calls the landing search: delete its line from READERS"
        );
    }
}

#[test]
fn the_scan_sees_a_call_and_not_a_comment_or_a_test() {
    assert!(calls_the_landing_search("fn a() { green::find_landing_base_in(c); }\n"));
    assert!(!calls_the_landing_search("// find_landing_base_in is documented here\nfn a() {}\n"));
    assert!(!calls_the_landing_search(
        "#[cfg(test)]\nmod t {\n    fn a() { find_landing_base_in(c); }\n}\n"
    ));
}
