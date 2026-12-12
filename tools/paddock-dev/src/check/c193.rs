//! C193: production code reads the time through the clock port, never from the OS clock itself (user decision 358, 2026-12-10; ER-21,
//! ER-12, ER-22, ER-44). ER-21 class: **a test meets the real clock**. Nightly 10023 ran
//! `ci_runs::rule54::tests::the_rerun_posts_to_that_runs_own_rerun_failed_jobs_url_only` at 21:08 UTC, inside the quiet window 20:30 to
//! 22:30 that the code under test refuses (both tries red); earlier, tests with a 24-hour age, a review date or a day boundary had the same
//! cause. The fix is one port, [`paddock_env::clock::Clock`], with the real clock in one adapter file
//! (`crates/paddock-env/src/clock.rs`) and `ManualClock` for a test, so a test sets the time instead of meeting it.
//!
//! Read: every `.rs` file under `crates/` and `tools/` outside `target` and `node_modules` that holds `::now` (apps keep their own
//! `clippy.toml` and are not read), parsed with `syn` (ER-42). Production code only: a file under a `tests` folder or named `tests.rs`,
//! `*_tests.rs` or `testutil*.rs`, and the `#[cfg(test)]` items of any other file ([`super::lex::rust::production_lines`]), are not read. A
//! call whose path ends in `Timestamp::now`, `Zoned::now`, `SystemTime::now` or `Instant::now` (also behind a longer path such as
//! `std::time::` or `jiff::`) is one finding at the call, except in the adapter file. A true use that no test needs to set (a hang
//! detector, a progress duration, a log stamp) says so at its line or the line above with `// conformance: clock — <why>`; a unique name, an age against a
//! file's modification time and an Instant handed to a pure core read the port (`paddock_env::clock::SystemClock` at the edge).
//!
//! Why a conformance check and not only a Clippy `disallowed-methods` entry: Clippy runs with `-D warnings` and has no report-only mode, and
//! the tree held 362 such calls when this was decided, so a ban would have blocked every push until all
//! were moved. The check therefore landed last, blocking at zero findings (user decision 375): the area branches moved each site through the port or
//! waived it with its reason first; a Clippy ban may follow. Lists only shrink (ER-46): no baseline file.
//!
//! **Test code that compares elapsed time (user decision 363, 2026-12-10).** The same check flags, in test code, a comparison
//! (`<`, `<=`, `>`, `>=`) whose one side calls `elapsed`, `duration_since` or `saturating_duration_since` and whose other side names `Duration`
//! (also inside the arguments of `assert!`, `assert_eq!` and their `debug_` forms): a test that asserts how long something took fails on a busy
//! machine (ER-12: `a_hanging_plugin_is_killed_after_the_timeout` asserted under 8 s on a path measured at 7.2 to 9.7 s, and failed at 18 s on Windows;
//! the stall-guard tests needed the whole reply inside a 250 ms read window). The accepted forms are an injected clock, a counted event, or
//! a hang detector with a wide measured limit, which says so at its line or the line above with `// conformance: clock — <why>`.
//!
//! Lexical by design: a call inside a macro's tokens (other than the assert forms), a renamed import (`use std::time::Instant as I`) and a clock read through another
//! path (`chrono`, `libc`) are not seen. Rust host only: born in Rust.

use super::finding::Finding;
use super::inline_waiver::{CommentView, Kind};
use super::lex::rust::production_lines;
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use paddock_repo_graph::model::os::is_test_file;
use syn::spanned::Spanned;
use syn::visit::Visit;

/// The rule field: rule 42, share first (one implementation of a mechanism); the rule this check holds is NEW-clock-port
/// (docs/rules.md), numbered when its train lands.
const RULE: u32 = 42;

/// The one file that reads the real clock.
pub const ADAPTER: &str = "crates/paddock-env/src/clock.rs";

