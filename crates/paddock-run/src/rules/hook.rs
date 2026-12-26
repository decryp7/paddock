//! What a coding agent's hook runs before each tool call: the call as JSON on standard input, the answer on standard output.
//!
//! The answer is Claude Code's documented one: nothing on standard output allows, a `hookSpecificOutput` object with
//! `permissionDecision: "deny"` refuses and gives the reason to the agent.
//!
//! Input that cannot be read (no JSON, no `tool_input`, over 8 MiB) is refused too: what is not known is not allowed. Every refusal also
//! writes one line to standard error with the rule and the cause, never the command.

use super::copy;
use super::decision::Denial;
use super::file::Rules;
use super::input::ToolCall;
use super::see::Machine;
use super::{See, UNREADABLE, decide};
use std::io::{Read, Write};
use std::path::Path;

/// The most standard input read.
pub const MAX_INPUT: u64 = 8 << 20;

/// The exit code that refuses the call (<https://code.claude.com/docs/en/hooks>, read on 25 December 2026). With any other one but 0 the call
/// runs.
const REFUSED: i32 = 2;

/// The id of the refusal where no rules can be read.
const NO_RULES: &str = "no-command-rules";

/// The rules in force for the session that asks, and the machine they ask about. The session's project is `project`, else the folder of the
/// call. `repair` is the line that puts the rules of a checkout in force again.
///
/// # Errors
///
/// Why there are none, with the next step: the hook is set up here, so no rules is a fault and not a permission.
pub fn of_the_session(
    project: Option<&str>,
    call: &ToolCall,
    repair: &dyn Fn(&Path) -> String,
) -> Result<(Rules, Machine), String> {
    let folder = Path::new(project.or(call.cwd.as_deref()).unwrap_or(""));
    let here = copy::Checkout::of(folder)
        .and_then(|found| found.ok_or_else(|| "it is in no git checkout".into()))
        .map_err(|why| {
            format!(
                "The project of this session is not known (`{}`: {why}), so nobody can say which rules hold. Stop and tell the user: this \
                 session must be started again, in a checkout of the project.",
                folder.display()
            )
        })?;
    let file = here.copy();
    let why = match copy::read(&file) {
        Ok(Some(now)) => return Ok((now.rules, Machine::new(here.common))),
        Ok(None) => format!("The rules in force are not there ({}).", file.display()),
        Err(why) => format!("The rules in force cannot be read ({why})."),
    };
    let line = repair(&here.root);
    Err(format!(
        "{why} Stop and give the user this line for a normal terminal: `{line}`"
    ))
}

/// The rules in force for a call, with what can be asked of the machine; or why there are none.
pub type InForceFor<'a, S> = dyn Fn(&ToolCall) -> Result<(Rules, S), String> + 'a;

/// Reads the call from `stdin`, asks `in_force` for the rules that hold for it, writes the decision to `out` and why it was refused to `err`.
/// Returns the exit code. It is 0, also for a refusal, which is the JSON; where that cannot be written it is [`REFUSED`], with the reason on
/// `err`: Claude Code takes an end without a decision as a yes.
pub fn pre_tool_use<S: See>(
    stdin: &mut dyn Read,
    out: &mut dyn Write,
    err: &mut dyn Write,
    in_force: &InForceFor<'_, S>,
) -> i32 {
    let denial = match read(stdin) {
        Ok(call) => match in_force(&call) {
            Ok((rules, see)) => decide(&call, &rules, &see),
            Err(reason) => Some(Denial {
                rule: NO_RULES.into(),
                reason,
            }),
        },
        Err(why) => Some(Denial {
            rule: UNREADABLE.into(),
            reason: format!(
                "The hook could not read this call ({why}), so no rule could judge it. Try it once more; if it comes back, stop and tell the \
                 user what stands here."
            ),
        }),
    };
    let Some(denial) = denial else {
        return 0;
    };
    say(
        err,
        format_args!("command rules: refused by {}", denial.rule),
    );
    // Rust opens a closed standard output to nowhere before `main`, and writing there is no error.
    #[cfg(unix)]
    let nowhere = crate::front::as_left::was_closed(1);
    // Not looked at on Windows: a closed output still ends with 0 there and refuses nothing. It should not occur, because Claude Code
    // reads the answer from a pipe that it opens itself.
    #[cfg(not(unix))]
    let nowhere = false;
    let told = match nowhere {
        true => Err(std::io::Error::other("it is closed")),
        false => writeln!(out, "{}", denial.json()).and_then(|()| out.flush()),
    };
    let Err(why) = told else { return 0 };
    say(
        err,
        format_args!(
            "{}\n(The refusal could not be written to standard output: {why}.)",
            denial.reason
        ),
    );
    REFUSED
}

/// Says `what` on the error output.
fn say(err: &mut dyn Write, what: std::fmt::Arguments<'_>) {
    #[expect(
        clippy::let_underscore_must_use,
        reason = "where the error output is closed there is nobody left to tell; the refusal stands, by the JSON or by the exit code"
    )]
    let _ = writeln!(err, "{what}");
}

