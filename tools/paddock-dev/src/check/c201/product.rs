//! The half of C201 for shipped code (roadmap 1807): what can end a wait after a fixed time says why it does. On a slow machine such an end
//! turns "slow" into "failed", unless the time is the matter itself, such as the longest that a person gave.
//!
//! Read are the areas in `product_areas`, test code aside, and six forms:
//! - a time for a program: `Limits::new(..)`, `.timeout(..)`;
//! - a wait with a time: `recv_timeout(..)`, `wait_timeout(..)`, `park_timeout(..)`, `connect_timeout(..)`;
//! - a moment to come: `Instant::now() + ..`;
//! - a comparison with the time that has passed: `.elapsed() > ..`, `.duration_since(..) >= ..`;
//! - GPUI's `.timer(..)` that something else runs against. `.timer(..).await` alone is a pause and ends nothing;
//! - curl's and ssh's limits in a text that goes to them: `connect-timeout`, `max-time`, `ConnectTimeout`. Their limits for
//!   a server that sends nothing (`--speed-time`, git's `http.lowSpeedTime`) end nothing that still moves, so they need no reason.
//!
//! `// clock: matter — <why>` answers it, in the places where the marker of a test may stand. What ends when nothing moves needs none:
//! `Limits::hang_guarded()`, `.stall(..)`, `LockWait`.
//!
//! Not seen: a time in a form of its own (`now > until`), one in an argument with another name (`cargo mutants --timeout`, curl's `-m`), the areas that are
//! not listed, `Instant::now().checked_add(..)`, a pause times a count of tries, and a constant that goes to a function of our own:
//! such a constant says why where it stands.

use super::super::jsre::rx;
use super::super::lex::blank_ranges;
use super::super::lex::rust::{comment_ranges, mask, production_lines};
use super::{covered, depths, fn_marked, fn_spans};
use regex::Regex;
use std::sync::LazyLock;

static MARKER: LazyLock<Regex> = LazyLock::new(|| rx(r"//\s*clock: matter — \S"));
static ENDS_A_WAIT: LazyLock<Regex> = LazyLock::new(|| {
    rx(concat!(
        r"\bLimits::new\(|\.timeout\(|\b(?:recv|wait|park|connect)_timeout(?:_while)?\(",
        r"|\bInstant::now\(\)\s*\+",
        r"|\.elapsed\(\)\s*(?:[<>]|\.(?:lt|gt|le|ge)\()|\.duration_since\([^;]*\)\s*[<>]",
        r"|[<>]=?\s*[a-z_.]+\.elapsed\(\)|\.timer\(",
    ))
});
/// A limit of a program in the text that it is given.
static IN_A_TEXT: LazyLock<Regex> = LazyLock::new(|| {
    // In two pieces, so that this file does not hold what it looks for.
    rx(concat!(r"(?:connect-", r"timeout|max-", r"time)\b|Connect", r"Timeout"))
});
/// A definition of such a function ends nothing, and neither does the question whether somebody else gave a limit, or a pause.
static ENDS_NOTHING: LazyLock<Regex> = LazyLock::new(|| rx(r"\bfn\s+\w*timeout|\.has_arg\(|\.timer\([^()]*(?:\([^()]*\)[^()]*)*\)\.await"));

/// The 1-based lines of shipped code in `text` that end a wait after a time and don't say why.
pub fn scan(text: &str) -> Vec<usize> {
    let masked = mask(text);
    let shipped = production_lines(text);
    // The insides of texts are blank in `masked`.
    let told = blank_ranges(text, &comment_ranges(text));
    let told: Vec<&str> = told.split('\n').collect();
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
        .filter(|&i| ENDS_A_WAIT.is_match(m[i]) || told.get(i).is_some_and(|t| IN_A_TEXT.is_match(t)))
        .filter(|&i| !ENDS_NOTHING.is_match(m[i]))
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
            "let s = TcpStream::connect_timeout(&a, t);",
            "cmd.args([\"--connect-timeout\", \"4\"]);",
            "cmd.args([\"--max-time\", LOOK]);",
            "config.push_str(\"silent\\nmax-time = 20\\n\");",
            "cmd.args([\"-o\", \"ConnectTimeout=5\"]);",
            "cmd.arg(\"-oConnectTimeout=5\");",
            "cmd.args([\"-o\", \"ConnectTimeout 5\"]);",
            "let until = Instant::now() + LIMIT;",
            "if began.elapsed() > LIMIT { return; }",
            "while LIMIT > began.elapsed() {}",
            "if now.duration_since(began) >= LIMIT { return; }",
            "let over = cx.background_executor().timer(limit);",
            "select(done, cx.background_executor().timer(LIMIT)).await;",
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
            "fn f() {\n    // curl's `--max-time` is not set\n    cmd.args([\"--speed-limit\", \"1\", \"--speed-time\", \"300\"]);\n}\n",
            "async fn f() {\n    cx.background_executor().timer(STEP).await;\n    clock.timer(at.saturating_duration_since(now)).await;\n}\n",
            "fn f() {\n    if base.has_arg(\"--connect-timeout\") {}\n}\n",
            "// clock: matter — a stranger's place\nfn f() {\n    g();\n    rx.recv_timeout(t);\n}\n",
        ] {
            assert!(scan(text).is_empty(), "{text}");
        }
    }
}
