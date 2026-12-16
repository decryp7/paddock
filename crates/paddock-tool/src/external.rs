//! Running an external plugin by the contract (`CONTRACT.md`): its environment, its exit code, and for a `report` plugin exactly one
//! JSON object on standard output. Every start goes through `paddock-proc` (ER-22).

use crate::config::Class;
use crate::contract::PluginEnv;
use crate::error::ToolError;
use paddock_cli::Exit;
use paddock_proc::{Limits, Outcome};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

/// The hang detector of a `report` plugin (ER-12: a limit that ends a hung plugin, never a speed limit; a plugin that is only slow
/// is not ended before this). One hour, with a wide margin over any command the family has.
pub const HANG_LIMIT: Duration = Duration::from_secs(3600);

/// How a plugin ended.
#[derive(Debug, Clone, PartialEq)]
pub struct Ended {
    /// The exit code as the contract reads it: the plugin's own, or 1 for a failure to end normally.
    pub code: i32,
    /// What the code means, for the log and the error line (`refused`, `signal 9`, `exit 77: not a contract code`).
    pub decoded: String,
    /// Standard output of a `report` plugin (a `wrapper`'s is the caller's, not captured).
    pub stdout: String,
    /// Standard error of a `report` plugin.
    pub stderr: String,
    /// The one JSON object of a `report` plugin run in JSON mode.
    pub report: Option<Value>,
}

/// Decodes an exit code: a contract code by name, 126 and 127 as the shell's "cannot run" and "not found", `128 + n` as signal `n`,
/// anything else as "not a contract code" with its number in decimal and hex.
pub fn decode(code: i32) -> String {
    if let Some(e) = Exit::ALL.iter().find(|e| e.code() == code) {
        return e.name().to_string();
    }
    match code {
        126 => "exit 126: found but cannot be run".into(),
        127 => "exit 127: not found".into(),
        129..=159 => format!("signal {}", code - 128),
        c => format!("exit {c} (0x{:X}): not a contract code", c as u32),
    }
}

/// Runs `program` with `args` in `cwd`: `report` captures and checks its output, `wrapper` shares this process's terminal and passes
/// its exit code through. `extra` are variables the caller adds (the environment passes through otherwise, ER-47).
pub fn run(
    program: &Path,
    class: Class,
    env: &PluginEnv,
    args: &[String],
    cwd: &Path,
    hang_limit: Duration,
) -> Result<Ended, ToolError> {
    let spawn = |e: String| {
        ToolError::Spawn(format!(
            "plugin {} could not be started: {e}",
            program.display()
        ))
    };
    match class {
        Class::Wrapper => {
            let mut cmd = paddock_proc::attached_command(program);
            cmd.args(args).current_dir(cwd).envs(env.vars());
            let status = cmd.status().map_err(|e| spawn(e.to_string()))?;
            let code = code_of(&status);
            Ok(Ended {
                code,
                decoded: decode(code),
                stdout: String::new(),
                stderr: String::new(),
                report: None,
            })
        }
        Class::Report => {
            let mut cmd = paddock_proc::command(program);
            cmd.args(args).current_dir(cwd).envs(env.vars());
            let out = paddock_proc::run_bounded(cmd, Limits::new(hang_limit))
                .map_err(|e| spawn(e.to_string()))?;
            let (stdout, stderr) = (out.stdout_text(), out.stderr_text());
            let code = match out.outcome {
                Outcome::Exited(s) => code_of(&s),
                Outcome::TimedOut | Outcome::OutputCap => 1,
            };
            let decoded = match out.outcome {
                Outcome::Exited(_) => decode(code),
                Outcome::TimedOut => {
                    format!("no end within {} s (hang limit)", hang_limit.as_secs())
                }
                Outcome::OutputCap => "output beyond the cap".into(),
            };
            let report = if env.json && out.success() {
                Some(one_object(&stdout)?)
            } else {
                None
            };
            Ok(Ended {
                code,
                decoded,
                stdout,
                stderr,
                report,
            })
        }
    }
}

/// The contract's output rule: standard output is exactly one JSON object (surrounding whitespace allowed, nothing else).
pub fn one_object(stdout: &str) -> Result<Value, ToolError> {
    match serde_json::from_str::<Value>(stdout.trim()) {
        Ok(v @ Value::Object(_)) => Ok(v),
        Ok(_) => Err(ToolError::BadOutput(
            "a plugin in JSON mode printed JSON that is not one object".into(),
        )),
        Err(e) => Err(ToolError::BadOutput(format!(
            "a plugin in JSON mode printed more or less than one JSON object ({e})"
        ))),
    }
}

fn code_of(status: &std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return 128 + sig;
        }
    }
    status.code().unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes_are_decoded_by_name_signal_or_number() {
        assert_eq!(decode(0), "ok");
        assert_eq!(decode(4), "refused");
        assert_eq!(decode(130), "interrupted");
        assert_eq!(decode(137), "signal 9");
        assert_eq!(decode(127), "exit 127: not found");
        assert_eq!(decode(77), "exit 77 (0x4D): not a contract code");
        assert!(
            decode(-1073740791).contains("0xC0000409"),
            "{}",
            decode(-1073740791)
        );
    }

    #[test]
    fn the_output_rule_is_exactly_one_object() {
        assert!(one_object("  {\"ok\":true}\n").is_ok());
        for bad in ["", "[]", "1", "{\"a\":1}{\"b\":2}", "note\n{\"a\":1}", "{"] {
            assert!(
                matches!(one_object(bad), Err(ToolError::BadOutput(_))),
                "{bad:?}"
            );
        }
    }
}
