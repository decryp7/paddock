//! C45: a dialog contract names a command only through its `dialog_callable::<name>` marker (ADR 0026 §3), never by a string.
//! `DialogCallable::__command(..)` and `__prefix(..)` are the constructors the markers and the `command_table!` macros expand to; they
//! are `#[doc(hidden)]` public because a macro has to reach them, so only the compiler stops an ordinary call. Flagged, in any Rust file
//! outside `crates/paddock-commands` (their home): a `__command(` or `__prefix(` call in production code. Not flagged: comments, doc
//! comments and doctests (blanked by the mask), strings, integration tests (`tests/`, `tests.rs`), benches, and every `#[cfg(test)]`
//! item (a module or a single `use`; code after it still counts). A source that cannot be read is not measured (ER-33).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C45-dialog-markers.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c45-*.json` and `tests/it/check_c45.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::rx;
use super::lex::rust::{mask, without_test_items};
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use std::sync::LazyLock;

static CALL: LazyLock<Regex> = LazyLock::new(|| rx(r"\b__(?:command|prefix)\s*\("));
static NAME: LazyLock<Regex> = LazyLock::new(|| rx(r"__(?:command|prefix)"));
const HOME: &str = "crates/paddock-commands/";
static TEST_FILE: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|/)(?:tests?|benches)(?:\.rs$|/)"));

/// One call of a hidden constructor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    /// The 1-based line.
    pub line: usize,
    /// `__command` or `__prefix`.
    pub name: String,
}

/// The calls to the hidden constructors in the production part of a Rust source.
pub fn hidden_constructor_calls(source: &str) -> Vec<Call> {
    let production = without_test_items(&mask(source));
    CALL.find_iter(&production)
        .map(|m| Call {
            line: production[..m.start()].matches('\n').count() + 1,
            name: NAME.find(m.as_str()).map_or_else(String::new, |n| n.as_str().to_string()),
        })
        .collect()
}

/// The check.
pub struct C45;

impl Check for C45 {
    fn id(&self) -> &'static str {
        "C45"
    }

    fn rule(&self) -> u32 {
        40
    }

    fn title(&self) -> &'static str {
        "Dialog contracts use the dialog_callable markers, never the hidden constructors"
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "crates/a/src/lib.rs",
                    "pub fn a() {}\npub static T: &[X] = &[X::__command(\"s\")];\n",
                ),
                ("crates/a/src/ok.rs", "// X::__command(\"s\")\npub fn b() {}\n"),
                ("crates/paddock-commands/src/d.rs", "pub static T: &[X] = &[X::__command(\"s\")];\n"),
                ("crates/a/tests/t.rs", "pub static T: &[X] = &[X::__prefix(\"s\")];\n"),
            ],
            expect: vec![("crates/a/src/lib.rs", 2)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut out = Vec::new();
        let mut unread = Vec::new();
        let mut probes = 0;
        for f in ctx.files().iter() {
            if !f.ends_with(".rs") || f.starts_with(HOME) || f.contains(&format!("/{HOME}")) || TEST_FILE.is_match(f) {
                continue;
            }
            probes += 1;
            let Some(text) = ctx.read(f) else {
                unread.push(f.clone());
                continue;
            };
            if !CALL.is_match(&text) {
                continue;
            }
            for c in hidden_constructor_calls(&text) {
                out.push(Finding::error(
                    "C45",
                    40,
                    f,
                    c.line,
                    format!("{}(..) is called outside paddock-commands", c.name),
                    "Name the command by its marker: `commands::dialog_callable::<name>` (declared with `#[dialog_callable]` on the command), `prefix(..)` or `plugin(..)` from `paddock_commands`.",
                ));
            }
        }
        CheckOutput {
            findings: out,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{probes} Rust sources read"),
            },
        }
        .unless_unread(&unread)
    }
}