/// The call on `stdin`, or why there is none; the cause never holds the input.
fn read(stdin: &mut dyn Read) -> Result<ToolCall, String> {
    let mut raw = Vec::new();
    stdin
        .take(MAX_INPUT + 1)
        .read_to_end(&mut raw)
        .map_err(|e| format!("standard input: {}", e.kind()))?;
    if raw.len() as u64 > MAX_INPUT {
        return Err(format!("it is larger than {} MiB", MAX_INPUT >> 20));
    }
    ToolCall::parse(&String::from_utf8_lossy(&raw))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::lex::MAX_SOURCE;
    use crate::rules::try_out::Nothing;

    fn run(stdin: &[u8]) -> (i32, String, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = pre_tool_use(&mut &stdin[..], &mut out, &mut err, &|_| {
            Ok((Rules::default(), Nothing))
        });
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    fn refused(stdin: &[u8]) -> String {
        let (code, out, err) = run(stdin);
        assert_eq!(code, 0);
        assert!(out.contains("\"permissionDecision\":\"deny\""), "{out}");
        assert_eq!(err.lines().count(), 1, "{err}");
        assert!(!format!("{out}{err}").contains("SECRET"), "{out}{err}");
        out
    }

    #[test]
    fn a_call_that_cannot_be_read_is_refused_and_not_repeated() {
        let big = vec![b' '; MAX_INPUT as usize + 1];
        for bad in [
            &b""[..],
            b"garbage SECRET-TEXT",
            b"[1]",
            b"{}",
            br#"{"tool_name":"Bash"}"#,
            br#"{"tool_name":"Bash","tool_input":5}"#,
            br#"{"tool_name":"Bash","tool_input":{}}"#,
            br#"{"tool_name":"Bash","tool_input":{"command":["SECRET"]}}"#,
            br#"{"tool_name":"Write","tool_input":{"content":"SECRET"}}"#,
            &[0xff, 0xfe, b'{'],
            &big,
        ] {
            assert!(refused(bad).contains("could not read this call"));
        }
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("boom"))
            }
        }
        let mut out = Vec::new();
        pre_tool_use(&mut Broken, &mut out, &mut Vec::new(), &|_| {
            Ok((Rules::default(), Nothing))
        });
        assert!(!out.is_empty());
    }

    /// Where the refusal does not arrive, the exit code says no and the error output says why.
    #[test]
    fn a_refusal_that_cannot_be_written_is_an_exit_code() {
        struct Closed;
        impl Write for Closed {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        /// Takes the text and cannot hand it on.
        struct Full;
        impl Write for Full {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Err(std::io::ErrorKind::StorageFull.into())
            }
        }
        let mut nowhere: [Box<dyn Write>; 2] = [Box::new(Closed), Box::new(Full)];
        for out in &mut nowhere {
            let mut err = Vec::new();
            let code = pre_tool_use(&mut &b"{}"[..], out, &mut err, &|_| {
                Ok((Rules::default(), Nothing))
            });
            let err = String::from_utf8(err).unwrap();
            assert_eq!(code, 2, "{err}");
            assert!(err.contains("could not read this call"), "{err}");
        }
    }

    /// A tool that no rule judges needs no field of its own; the judged ones do (`ToolCall::parse`).
    #[test]
    fn other_tools_are_allowed_silently() {
        for call in [
            r#"{"tool_name":"Edit","tool_input":{"file_path":"/x"}}"#,
            r#"{"tool_name":"mcp__serena__serena_repl","tool_input":{}}"#,
            r#"{"tool_name":"Monitor","tool_input":{"description":"a socket"}}"#,
        ] {
            assert_eq!(
                run(call.as_bytes()),
                (0, String::new(), String::new()),
                "{call}"
            );
        }
    }

    #[test]
    fn a_command_that_cannot_be_read_is_refused_with_the_way_out() {
        let eval17 = format!("{}ls", "eval ".repeat(17));
        let sub17 = format!("echo {}:{}", "$(".repeat(17), ")".repeat(17));
        for cmd in [
            "echo 'unclosed SECRET".to_string(),
            "x".repeat(MAX_SOURCE + 10),
            "(".repeat(MAX_SOURCE - 20),
            format!("echo {}", vec!["$(:)"; 10_001].join(" ")),
            eval17,
            sub17,
        ] {
            let call = serde_json::json!({"tool_name": "Bash", "tool_input": {"command": cmd}});
            let out = refused(call.to_string().as_bytes());
            assert!(out.contains("write it into a file"), "{out}");
        }
        let call = serde_json::json!({"tool_name": "Bash", "tool_input": {"command": format!("{}ls", "eval ".repeat(16))}});
        assert_eq!(run(call.to_string().as_bytes()).1, "", "16 levels are read");
    }
}
