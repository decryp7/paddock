//! What a coding agent's hook runs before each tool call: the call as JSON on standard input, the answer on standard output.
//!
//! The answer is Claude Code's documented one: nothing on standard output allows, a `hookSpecificOutput` object with
//! `permissionDecision: "deny"` refuses and gives the reason to the agent.
//!
//! Input that is not JSON, or has no `tool_input`, is allowed; one line on standard error names the cause (never the command text). An
//! input over 8 MiB gets the text check on the bytes read. Every refusal also writes one line to standard error naming the rule.

use super::file::DataRule;
use super::input::ToolCall;
use super::{decide, refuse_text};
use std::io::{Read, Write};

/// The most standard input read: a tool call larger than this is not read further and passes with a log line.
pub const MAX_INPUT: u64 = 8 << 20;

/// The text of a JSON string's escapes (`\n`, `\t`, `\"`, `\\`) decoded, in one pass, for the text check of an input too large to
/// parse as JSON. Other escapes stay as they are.
fn unescape_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('/') => out.push('/'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Reads the call from `stdin`, writes the decision to `out` and log lines to `err`. Returns the exit
/// code, always 0: a refusal is the JSON, not the code (exit 2 would make Claude Code treat it as a blocking error).
pub fn pre_tool_use(
    stdin: &mut dyn Read,
    out: &mut dyn Write,
    err: &mut dyn Write,
    project: &[DataRule],
) -> i32 {
    let mut text = String::new();
    let mut raw = Vec::new();
    if let Err(e) = stdin.take(MAX_INPUT + 1).read_to_end(&mut raw) {
        let _ = writeln!(
            err,
            "command rules: allowed, standard input could not be read ({})",
            e.kind()
        );
        return 0;
    }
    if raw.len() as u64 > MAX_INPUT {
        // Too large to parse as JSON: the old text patterns (linear) run on the bytes read, escapes decoded.
        let text = unescape_json(&String::from_utf8_lossy(&raw));
        match refuse_text(&text, project) {
            Some(denial) => {
                let _ = writeln!(
                    err,
                    "command rules: denied by {}, by the text check because the input is larger than {MAX_INPUT} bytes",
                    denial.rule
                );
                let _ = writeln!(out, "{}", denial.json());
            }
            None => {
                let _ = writeln!(
                    err,
                    "command rules: allowed, the input is larger than {MAX_INPUT} bytes"
                );
            }
        }
        return 0;
    }
    text.push_str(&String::from_utf8_lossy(&raw));
    let call = match ToolCall::parse(&text) {
        Ok(c) => c,
        Err(why) => {
            let _ = writeln!(err, "command rules: allowed, malformed input ({why})");
            return 0;
        }
    };
    let outcome = decide(&call, project);
    match (outcome.denial, outcome.unread) {
        (None, None) => {}
        (None, Some(why)) => {
            let _ = writeln!(
                err,
                "command rules: allowed, the command could not be read ({why})"
            );
        }
        (Some(denial), unread) => {
            let how = match unread {
                Some(why) if denial.rule != "command-too-complex" => {
                    format!(", by the text check because the command could not be read ({why})")
                }
                Some(_) => String::new(),
                None => String::new(),
            };
            let _ = writeln!(
                err,
                "command rules: denied by {} ({}){how}",
                denial.rule, call.tool_name
            );
            let _ = writeln!(out, "{}", denial.json());
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::lex::MAX_SOURCE;

    fn run(stdin: &[u8]) -> (i32, String, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = pre_tool_use(&mut &stdin[..], &mut out, &mut err, &[]);
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    #[test]
    fn malformed_input_is_allowed_with_one_log_line_that_does_not_echo_it() {
        for bad in [
            "",
            "garbage SECRET-TEXT",
            "[1]",
            "{}",
            r#"{"tool_name":"Bash"}"#,
            r#"{"tool_name":"Bash","tool_input":5}"#,
        ] {
            let (code, out, err) = run(bad.as_bytes());
            assert_eq!((code, out.as_str()), (0, ""), "{bad}");
            assert_eq!(err.lines().count(), 1, "{bad}");
            assert!(
                err.starts_with("command rules: allowed, malformed input"),
                "{err}"
            );
            assert!(!err.contains("SECRET"), "{err}");
        }
    }

    #[test]
    fn invalid_utf8_input_is_allowed() {
        let (code, out, err) = run(&[0xff, 0xfe, b'{']);
        assert_eq!((code, out.as_str()), (0, ""));
        assert!(err.contains("malformed input"));
    }

    #[test]
    fn input_over_the_limit_is_allowed_with_a_log_line() {
        let big = vec![b' '; MAX_INPUT as usize + 1];
        let (code, out, err) = run(&big);
        assert_eq!((code, out.as_str()), (0, ""));
        assert!(err.contains("larger than"), "{err}");
    }

    #[test]
    fn a_failing_stdin_is_allowed() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("boom"))
            }
        }
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(pre_tool_use(&mut Broken, &mut out, &mut err, &[]), 0);
        assert!(out.is_empty());
        assert!(
            String::from_utf8(err)
                .unwrap()
                .contains("could not be read")
        );
    }

    #[test]
    fn a_command_that_cannot_be_read_is_allowed_with_a_log_line() {
        let (code, out, err) =
            run(br#"{"tool_name":"Bash","tool_input":{"command":"echo 'unclosed"}}"#);
        assert_eq!((code, out.as_str()), (0, ""));
        assert!(
            err.contains("could not be read") && !err.contains("echo"),
            "{err}"
        );
    }

    #[test]
    fn other_tools_and_a_bash_call_without_a_command_are_allowed_silently() {
        for call in [
            r#"{"tool_name":"Edit","tool_input":{"file_path":"/x"}}"#,
            r#"{"tool_name":"mcp__serena__serena_repl","tool_input":{}}"#,
            r#"{"tool_name":"Bash","tool_input":{}}"#,
        ] {
            assert_eq!(
                run(call.as_bytes()),
                (0, String::new(), String::new()),
                "{call}"
            );
        }
    }

    fn denies_in(cmd: &str) -> (i32, String, String) {
        let input =
            serde_json::json!({"tool_name": "Bash", "tool_input": {"command": cmd}}).to_string();
        run(input.as_bytes())
    }

    #[test]
    fn a_command_the_lexer_cannot_read_is_checked_as_text_before_it_is_allowed() {
        let (code, out, err) = denies_in("echo 'unclosed; git push -f");
        assert_eq!(code, 0);
        assert!(out.contains("\"permissionDecision\":\"deny\""), "{out}");
        assert!(
            err.contains("denied by no-force-push")
                && err.contains("text check")
                && !err.contains("echo"),
            "{err}"
        );
        let (_, out, err) = denies_in("echo 'unclosed; while pgrep -f x; do sleep 1; done");
        assert!(
            out.contains("no-pgrep-wait") || out.contains("pgrep -f"),
            "{out}"
        );
        assert!(err.contains("denied by no-pgrep-wait"));
        // harmless unreadable text is still allowed, with the log line
        let (code, out, err) = denies_in("echo 'unclosed; git push origin main");
        assert_eq!((code, out.as_str()), (0, ""));
        assert!(err.contains("could not be read"), "{err}");
    }

    #[test]
    fn exhausting_a_limit_falls_back_to_the_text_check_too() {
        // the arithmetic scan's work limit (`TooLarge`) takes the text path, as the size limit does
        let parens = "(".repeat(MAX_SOURCE - 20);
        let (_, out, err) = denies_in(&format!("{parens}\ngit push -f"));
        assert!(out.contains("deny") && err.contains("text check"), "{err}");
        let big = format!("{}; git push -f", "x".repeat(MAX_SOURCE + 10));
        let (_, out, err) = denies_in(&big);
        assert!(out.contains("deny") && err.contains("text check"), "{err}");
        let (_, out, _) = denies_in(&format!(
            "{}; git push origin main",
            "x".repeat(MAX_SOURCE + 10)
        ));
        assert_eq!(out, "");
    }

    #[test]
    fn nesting_no_command_has_is_denied_by_the_limit_rule() {
        let eval17 = format!("{}ls", "eval ".repeat(17));
        let sub17 = format!("echo {}:{}", "$(".repeat(17), ")".repeat(17));
        let many = format!("echo {}", vec!["$(:)"; 10_001].join(" "));
        for cmd in [eval17, sub17, many] {
            let (code, out, err) = denies_in(&cmd);
            assert_eq!(code, 0);
            assert!(
                out.contains("\"permissionDecision\":\"deny\"") && out.contains("nests shell text"),
                "{out}"
            );
            assert!(
                err.contains("denied by command-too-complex") && !err.contains("echo"),
                "{err}"
            );
        }
        // 16 levels are fine, and an unclosed quote still only gets the text check
        let (_, out, _) = denies_in(&format!("{}ls", "eval ".repeat(16)));
        assert_eq!(out, "");
        let (_, out, err) = denies_in("echo 'unclosed");
        assert_eq!(out, "");
        assert!(err.contains("could not be read"));
    }

    #[test]
    fn input_over_the_read_limit_gets_the_text_check_on_the_bytes_read() {
        // Only the first MAX_INPUT bytes are read, so what is to be seen sits inside them and the rest makes the input too large.
        let pad = "x".repeat(MAX_INPUT as usize - 1000);
        let after = "y".repeat(2000);
        let line = |tail: &str| {
            format!(
                r#"{{"tool_name":"Bash","tool_input":{{"command":"echo {pad}\n{tail}\n{after}"}}}}"#
            )
        };
        let (code, out, err) = run(line("git push -f\\n").as_bytes());
        assert_eq!(code, 0);
        assert!(out.contains("deny"), "{}", &out[..out.len().min(200)]);
        assert!(
            err.contains("denied by no-force-push") && err.contains("text check"),
            "{err}"
        );
        // a force push at the start of the oversized command is seen too
        let head = format!(
            r#"{{"tool_name":"Bash","tool_input":{{"command":"git push --force origin x; echo {pad}{after}"}}}}"#
        );
        assert!(run(head.as_bytes()).1.contains("deny"));
        // harmless oversized input is allowed with the log line
        let (code, out, err) = run(line("git status").as_bytes());
        assert_eq!((code, out.as_str()), (0, ""));
        assert!(err.contains("larger than"), "{err}");
    }
}
