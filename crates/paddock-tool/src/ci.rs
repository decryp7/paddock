//! What a tool prints in CI (ADR 0022 G.5, ER-27): exactly one `::error::` line per failure (the cause, then `Next step:`), a plain
//! `path:line: message` line for a finding (Gitea Actions ignores annotations, so the line is log text), and the tail of the log in a
//! collapsed group.

use crate::mask::Masker;
use paddock_cli::CliError;

/// The lines of the log tail printed on a failure.
pub const TAIL_LINES: usize = 200;

/// Whether the run is CI: `CI` set and not empty or `false`/`0`.
pub fn is_ci(get: impl Fn(&str) -> Option<String>) -> bool {
    get("CI").is_some_and(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "" | "0" | "false"))
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The one `::error::` line of a failure: `::error::<tool>: <cause> Next step: <hint>`, on one line, values masked. Without a hint the
/// line says there is none to give, so every failure still ends in a next step.
pub fn error_line(tool: &str, e: &CliError, mask: &Masker) -> String {
    let hint = if e.hint.trim().is_empty() {
        "read the log named above".to_string()
    } else {
        one_line(&e.hint)
    };
    mask.apply(&format!(
        "::error::{tool}: {} Next step: {hint}",
        one_line(&e.message)
    ))
}

/// The plain line of a finding: `path:line: message`.
pub fn finding_line(path: &str, line: u32, message: &str, mask: &Masker) -> String {
    mask.apply(&format!("{path}:{line}: {}", one_line(message)))
}

/// The last [`TAIL_LINES`] lines of the log in a collapsed group named for the log file.
pub fn tail_group(log_name: &str, log_text: &str, mask: &Masker) -> Vec<String> {
    let lines: Vec<&str> = log_text.lines().collect();
    let from = lines.len().saturating_sub(TAIL_LINES);
    let mut out = vec![format!(
        "::group::last {} lines of {log_name}",
        lines.len() - from
    )];
    out.extend(lines[from..].iter().map(|l| mask.apply(l)));
    out.push("::endgroup::".into());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_is_one_error_line_with_its_cause_and_next_step_and_no_secret() {
        let m = Masker::from_names("T", |_| Some("hunter22".into()));
        let e = CliError::failure("push to hunter22 failed\nremote said no")
            .with_hint("check the\ntoken");
        let l = error_line("devkit", &e, &m);
        assert_eq!(
            l,
            "::error::devkit: push to *** failed remote said no Next step: check the token"
        );
        assert_eq!(l.lines().count(), 1);
        let none = error_line("devkit", &CliError::failure("x"), &m);
        assert!(
            none.ends_with("Next step: read the log named above"),
            "{none}"
        );
    }

    #[test]
    fn a_finding_is_a_plain_line_and_the_tail_is_a_bounded_group() {
        let m = Masker::default();
        assert_eq!(
            finding_line("a/b.rs", 7, "bad  thing", &m),
            "a/b.rs:7: bad thing"
        );
        let log: String = (0..300).map(|i| format!("l{i}\n")).collect();
        let g = tail_group("devkit.log", &log, &m);
        assert_eq!(g.len(), TAIL_LINES + 2);
        assert_eq!(g[0], "::group::last 200 lines of devkit.log");
        assert_eq!(g[1], "l100");
        assert_eq!(g.last().map(String::as_str), Some("::endgroup::"));
        assert_eq!(tail_group("x", "", &m).len(), 2);
    }

    #[test]
    fn ci_is_the_ci_variable_unless_it_is_empty_false_or_zero() {
        for (v, want) in [
            ("true", true),
            ("1", true),
            ("", false),
            ("false", false),
            ("0", false),
            ("FALSE", false),
        ] {
            assert_eq!(is_ci(|_| Some(v.to_string())), want, "{v:?}");
        }
        assert!(!is_ci(|_| None));
    }
}
