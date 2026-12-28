//! The repository files that tools of paddock-dev read and write, named once (rule 40, ER-22): the register of the CI dispatch
//! guards, the fix-item home and the test-cache configuration. They live in the repo layer, beside [`crate::run_scope::REGISTER`], so the check that lists the registers tools write (C177) and the ci modules that write them
//! read the same constants and neither points up at the other.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

/// The fix-item home: the lessons file of the repository.
pub const LESSONS: &str = "docs/lessons.md";

/// The test-cache configuration, repository-relative.
pub const TEST_CACHE: &str = "docs/test-cache.toml";

/// The register of kept build, cache and scratch folders ([`crate::kept_folders`]), repository-relative.
pub const KEPT_FOLDERS: &str = "docs/kept-folders.toml";

/// The register of rule 54's accepted reds and dispatch order ([`crate::ci_runs::rule54`]), repository-relative.
pub const RULE54: &str = "docs/ci-rule54.toml";

/// `text` (the lessons file) with `entry` added at the end, the one way a tool adds an entry to [`LESSONS`]: after a paragraph the bullet gets its blank line, after another bullet it continues the list.
pub fn append_entry(text: &str, entry: &str) -> String {
    let mut out = text.to_string();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    let last = text.trim_end().lines().last().unwrap_or("");
    if !(last.starts_with("- ") || last.starts_with("  ")) {
        out.push('\n');
    }
    out.push_str(entry);
    out
}