/// The waiver tag for a use of the real clock that no test needs to set.
const TAG: &str = "clock";

/// The types whose `now` is the OS clock.
const TYPES: [&str; 4] = ["Timestamp", "Zoned", "SystemTime", "Instant"];

const FIX_TEST: &str = "ER-12: a test does not assert elapsed wall time. Assert the event (the kill happened, the reply arrived) and pass the time in through `paddock_env::clock::ManualClock`; a hang detector with a wide measured limit takes `// conformance: clock — <why>` on its line or the line above (user decision 363).";

/// The calls that read how long ago something was.
const ELAPSED: [&str; 3] = ["elapsed", "duration_since", "saturating_duration_since"];

const FIX: &str = "Take a `&dyn paddock_env::clock::Clock` (or a `fn() -> u32` made from one) and let the caller pass `SystemClock`; a test passes `ManualClock`. A true use that no test needs to set (a hang detector, a progress duration, a log stamp) takes `// conformance: clock — <why>` on its line or the line above (user decision 358).";

/// The 1-based lines of the production clock reads in one file's text. A file that does not parse has none.
pub fn scan(text: &str, test_file: bool) -> Vec<usize> {
    struct Calls(Vec<usize>);
    impl<'ast> Visit<'ast> for Calls {
        fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
            if let syn::Expr::Path(p) = &*c.func {
                let segs: Vec<_> = p.path.segments.iter().collect();
                if let [.., ty, now] = segs.as_slice()
                    && now.ident == "now"
                    && TYPES.iter().any(|t| ty.ident == t)
                {
                    self.0.push(now.ident.span().start().line);
                }
            }
            syn::visit::visit_expr_call(self, c);
        }
    }
    if test_file || !text.contains("::now") {
        return Vec::new();
    }
    let Ok(file) = syn::parse_file(text) else { return Vec::new() };
    let mut calls = Calls(Vec::new());
    calls.visit_file(&file);
    let production = production_lines(text);
    let mut lines: Vec<usize> = calls
        .0
        .into_iter()
        .filter(|l| production.get(l - 1).is_some_and(|p| !p.trim().is_empty()))
        .collect();
    lines.sort_unstable();
    lines.dedup();
    lines
}

/// The 1-based lines of the comparisons of an elapsed time with a `Duration` in test code (`test_file`: the whole file is test code; else only
/// its `#[cfg(test)]` items). A file that does not parse has none.
pub fn scan_durations(text: &str, test_file: bool) -> Vec<usize> {
    struct Names {
        elapsed: bool,
        duration: bool,
    }
    impl<'ast> Visit<'ast> for Names {
        fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
            if ELAPSED.iter().any(|e| m.method == e) {
                self.elapsed = true;
            }
            syn::visit::visit_expr_method_call(self, m);
        }
        fn visit_path_segment(&mut self, s: &'ast syn::PathSegment) {
            if s.ident == "Duration" {
                self.duration = true;
            }
            syn::visit::visit_path_segment(self, s);
        }
    }
    fn names(e: &syn::Expr) -> Names {
        let mut n = Names {
            elapsed: false,
            duration: false,
        };
        n.visit_expr(e);
        n
    }
    struct Compares(Vec<usize>);
    impl<'ast> Visit<'ast> for Compares {
        fn visit_expr_binary(&mut self, b: &'ast syn::ExprBinary) {
            if matches!(b.op, syn::BinOp::Lt(_) | syn::BinOp::Le(_) | syn::BinOp::Gt(_) | syn::BinOp::Ge(_)) {
                let (l, r) = (names(&b.left), names(&b.right));
                if (l.elapsed && r.duration) || (r.elapsed && l.duration) {
                    self.0.push(b.op.span().start().line);
                }
            }
            syn::visit::visit_expr_binary(self, b);
        }
        fn visit_macro(&mut self, m: &'ast syn::Macro) {
            let last = m.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default();
            if matches!(
                last.as_str(),
                "assert" | "assert_eq" | "assert_ne" | "debug_assert" | "debug_assert_eq" | "debug_assert_ne"
            ) && let Ok(args) = m.parse_body_with(syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated)
            {
                for a in &args {
                    self.visit_expr(a);
                }
            }
            syn::visit::visit_macro(self, m);
        }
    }
    if !(text.contains("elapsed") || text.contains("duration_since")) {
        return Vec::new();
    }
    let Ok(file) = syn::parse_file(text) else { return Vec::new() };
    let mut c = Compares(Vec::new());
    c.visit_file(&file);
    let production = production_lines(text);
    let masked_blank = |l: usize| production.get(l - 1).is_none_or(|p| p.trim().is_empty());
    let mut lines: Vec<usize> = c.0.into_iter().filter(|l| test_file || masked_blank(*l)).collect();
    lines.sort_unstable();
    lines.dedup();
    lines
}

