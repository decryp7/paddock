//! C112: every Markdown table in a tracked `.md` file renders as a table (GFM, which Gitea uses). The case that prompted it:
//! crates/README.md had a blank line inside its big table, so the 28 rows after it showed as plain text; other files had unescaped `|`
//! inside code spans (an extra cell), short rows and rows glued to a paragraph. The rules are in [`super::util::md_tables`].
//!
//! Reads `git ls-files -z -- '*.md'` in the checked root; git failing (not a checkout) is "not measured" with the cause (ER-33; the JavaScript said not applicable). Fenced code is skipped. A tree of memory
//! (the check's own control) lists its own `.md` files.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C112-markdown-tables.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c112-*.json` and `tests/it/check_c112.rs` holds this check to them.

use super::baseline;
use super::finding::Finding;
use super::record::Precondition;
use super::util::md_tables::table_findings;
use super::{Check, CheckOutput, CheckScope, Control, Ctx};

/// Reads one listed file: its text, or `None` when it is gone or unreadable.
type Reader<'a> = Box<dyn Fn(&str) -> Option<String> + 'a>;

/// The check.
pub struct C112;

impl Check for C112 {
    fn id(&self) -> &'static str {
        "C112"
    }

    fn rule(&self) -> u32 {
        40
    }

    fn title(&self) -> &'static str {
        "Markdown tables render as tables"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                ("docs/a.md", "# A\n\n| a | b |\n| - | - |\n| 1 | 2 |\n\n| 3 | 4 |\n"),
                ("docs/b.md", "| a | b |\n| - | - |\n| 1 | 2 |\n"),
                ("docs/c.txt", "| 3 | 4 |\n"),
            ],
            expect: vec![("docs/a.md", 7)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let (listing, read): (Vec<String>, Reader) = if ctx.is_in_memory() {
            let files = ctx.files().iter().filter(|f| f.ends_with(".md")).cloned().collect();
            (files, Box::new(|p: &str| ctx.read(p).map(|t| t.to_string())))
        } else {
            let root = ctx.root().to_path_buf();
            if let Err((cmd, why)) = baseline::git(&root, &["rev-parse", "--show-toplevel"]) {
                return CheckOutput::git_failed(&cmd, &why);
            }
            let out = match baseline::git(&root, &["ls-files", "-z", "--", "*.md"]) {
                Ok(out) => out,
                Err((cmd, why)) => return CheckOutput::git_failed(&cmd, &why),
            };
            let files = out.split('\0').filter(|p| !p.is_empty()).map(str::to_string).collect();
            // Deleted in the working tree, or not readable: skipped. Bytes that are not UTF-8 read as U+FFFD, as the JavaScript host's `utf8`.
            (
                files,
                Box::new(move |p: &str| std::fs::read(root.join(p)).ok().map(|b| String::from_utf8_lossy(&b).into_owned())),
            )
        };
        let mut findings = Vec::new();
        for p in &listing {
            let Some(text) = read(p) else { continue };
            for f in table_findings(&text) {
                findings.push(Finding::error(
                    "C112",
                    40,
                    p,
                    f.line,
                    format!("{p}:{}: {}", f.line, f.problem),
                    f.fix,
                ));
            }
        }
        CheckOutput {
            findings,
            probes: listing.len().max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{} Markdown files listed", listing.len()),
            },
        }
    }
}
