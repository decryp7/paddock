//! C169: a file is written whole through `paddock_env::write_atomic`, never by a hand-written "write a temporary file, then rename"
//! (user decision 2026-11-25; the ER-21 class: two writers that shared one temporary name lost data twice, Spotter's avatar
//! `write_atomic` with `path.with_extension("tmp")` and the pre-push reuse store). `paddock_env::write_atomic` (and
//! `write_atomic_created` where the caller creates the file, for a mode or a security descriptor) names its temporary file with a
//! per-process counter, flushes it, renames it and removes it on failure, so concurrent writers never share one.
//!
//! Flagged, in Rust production code (test items are not read; comments and string insides are masked) outside `crates/paddock-env/`:
//! a `rename(` call (`std::fs::rename`, `fs::rename`, `tokio::fs::rename`) whose first argument is a name that says it is a temporary
//! file: `tmp`, `temp` or a name made of them (`tmp_path`, `self.tmp`, `temp_file`). Streaming writers (`.part` downloads, a zip or a
//! segment written in pieces), directory moves and rotations name their source `part`, `staging`, `aside` and so on and are not
//! flagged; a site that is fine anyway (a rename used as a lock claim) carries `// conformance: write-atomic — <why>` on its line or
//! the line above.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C169-write-atomic.mjs`, retired with decision 371): its answers are recorded
//! in `tests/fixtures/check/recorded/c169-*.json` and `tests/it/check_c169.rs` holds this check to them. Blocking (ER-41): the JavaScript
//! check's first green run was CI trial 9999.

use super::finding::Finding;
use super::jsre::rx;
use super::lex::rust::{mask, without_test_items};
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use std::sync::LazyLock;

const RULE: u32 = 55;
const FIX: &str = "Write the bytes with `paddock_env::write_atomic(path, bytes, private)` (a temporary name of its own per write, flushed, renamed, removed on failure), or `paddock_env::write_atomic_created` when the file needs a mode or a security descriptor; `From<EnvError> for std::io::Error` keeps an io::Result. A site that is fine carries `// conformance: write-atomic — <why>`.";

static WAIVER: LazyLock<Regex> = LazyLock::new(|| rx(r"conformance:\s*write-atomic\s*[—–-]+\s*\S[^\n\r\u{2028}\u{2029}]{2,}"));
static SKIP_PATH: LazyLock<Regex> = LazyLock::new(|| {
    rx(
        r"(?:^|/)(?:target|vendor)/|(?:^|/)fixtures?/|^crates/paddock-env/|(?:^|/)(?:tests|benches|examples)/.+\.rs$|(?:^|/)tests\.rs$|_tests?\.rs$|^apps/debrief/docs/research/",
    )
});
/// `rename(` after an optional path (`std::fs::`, `fs::`, `tokio::fs::`), then the first argument. The JavaScript pattern starts with
/// `(?<![\w.])`; the regex crate has no look-behind, so [`sites`] looks at the character before the match.
static SITE: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:(?:std|tokio)::)?(?:fs::)?rename\s*\(\s*&?\s*(?:self\.)?([A-Za-z_]\w*)\b"));
static TEMPORARY: LazyLock<Regex> = LazyLock::new(|| rx(r"^(?:tmp|temp)(?:_\w+|\d*)$|^\w+_(?:tmp|temp)$"));

/// The 1-based lines of the temporary-file renames of one file (empty for a file that is not Rust production code).
pub fn sites(text: &str, file: &str) -> Vec<usize> {
    if !file.ends_with(".rs") || SKIP_PATH.is_match(file) {
        return Vec::new();
    }
    let masked = without_test_items(&mask(text));
    let lines: Vec<&str> = text.split('\n').collect();
    let waived = |n: usize| n >= 1 && lines.get(n - 1).is_some_and(|l| WAIVER.is_match(l));
    let mut out: Vec<usize> = Vec::new();
    for m in SITE.captures_iter(&masked) {
        let whole = m.get(0).map_or(0, |w| w.start());
        if masked[..whole]
            .chars()
            .next_back()
            .is_some_and(|c| c == '.' || c == '_' || c.is_ascii_alphanumeric())
        {
            continue;
        }
        if !m.get(1).is_some_and(|n| TEMPORARY.is_match(n.as_str())) {
            continue;
        }
        let line = masked[..whole].matches('\n').count() + 1;
        if waived(line) || waived(line - 1) || out.contains(&line) {
            continue;
        }
        out.push(line);
    }
    out
}

/// The check.
pub struct C169;

impl Check for C169 {
    fn id(&self) -> &'static str {
        "C169"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "A file is written whole through paddock_env::write_atomic, never a hand-written temporary file and rename"
    }

    fn mode(&self) -> super::Mode {
        super::Mode::Gate
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "crates/a/src/lib.rs",
                    "fn save(tmp: &Path, to: &Path) {\n    std::fs::rename(&tmp, to).unwrap();\n    // conformance: write-atomic — a lock claim\n    fs::rename(tmp, to).unwrap();\n    fs::rename(part, to).unwrap();\n}\n",
                ),
                ("crates/paddock-env/src/lib.rs", "fn w(tmp: &Path) { fs::rename(tmp, to); }\n"),
            ],
            expect: vec![("crates/a/src/lib.rs", 2)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut findings = Vec::new();
        let mut probes = 0;
        for f in ctx.files().iter() {
            if !f.ends_with(".rs") {
                continue;
            }
            let Ok(text) = ctx.read_needed(f) else { continue };
            probes += 1;
            if !text.contains("rename") {
                continue;
            }
            for line in sites(&text, f) {
                findings.push(Finding::error(
                    "C169",
                    RULE,
                    f,
                    line,
                    "renames a temporary file over its target by hand: writers that share the temporary name lose data (Spotter avatar, the pre-push reuse store)",
                    FIX,
                ));
            }
        }
        CheckOutput {
            findings,
            probes,
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{probes} Rust files read"),
            },
        }
    }
}
