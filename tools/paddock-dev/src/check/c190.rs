//! C190: a second name for a program is made by `paddock_env::program_file::place`, never by a bare `hard_link` (rule
//! 112, user decision 283, 2026-12-06; ER-21, ER-22). On macOS syspolicyd scans a provenance-tagged
//! program when it starts, and when the path it scans is gone it ends a process that shares the inode with SIGKILL: a hard link of a
//! program whose other links can be removed is that inode. Seen as two stand-ins killed at their start on 2026-12-05 (curl and
//! sccache) and reproduced at 14 kills in 26,000 starts (docs/lessons.md, "A removed hard link of a program gets its siblings killed
//! on macOS"); the same shape was in `./dev`'s holds, the install of the tools' fronts and a Debrief test's fake plug-in binary.
//!
//! Read: every `.rs` file outside `target` and `node_modules` that holds `hard_link`, parsed with `syn` (ER-42). A call whose path ends
//! in `hard_link` (`std::fs::hard_link`, `fs::hard_link`, `hard_link`) is one finding at the call, except in
//! `crates/paddock-env/src/program_file.rs`, the one place that links programs. A link of a file that is never run (a lock file, a
//! data file in a test of hard-link handling) is waived at its line or the line above with `// conformance: not-a-program — <why>`.
//! Lexical by design: a call inside a macro's tokens or through a renamed import (`use std::fs::hard_link as ln`) is not seen, and
//! whether the linked file is a program is the waiver's to say, never guessed.
//!
//! **Errors, blocking (mode gate) from day one** (user decision 530). The four
//! program sites of decision 283 were its real catch and are fixed. No baseline file (ER-46). Rust host only: born in Rust.

use super::finding::Finding;
use super::inline_waiver::{CommentView, Kind};
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use syn::visit::Visit;

/// The rule field: rule 42, share first (one implementation of a mechanism). The rule this check holds is
/// rule 112 (docs/rules.md); this field still names rule 42.
const RULE: u32 = 42;

/// The one file that may hard-link a program.
const SHARED: &str = "crates/paddock-env/src/program_file.rs";

/// The waiver tag for a link of a file that is never run.
const TAG: &str = "not-a-program";

const FIX: &str = "Put a program in place with `paddock_env::program_file::place(src, dst)` (a copy on macOS, a hard link elsewhere): on macOS a removed hard link of a starting program gets the processes sharing its file killed (rule 112). A link of a file that is never run takes `// conformance: not-a-program — <why>` on its line or the line above.";

/// The 1-based lines of the `hard_link` calls in one file's text. A file that does not parse has none.
///
/// # Errors
/// The text is no Rust.
pub fn scan(text: &str) -> Result<Vec<usize>, syn::Error> {
    struct Calls(Vec<usize>);
    impl<'ast> Visit<'ast> for Calls {
        fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
            if let syn::Expr::Path(p) = &*c.func
                && let Some(seg) = p.path.segments.last()
                && seg.ident == "hard_link"
            {
                self.0.push(seg.ident.span().start().line);
            }
            syn::visit::visit_expr_call(self, c);
        }
    }
    if !text.contains("hard_link") {
        return Ok(Vec::new());
    }
    let file = syn::parse_file(text)?;
    let mut calls = Calls(Vec::new());
    calls.visit_file(&file);
    calls.0.sort_unstable();
    Ok(calls.0)
}

/// The files to read.
fn read(rel: &str) -> bool {
    rel.ends_with(".rs") && rel != SHARED && !rel.split('/').any(|s| s == "target" || s == "node_modules")
}

/// The check.
pub struct C190;

impl Check for C190 {
    fn id(&self) -> &'static str {
        "C190"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "a second name for a program is made by paddock_env::program_file::place, never by a bare hard_link"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn mode(&self) -> Mode {
        Mode::Gate
    }

    fn origin(&self) -> super::Origin {
        super::Origin::BornInRust
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                // Red: a full path (3), a short path (4) and a bare name (5).
                (
                    "crates/a/src/install.rs",
                    "use std::fs;\nfn f(a: &Path, b: &Path) {\n    std::fs::hard_link(a, b).unwrap();\n    let _ = fs::hard_link(a, b);\n    hard_link(a, b).ok();\n}\n",
                ),
                // Green: the shared function's own file, a waived link of a lock file, a tar entry type and a mention in a string.
                (
                    SHARED,
                    "pub fn place(a: &Path, b: &Path) {\n    std::fs::hard_link(a, b).unwrap();\n}\n",
                ),
                (
                    "crates/b/src/lock.rs",
                    "fn g(a: &Path, b: &Path) {\n    // conformance: not-a-program — a lock file, never run\n    std::fs::hard_link(a, b).unwrap();\n    let _ = e.is_hard_link();\n    let _ = \"std::fs::hard_link(a, b)\";\n}\n",
                ),
            ],
            expect: vec![
                ("crates/a/src/install.rs", 3),
                ("crates/a/src/install.rs", 4),
                ("crates/a/src/install.rs", 5),
            ],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut findings = Vec::new();
        let mut probes = 0;
        for f in ctx.files().iter().filter(|f| read(f)) {
            let Some(text) = ctx.read(f) else { continue };
            probes += 1;
            let lines = match scan(&text) {
                Ok(found) => found,
                Err(why) => {
                    findings.push(Finding::no_rust("C190", RULE, f, &why));
                    continue;
                }
            };
            if lines.is_empty() {
                continue;
            }
            let view = CommentView::of(&text, Kind::Rust);
            for line in lines {
                let site = || {
                    Finding::error(
                        "C190",
                        RULE,
                        f,
                        line,
                        "a bare `hard_link`: if this names a program that starts, a removed link gets the processes sharing it killed on macOS",
                        FIX,
                    )
                };
                findings.push(view.waiver(line, TAG).apply(site(), || {
                    Finding::error(
                        "C190",
                        RULE,
                        f,
                        line,
                        "`conformance: not-a-program` without a reason after the dash",
                        FIX,
                    )
                }));
            }
        }
        CheckOutput {
            findings,
            probes,
            completed: true,
            precondition: Precondition {
                met: probes > 0 || ctx.is_in_memory(),
                detail: format!("{probes} Rust files read"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_path_form_of_the_call_is_a_site_at_its_line() {
        let t = "fn f() {\n    std::fs::hard_link(a, b).unwrap();\n    fs::hard_link(a, b)?;\n    hard_link(a, b).ok();\n}\n";
        assert_eq!(scan(t).unwrap(), vec![2, 3, 4]);
    }

    #[test]
    fn a_method_of_another_name_a_string_and_a_comment_are_not_sites() {
        let t = "fn f() {\n    let _ = e.is_hard_link();\n    let _ = \"hard_link(a, b)\";\n    // hard_link(a, b)\n}\n";
        assert!(scan(t).unwrap().is_empty());
    }

    #[test]
    fn a_file_that_does_not_parse_is_an_error() {
        assert!(scan("fn f( { hard_link(").is_err());
    }

    #[test]
    fn the_shared_file_and_build_folders_are_not_read() {
        assert!(!read(SHARED));
        assert!(!read("tools/x/target/debug/build/a.rs"));
        assert!(read("crates/paddock-testkit/src/stand_in.rs"));
    }
}
