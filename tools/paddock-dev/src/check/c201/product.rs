//! The half of C201 for shipped code (roadmap 1807): what can end a wait after a fixed time says why it does. On a slow machine such an end
//! turns "slow" into "failed", unless the time is the matter itself, such as the longest that a person gave.
//!
//! Read are the areas in `product_areas`, test code aside, and four forms:
//! - a time for a program: `Limits::new(..)`, `.timeout(..)`;
//! - a wait with a time: `recv_timeout(..)`, `wait_timeout(..)`, `park_timeout(..)`;
//! - a moment to come: `Instant::now() + ..`;
//! - a comparison with the time that has passed: `.elapsed() > ..`, `.duration_since(..) >= ..`.
//!
//! `// clock: matter — <why>` answers it, in the places where the marker of a test may stand. What ends when nothing moves needs none:
//! `Limits::hang_guarded()`, `.stall(..)`, `LockWait`.
//!
//! Not seen: a time in a form of its own (`now > until`), one that an argument of a program holds (`curl --max-time`), the areas that are
//! not listed, `Instant::now().checked_add(..)`, a pause times a count of tries, and a constant that goes to a function of our own
//! (`find_run(.., FIND_MAX, ..)` in `ci_runs/dispatch.rs`): such a constant says why where it stands.

use super::super::jsre::rx;
use super::super::lex::rust::{mask, production_lines};
use super::{covered, depths, fn_marked, fn_spans};
use regex::Regex;
use std::sync::LazyLock;

static MARKER: LazyLock<Regex> = LazyLock::new(|| rx(r"//\s*clock: matter — \S"));
static ENDS_A_WAIT: LazyLock<Regex> = LazyLock::new(|| {
    rx(concat!(
        r"\bLimits::new\(|\.timeout\(|\b(?:recv|wait|park)_timeout(?:_while)?\(",
        r"|\bInstant::now\(\)\s*\+",
        r"|\.elapsed\(\)\s*(?:[<>]|\.(?:lt|gt|le|ge)\()|\.duration_since\([^;]*\)\s*[<>]",
        r"|[<>]=?\s*[a-z_.]+\.elapsed\(\)",
    ))
});
/// A definition of such a function ends nothing.
static DEFINES: LazyLock<Regex> = LazyLock::new(|| rx(r"\bfn\s+\w*timeout"));

/// The 1-based lines of shipped code in `text` that end a wait after a time and don't say why.
pub fn scan(text: &str) -> Vec<usize> {
    let masked = mask(text);
    let shipped = production_lines(text);
    let m: Vec<&str> = masked.split('\n').collect();
    let raw: Vec<&str> = text.split('\n').collect();
    let depth = depths(&m);
    let spans = fn_spans(&m);
    let whole_function = |i: usize| {
        spans
            .iter()
            .any(|&(start, end)| (start..=end).contains(&i) && fn_marked(&raw, start, &MARKER))
    };
    (0..m.len().min(raw.len()))
        .filter(|&i| shipped.get(i).is_some_and(|l| !l.trim().is_empty()))
        .filter(|&i| ENDS_A_WAIT.is_match(m[i]) && !DEFINES.is_match(m[i]))
        .filter(|&i| !covered(&raw, &m, &depth, i, &MARKER) && !whole_function(i))
        .map(|i| i + 1)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::scan;

    #[test]
    fn each_form_that_ends_a_wait_is_found_and_a_reason_answers_it() {
        for form in [
            "let l = Limits::new(TIMEOUT);",
            "let c = ToolCall::new(\"x\").timeout(t);",
            "rx.recv_timeout(left);",
            "cv.wait_timeout_while(g, t, f);",
            "std::thread::park_timeout(t);",
            "let until = Instant::now() + LIMIT;",
            "if began.elapsed() > LIMIT { return; }",
            "while LIMIT > began.elapsed() {}",
            "if now.duration_since(began) >= LIMIT { return; }",
        ] {
            assert_eq!(scan(&format!("fn f() {{\n    {form}\n}}\n")), [2], "{form}");
            let said = format!("fn f() {{\n    // clock: matter — a person gave it\n    {form}\n}}\n");
            assert!(scan(&said).is_empty(), "{form}");
            let no_reason = format!("fn f() {{\n    // clock: matter —\n    {form}\n}}\n");
            assert_eq!(scan(&no_reason), [3], "{form}");
        }
    }

    #[test]
    fn a_test_a_guard_and_a_number_for_a_reader_need_no_reason() {
        for text in [
            "#[cfg(test)]\nmod tests {\n    fn t() {\n        rx.recv_timeout(t);\n    }\n}\n",
            "fn f() {\n    let l = Limits::hang_guarded().stall(t);\n}\n",
            "fn f() {\n    println!(\"{} s\", began.elapsed().as_secs());\n}\n",
            "pub fn timeout(mut self, t: Duration) -> Self {\n    self\n}\n",
            "// clock: matter — a stranger's place\nfn f() {\n    g();\n    rx.recv_timeout(t);\n}\n",
        ] {
            assert!(scan(text).is_empty(), "{text}");
        }
    }
}
