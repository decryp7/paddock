//! How a step's output is read. Cargo build rows run with `--message-format=json-render-diagnostics`: diagnostics stay on stderr,
//! rendered, and the JSON lines are dropped from a failure's tail ([`without_json`]), so the row's log stays readable. Pure: text in,
//! text out.

/// How a step's output is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Progress {
    /// As plain lines.
    #[default]
    Lines,
    /// Cargo's JSON messages (`--message-format=json-render-diagnostics`).
    CargoJson,
}

/// The flag a [`Progress::CargoJson`] step's cargo is given.
pub const CARGO_JSON: &str = "--message-format=json-render-diagnostics";

/// `args` with [`CARGO_JSON`] added before a `--` (the arguments for the tool cargo runs), or at the end.
pub fn with_cargo_json(args: &[String]) -> Vec<String> {
    if args.iter().any(|a| a.starts_with("--message-format")) {
        return args.to_vec();
    }
    let at = args.iter().position(|a| a == "--").unwrap_or(args.len());
    let mut out = args.to_vec();
    out.insert(at, CARGO_JSON.to_string());
    out
}

/// Whether `line` is a JSON message of cargo (any reason).
fn is_json(line: &str) -> bool {
    line.starts_with("{\"reason\":")
}

/// `text` without cargo's JSON message lines: what a failure's tail shows of a [`Progress::CargoJson`] step.
pub fn without_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for l in text.lines().filter(|l| !is_json(l)) {
        out.push_str(l);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNIT: &str = r#"{"reason":"compiler-artifact","package_id":"x 0.1.0","target":{"name":"x"},"fresh":false}"#;
    const SCRIPT: &str = r#"{"reason":"build-script-executed","package_id":"x 0.1.0"}"#;

    #[test]
    fn the_json_flag_goes_before_the_tool_arguments_and_only_once() {
        let a: Vec<String> = ["clippy", "--workspace", "--", "-D", "warnings"].map(String::from).to_vec();
        assert_eq!(
            with_cargo_json(&a).join(" "),
            format!("clippy --workspace {CARGO_JSON} -- -D warnings")
        );
        let b: Vec<String> = ["test", "--doc"].map(String::from).to_vec();
        assert_eq!(with_cargo_json(&b).join(" "), format!("test --doc {CARGO_JSON}"));
        let c = with_cargo_json(&a);
        assert_eq!(with_cargo_json(&c), c);
    }

    #[test]
    fn a_failure_tail_drops_the_json_lines_and_keeps_the_rendered_diagnostics() {
        let text = format!("{UNIT}\nerror: this is the lint\n  --> src/a.rs:1:1\n{SCRIPT}\n");
        assert_eq!(without_json(&text), "error: this is the lint\n  --> src/a.rs:1:1\n");
    }
}
