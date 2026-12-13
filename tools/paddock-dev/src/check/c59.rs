//! C59: an app that wires the shared updater says how it installs (rule 40 / ER-21: a recurring bug class gets a mechanism and a check).
//! Pitcrew 1.1 built its `UpdatesBuilder` with a public key and no `.installer(..)`: the update downloaded, then "Restart to update"
//! failed with "this build has no installer" and "Install when the app quits" recorded a failed install the user met at the next start.
//! The builder refuses (at the app's start) one that says neither `.installer(..)` nor `.no_install()`; this check is the static half.
//! In the production Rust of an app's `src-tauri/`, a file that calls `UpdatesBuilder::new(` must also call `.installer(` or `.no_install(`.
//! Not looked at: comments, strings, `tests/`, benches and every `#[cfg(test)]` item.
//!
//! It matches WHOLE FILES, not builders. Known limits: a file with two builders passes when either one declares; a builder made in one
//! file and finished in another is judged in the file that calls `UpdatesBuilder::new(` only; a macro that expands to the call or to
//! `.installer(` is not seen; `use ... as` renames of the type are not followed. The runtime refusal (`InstallError::InstallerUndeclared`)
//! is the net under these.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C59-updater-installer.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c59-*.json` and `tests/it/check_c59.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::{LineIndex, rx};
use super::lex::rust::{mask, without_test_items};
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use std::sync::LazyLock;

static SRC_TAURI: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|/)src-tauri/.*\.rs$"));
static TEST_FILE: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|/)(?:tests?|benches)(?:\.rs$|/)"));
static NEW: LazyLock<Regex> = LazyLock::new(|| rx(r"\bUpdatesBuilder::new\s*\("));
static DECLARES: LazyLock<Regex> = LazyLock::new(|| rx(r"\.\s*(?:installer|no_install)\s*\("));

/// The line of a `UpdatesBuilder::new(` in the production part of `source` that has neither `.installer(` nor `.no_install(`, or `None`.
pub fn updater_installer_problem(source: &str) -> Option<usize> {
    let masked = without_test_items(&mask(source));
    let first = NEW.find(&masked)?;
    if DECLARES.is_match(&masked) {
        return None;
    }
    Some(LineIndex::new(&masked).line(first.start()))
}

/// The check.
pub struct C59;

impl Check for C59 {
    fn id(&self) -> &'static str {
        "C59"
    }

    fn rule(&self) -> u32 {
        40
    }

    fn title(&self) -> &'static str {
        "Every app that wires the shared updater says how it installs"
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                ("apps/a/src-tauri/src/lib.rs", "fn a() {}\nlet u = UpdatesBuilder::new(app, key);\n"),
                (
                    "apps/b/src-tauri/src/lib.rs",
                    "let u = UpdatesBuilder::new(app, key).no_install();\n",
                ),
                ("apps/c/src-tauri/tests/it.rs", "let u = UpdatesBuilder::new(app, key);\n"),
            ],
            expect: vec![("apps/a/src-tauri/src/lib.rs", 2)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut out = Vec::new();
        let mut probes = 0;
        let mut unread: Vec<String> = Vec::new();
        for f in ctx.files().iter() {
            if !SRC_TAURI.is_match(f) || TEST_FILE.is_match(f) {
                continue;
            }
            let Some(text) = ctx.read(f) else {
                unread.push(f.to_string());
                continue;
            };
            if !text.contains("UpdatesBuilder") {
                continue;
            }
            probes += 1;
            if let Some(line) = updater_installer_problem(&text) {
                out.push(Finding::error(
                    "C59",
                    40,
                    f,
                    line,
                    "UpdatesBuilder::new(..) without .installer(..) or .no_install(): an update is downloaded but \"Restart to update\" fails with \"this build has no installer\"",
                    "Add `.installer(Arc::new(paddock_updater::tauri::PluginInstaller::new(app.clone(), key)))` (feature `install`), or `.no_install()` for a build that only notifies.",
                ));
            }
        }
        CheckOutput {
            findings: out,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{probes} Rust sources under src-tauri/ that name UpdatesBuilder read"),
            },
        }
        .unless_unread(&unread)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_declaration_in_a_comment_or_a_test_item_does_not_count() {
        assert_eq!(
            updater_installer_problem("let u = UpdatesBuilder::new(a);\n// .installer(x)\n"),
            Some(1)
        );
        assert_eq!(
            updater_installer_problem("let u = UpdatesBuilder::new(a);\n#[cfg(test)]\nmod t { fn f() { b.no_install(); } }\n"),
            Some(1)
        );
        assert_eq!(updater_installer_problem("let u = UpdatesBuilder::new(a).no_install();\n"), None);
    }
}
