//! `dev hook pre-tool-use` and `dev hooks install` (ADR 0083 §2, ADR 0022, plan RT-4).
//!
//! The engine of the command rules is [`paddock_run::rules`]; here stand this repository's rules (`docs/agent-command-rules.toml`) and what
//! puts the hooks in place: [`install`] the program and the shim, [`launcher`] the script launcher. The shim
//! `tools/githooks/claude-pre-tool-use` never goes through the `./dev` wrapper, which costs 150 ms or more per call.

pub mod install;
pub mod launcher;

use paddock_run::rules::file::{DataRule, parse};
use std::io::{Read, Write};

/// The repository's rules file, embedded.
const EMBEDDED: &str = include_str!("../../../../docs/agent-command-rules.toml");

/// `dev hook pre-tool-use`: one tool call on `stdin`, the answer on `out`. A rules file that does not parse gives one log line and no rules of
/// its own (the coded ones still run); a test fails on it.
pub fn pre_tool_use(stdin: &mut dyn Read, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let project: Vec<DataRule> = parse(EMBEDDED).unwrap_or_else(|e| {
        let _ = writeln!(err, "command rules: this repository's own rules not loaded ({e})");
        Vec::new()
    });
    paddock_run::rules::hook::pre_tool_use(stdin, out, err, &project)
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_run::rules::decide;
    use paddock_run::rules::decision::Denial;
    use paddock_run::rules::input::ToolCall;

    /// (command, rule that refuses it or "" for allowed).
    const TABLE: &[(&str, &str)] = &[
        ("./dev check --pre-push | tail -20", "no-dev-pipe"),
        ("./dev check --pre-push 2>&1 | tail -20", "no-dev-pipe"),
        ("./dev run -- cargo nextest run | head -50", "no-dev-pipe"),
        ("./dev plan origin/main --explain | less", "no-dev-pipe"),
        ("./dev plan | grep x | tail -5", "no-dev-pipe"),
        ("cd /x && ./dev gates check | tail", "no-dev-pipe"),
        ("/work/checkout/dev check | tail -3", "no-dev-pipe"),
        ("~/.paddock-dev/bin/abc123/paddock-dev-aarch64 check | tail", "no-dev-pipe"),
        ("/home/u/.paddock-dev/bin/h/paddock-dev-x86_64 plan |& head", "no-dev-pipe"),
        ("x=$(./dev plan | tail -1)", "no-dev-pipe"),
        ("timeout 600 ./dev check --pre-push", "no-dev-timeout"),
        ("gtimeout -k 5 600 ./dev run -- cargo build", "no-dev-timeout"),
        ("timeout 60 ~/.paddock-dev/bin/h/paddock-dev-aarch64 plan", "no-dev-timeout"),
        ("./dev check --pre-push > /tmp/log 2>&1", ""),
        ("./dev check --pre-push 2>&1 | grep error", ""),
        ("./dev check --pre-push", ""),
        ("./dev wait --ci-run 5 --max 10m", ""),
        ("./dev plan; tail -20 /tmp/log", ""),
        ("./dev plan && tail -20 /tmp/log", ""),
        ("tail -20 run.log", ""),
        ("git log | head -5", ""),
        ("timeout 5 sleep 1", ""),
        ("ls /dev | head", ""),
        ("echo './dev x | tail'", ""),
        ("git commit -m 'fix ./dev | tail'", ""),
    ];

    fn answer(cmd: &str) -> Option<Denial> {
        let input = serde_json::json!({"tool_name": "Bash", "tool_input": {"command": cmd}}).to_string();
        decide(&ToolCall::parse(&input).unwrap(), &parse(EMBEDDED).unwrap()).denial
    }

    #[test]
    fn the_table_of_commands_gets_its_verdict() {
        for (cmd, want) in TABLE {
            assert_eq!(answer(cmd).map_or("", |d| d.rule), *want, "{cmd}");
        }
    }

    #[test]
    fn the_reasons_name_the_run_log_and_the_bounded_wait() {
        for cmd in ["./dev plan | tail", "timeout 5 ./dev plan"] {
            let r = answer(cmd).unwrap().reason;
            assert!(r.contains("run log") && r.contains("./dev wait --max"), "{cmd}: {r}");
        }
    }

    #[test]
    fn the_hook_refuses_end_to_end_with_the_blocked_line_first() {
        let input = serde_json::json!({"tool_name": "Bash", "tool_input": {"command": "echo hi && ./dev check | tail"}}).to_string();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        pre_tool_use(&mut input.as_bytes(), &mut out, &mut err);
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        let msg = v["hookSpecificOutput"]["permissionDecisionReason"].as_str().unwrap();
        assert!(
            msg.starts_with("BLOCKED: nothing in this command ran (not even the parts before"),
            "{msg}"
        );
        assert!(String::from_utf8(err).unwrap().contains("denied by no-dev-pipe"));
    }
}