/// The files to read.
fn read(rel: &str) -> bool {
    rel.ends_with(".rs")
        && rel != ADAPTER
        && (rel.starts_with("crates/") || rel.starts_with("tools/"))
        && !rel.split('/').any(|s| s == "target" || s == "node_modules")
}

/// Whether the whole file is test code.
fn test_file(rel: &str) -> bool {
    is_test_file(rel) || rel.rsplit('/').next().is_some_and(|n| n.starts_with("testutil"))
}

/// The check.
pub struct C193;

impl Check for C193 {
    fn id(&self) -> &'static str {
        "C193"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "production code reads the time through paddock_env::clock::Clock, so a test sets the clock instead of meeting the real one"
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
                // Red: a jiff read (3), a std wall-clock read (4) and a monotonic read (5).
                (
                    "tools/a/src/window.rs",
                    "use std::time::Instant;\nfn f() {\n    let _ = jiff::Timestamp::now();\n    let _ = std::time::SystemTime::now();\n    let _ = Instant::now();\n}\n",
                ),
                // Green: the adapter, a waived hang detector, a test module, a test file and a method named now.
                (ADAPTER, "pub fn f() {\n    let _ = std::time::SystemTime::now();\n}\n"),
                (
                    "crates/b/src/lib.rs",
                    "fn g() {\n    // conformance: clock — a hang detector, no test sets it\n    let _ = Instant::now();\n    let _ = clock.now();\n}\n#[cfg(test)]\nmod tests {\n    fn t() {\n        let _ = Instant::now();\n    }\n}\n",
                ),
                ("crates/c/tests/it/a.rs", "fn t() {\n    let _ = Instant::now();\n}\n"),
                // Red (decision 363): a test asserting how long a call took (2); green: the same with a reasoned waiver.
                (
                    "crates/d/tests/it/slow.rs",
                    "fn t() {\n    assert!(s.elapsed() < Duration::from_secs(8));\n}\n",
                ),
                (
                    "crates/e/tests/it/hang.rs",
                    "fn t() {\n    // conformance: clock — hang detector, 10x the measured time\n    assert!(s.elapsed() < Duration::from_secs(120));\n}\n",
                ),
            ],
            expect: vec![
                ("tools/a/src/window.rs", 3),
                ("tools/a/src/window.rs", 4),
                ("tools/a/src/window.rs", 5),
                ("crates/d/tests/it/slow.rs", 2),
            ],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut findings = Vec::new();
        let mut probes = 0;
        for f in ctx.files().iter().filter(|f| read(f)) {
            let Some(text) = ctx.read(f) else { continue };
            probes += 1;
            let is_test = test_file(f);
            let lines = scan(&text, is_test);
            let timed = scan_durations(&text, is_test);
            if lines.is_empty() && timed.is_empty() {
                continue;
            }
            let view = CommentView::of(&text, Kind::Rust);
            for line in timed {
                let site = || {
                    Finding::error(
                        "C193",
                        RULE,
                        f,
                        line,
                        "a test compares an elapsed time with a Duration: it fails on a busy machine (ER-12, user decision 363)",
                        FIX_TEST,
                    )
                };
                findings.push(view.waiver(line, TAG).apply(site(), || {
                    Finding::error(
                        "C193",
                        RULE,
                        f,
                        line,
                        "`conformance: clock` without a reason after the dash",
                        FIX_TEST,
                    )
                }));
            }
            for line in lines {
                let site = || {
                    Finding::error(
                        "C193",
                        RULE,
                        f,
                        line,
                        "production code reads the OS clock itself: a test cannot set it (nightly 10023, user decision 358)",
                        FIX,
                    )
                };
                findings.push(view.waiver(line, TAG).apply(site(), || {
                    Finding::error("C193", RULE, f, line, "`conformance: clock` without a reason after the dash", FIX)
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
    fn every_path_form_of_each_clock_read_is_a_site_at_its_line() {
        let t = "fn f() {\n    jiff::Timestamp::now();\n    Zoned::now();\n    std::time::SystemTime::now();\n    Instant::now();\n}\n";
        assert_eq!(scan(t, false), vec![2, 3, 4, 5]);
    }

    #[test]
    fn a_method_called_now_a_string_a_comment_and_another_type_are_not_sites() {
        let t = "fn f() {\n    let _ = clock.now();\n    let _ = \"Instant::now()\";\n    // Instant::now()\n    let _ = Date::now();\n}\n";
        assert!(scan(t, false).is_empty());
    }

    #[test]
    fn test_code_is_not_read_but_the_production_code_of_the_same_file_is() {
        let t = "fn real() {\n    Instant::now();\n}\n#[cfg(test)]\nmod tests {\n    fn t() {\n        Instant::now();\n    }\n}\n";
        assert_eq!(scan(t, false), vec![2]);
        assert!(scan(t, true).is_empty(), "a test file is not read");
    }

    #[test]
    fn a_test_comparing_an_elapsed_time_with_a_duration_is_a_site_at_the_comparison() {
        let t = "#[test]\nfn t() {\n    let t = Instant::now();\n    assert!(t.elapsed() < Duration::from_secs(8));\n    assert!(Duration::from_secs(1) <= start.elapsed());\n    let ok = a.duration_since(b) > Duration::ZERO;\n}\n";
        assert_eq!(scan_durations(t, true), vec![4, 5, 6]);
    }

    #[test]
    fn a_comparison_that_is_not_elapsed_against_a_duration_is_not_a_site() {
        let t = "#[test]\nfn t() {\n    assert!(n < 8);\n    assert!(took < Duration::from_secs(8));\n    assert_eq!(t.elapsed().as_secs(), 0);\n    assert!(t.elapsed() < limit);\n}\n";
        assert!(scan_durations(t, true).is_empty());
    }

    #[test]
    fn only_the_cfg_test_items_of_a_production_file_are_read_for_durations() {
        let t = "fn real() {\n    if t.elapsed() > Duration::from_secs(1) {}\n}\n#[cfg(test)]\nmod tests {\n    fn t() {\n        assert!(s.elapsed() < Duration::from_secs(1));\n    }\n}\n";
        assert_eq!(scan_durations(t, false), vec![7]);
    }

    #[test]
    fn a_file_that_does_not_parse_has_no_sites() {
        assert!(scan("fn f( { Instant::now(", false).is_empty());
    }

    #[test]
    fn the_adapter_apps_and_build_folders_are_not_read() {
        assert!(!read(ADAPTER));
        assert!(!read("apps/debrief/app/src-tauri/src/lib.rs"));
        assert!(!read("crates/x/target/debug/build/a.rs"));
        assert!(read("crates/paddock-proc/src/lib.rs"));
        assert!(read("tools/paddock-dev/src/wait.rs"));
    }
}
