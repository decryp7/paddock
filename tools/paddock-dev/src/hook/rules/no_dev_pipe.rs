//! no-dev-pipe (AGENTS.md "One way to run long commands"): `./dev` is never piped to `tail`, `head` or `less`, and never wrapped in
//! `timeout`.
//!
//! throttle writes the whole output to a run log and prints that path first; a `tail` or `head` throws away the output the agent then
//! needs, and an outer `timeout` ends throttle and orphans the command it started. The same holds for the built tool binary
//! (`paddock-dev-*` under the tool's `bin` folder) and for another checkout's `./dev` (`<path>/dev`).
//!
//! Refused: a pipeline that has a dev command and, later in the same pipeline, a command named `tail`, `head` or `less`; and a simple
//! command with a `timeout` or `gtimeout` word before a dev word. Allowed: `./dev ... > file 2>&1`, `./dev ... | grep`, and `tail`
//! or `head` of a file. A command the lexer cannot read is not judged here (no legacy text check: this rule is guidance, not safety).

use crate::hook::decision::Denial;
use crate::hook::input::ToolCall;
use crate::hook::lex::{Item, Script, Sep, Simple, Word, basename};
use crate::hook::rules::Rule;

/// Refuses `./dev ... | tail` and `timeout ... ./dev`.
pub struct NoDevPipe;

const PIPE_REASON: &str = "Blocked: `./dev` output is never piped to `tail`, `head` or `less`: throttle writes the whole output to a run log \
and prints that log path first (and a summary line last), and the pipe throws away what you then need. Run the command alone (or with \
`> file 2>&1`), then read the run log file that throttle printed. To wait on a job use the bounded `./dev wait --max <duration>`.";

const TIMEOUT_REASON: &str = "Blocked: `./dev` is never wrapped in `timeout`: an outer timeout ends throttle and orphans the command it \
started. Run `./dev ...` alone; throttle prints its run log path (read that file), `--stall S` ends a hung command, and \
`./dev wait --max <duration>` is the bounded wait.";

/// Whether a word names a dev tool: a `./dev` or `<path>/dev` wrapper, or the built `paddock-dev-*` binary.
fn is_dev(word: &Word) -> bool {
    if word.quoted && word.text.is_empty() {
        return false;
    }
    let name = basename(&word.text);
    let path = word.text.as_str();
    (name == "dev" && path != "dev" && (path.starts_with('.') || path.contains('/')))
        || name == "paddock-dev"
        || name.starts_with("paddock-dev-")
}

fn is_wrapper_timeout(word: &Word) -> bool {
    matches!(basename(&word.text), "timeout" | "gtimeout")
}

fn runs_dev(cmd: &Simple) -> bool {
    cmd.command().first().is_some_and(is_dev)
}

fn is_cutter(cmd: &Simple) -> bool {
    cmd.command()
        .first()
        .is_some_and(|w| matches!(basename(&w.text), "tail" | "head" | "less"))
}

fn timeout_around_dev(cmd: &Simple) -> bool {
    let words = &cmd.words;
    words
        .iter()
        .position(|w| !w.quoted && is_wrapper_timeout(w))
        .is_some_and(|k| words[k + 1..].iter().any(|w| !w.quoted && is_dev(w)))
}

/// Why the script is refused, if it is.
fn refusal(script: &Script) -> Option<&'static str> {
    let mut in_dev_pipeline = false;
    for item in &script.items {
        match item {
            Item::Cmd(cmd) => {
                if timeout_around_dev(cmd) {
                    return Some(TIMEOUT_REASON);
                }
                if in_dev_pipeline && is_cutter(cmd) {
                    return Some(PIPE_REASON);
                }
                if runs_dev(cmd) {
                    in_dev_pipeline = true;
                }
            }
            Item::Sep(Sep::Pipe) => {}
            Item::Sep(_) => in_dev_pipeline = false,
            Item::Enter | Item::Leave => {}
        }
    }
    None
}

impl Rule for NoDevPipe {
    fn id(&self) -> &'static str {
        "no-dev-pipe"
    }

    fn check(&self, _call: &ToolCall, script: Option<&Script>) -> Option<Denial> {
        refusal(script?).map(|reason| Denial {
            rule: self.id(),
            reason: reason.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (command, refused).
    const TABLE: &[(&str, bool)] = &[
        ("./dev check --pre-push | tail -20", true),
        ("./dev check --pre-push 2>&1 | tail -20", true),
        ("./dev throttle -- cargo nextest run | head -50", true),
        ("./dev plan origin/main --explain | less", true),
        ("./dev plan | grep x | tail -5", true),
        ("cd /x && ./dev gates check | tail", true),
        ("/Volumes/vault-dev/dev-targets/wt/land-main/dev check | tail -3", true),
        ("~/.paddock-dev/bin/abc123/paddock-dev-aarch64 check | tail", true),
        ("/home/u/.paddock-dev/bin/h/paddock-dev-x86_64 plan |& head", true),
        ("timeout 600 ./dev check --pre-push", true),
        ("gtimeout -k 5 600 ./dev throttle -- cargo build", true),
        ("timeout 60 ~/.paddock-dev/bin/h/paddock-dev-aarch64 plan", true),
        ("x=$(./dev plan | tail -1)", true),
        ("./dev check --pre-push > /tmp/log 2>&1", false),
        ("./dev check --pre-push 2>&1 | grep error", false),
        ("./dev check --pre-push", false),
        ("./dev wait --ci-run 5 --max 10m", false),
        ("./dev plan; tail -20 /tmp/log", false),
        ("./dev plan && tail -20 /tmp/log", false),
        ("tail -20 run.log", false),
        ("git log | head -5", false),
        ("timeout 5 sleep 1", false),
        ("ls /dev | head", false),
        ("echo './dev x | tail'", false),
        ("git commit -m 'fix ./dev | tail'", false),
    ];

    fn call() -> ToolCall {
        ToolCall::parse(r#"{"tool_name":"Bash","tool_input":{}}"#).unwrap()
    }

    #[test]
    fn the_table_of_commands_gets_its_verdict() {
        for (cmd, refused) in TABLE {
            let script = Script::parse(cmd).unwrap();
            assert_eq!(NoDevPipe.check(&call(), Some(&script)).is_some(), *refused, "{cmd}");
        }
    }

    #[test]
    fn the_reasons_name_the_run_log_and_the_bounded_wait() {
        let d = |cmd: &str| NoDevPipe.check(&call(), Some(&Script::parse(cmd).unwrap())).unwrap();
        for cmd in ["./dev plan | tail", "timeout 5 ./dev plan"] {
            let r = d(cmd).reason;
            assert!(r.contains("log") && r.contains("./dev wait --max"), "{cmd}: {r}");
        }
    }

    #[test]
    fn decide_refuses_end_to_end_with_the_blocked_line_first() {
        let input = serde_json::json!({"tool_name": "Bash", "tool_input": {"command": "echo hi && ./dev check | tail"}}).to_string();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        crate::hook::pre_tool_use(&mut input.as_bytes(), &mut out, &mut err);
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        let msg = v["hookSpecificOutput"]["permissionDecisionReason"].as_str().unwrap();
        assert!(
            msg.starts_with("BLOCKED: nothing in this command ran (not even the parts before"),
            "{msg}"
        );
        assert!(String::from_utf8(err).unwrap().contains("denied by no-dev-pipe"));
    }
}
