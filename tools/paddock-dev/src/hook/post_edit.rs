//! `dev hook post-edit-rustfmt`: Claude Code's PostToolUse hook for `Edit` and `Write` (speed lever 5, 2026-12-17).
//!
//! After an agent writes a `.rs` file, the file is run through the pinned rustfmt, so the push gate's `fmt` row does not fail on it
//! (8.6 % of the `fmt` rows were red, each a whole gate cycle). The toolchain is the one `rust-toolchain.toml` pins (rustup reads it
//! from the file's folder upwards) and the options are the file's workspace `rustfmt.toml` (rustfmt finds it the same way).
//!
//! Only the edited file is touched: its text goes to rustfmt on standard input and the formatted text comes back, so rustfmt never
//! follows `mod` declarations into files the agent did not edit (`rustfmt <file>` would format a whole crate from `lib.rs`).
//!
//! The hook never fails the edit (ER-36: a hook that judges text only warns): input it cannot read, a file that is gone, a rustfmt
//! that is missing or refuses (a syntax error in a half-made edit) each print one line on standard error and the exit code stays 0.
//! Nothing is written unless rustfmt answered with different, non-empty text.

use super::MAX_INPUT;
use super::input::ToolCall;
use crate::input_hash::Exec;
use std::io::{Read, Write};
use std::path::Path;

/// The tools whose calls write a file this hook may format.
const EDIT_TOOLS: [&str; 3] = ["Edit", "Write", "MultiEdit"];

/// The family's Rust edition (every workspace's `edition` is 2024); rustfmt reads the rest from the folder's `rustfmt.toml`.
const EDITION: &str = "2024";

/// A file larger than this is left alone: rustfmt on standard input has a limit of its own and no hand-written file is this large.
const MAX_FILE: u64 = 4 << 20;

/// Reads one PostToolUse call from `stdin` and formats the `.rs` file it wrote through `exec` (rustfmt). Always returns 0.
pub fn post_edit_rustfmt(stdin: &mut dyn Read, err: &mut dyn Write, exec: &dyn Exec) -> i32 {
    let mut raw = Vec::new();
    if let Err(e) = stdin.take(MAX_INPUT + 1).read_to_end(&mut raw) {
        let _ = writeln!(
            err,
            "paddock-dev hook: rustfmt skipped, standard input could not be read ({})",
            e.kind()
        );
        return 0;
    }
    if raw.len() as u64 > MAX_INPUT {
        let _ = writeln!(err, "paddock-dev hook: rustfmt skipped, the input is larger than {MAX_INPUT} bytes");
        return 0;
    }
    let call = match ToolCall::parse(&String::from_utf8_lossy(&raw)) {
        Ok(c) => c,
        Err(why) => {
            let _ = writeln!(err, "paddock-dev hook: rustfmt skipped, malformed input ({why})");
            return 0;
        }
    };
    let Some(path) = call
        .file_path
        .as_deref()
        .filter(|p| EDIT_TOOLS.contains(&call.tool_name.as_str()) && p.ends_with(".rs"))
    else {
        return 0;
    };
    if let Err(why) = format_file(Path::new(path), exec) {
        let _ = writeln!(
            err,
            "paddock-dev hook: rustfmt skipped for {path}: {why}; run `rustfmt --edition {EDITION} {path}` before pushing"
        );
    }
    0
}

/// Formats one file in place; `Ok` when it was formatted already or now is.
fn format_file(path: &Path, exec: &dyn Exec) -> Result<(), String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("cannot read it ({})", e.kind()))?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return Err("not a regular file or larger than 4 MiB".to_string());
    }
    let source = std::fs::read(path).map_err(|e| format!("cannot read it ({})", e.kind()))?;
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let formatted = exec
        .run("rustfmt", &["--edition", EDITION], dir, Some(&source))
        .map_err(|e| format!("rustfmt refused ({})", first_line(&e.to_string())))?;
    if formatted.trim().is_empty() || formatted.as_bytes() == source {
        return Ok(());
    }
    // The agent may have written again while rustfmt ran: write only over the text that was formatted.
    if std::fs::read(path).map_err(|e| format!("cannot read it again ({})", e.kind()))? != source {
        return Err("the file changed while rustfmt ran".to_string());
    }
    std::fs::write(path, formatted).map_err(|e| format!("cannot write it ({})", e.kind()))
}

/// The first line of a message, so one hook line stays one line.
fn first_line(text: &str) -> &str {
    text.lines().find(|l| !l.trim().is_empty()).unwrap_or("no message").trim()
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_cli::CliError;
    use std::cell::RefCell;

    /// One recorded start: its arguments, working folder and standard input.
    type Call = (Vec<String>, std::path::PathBuf, Vec<u8>);

    /// A rustfmt stand-in: answers with `reply` and records each call (args, cwd, stdin).
    struct Stub {
        reply: Result<String, String>,
        calls: RefCell<Vec<Call>>,
    }

    impl Stub {
        fn new(reply: Result<&str, &str>) -> Stub {
            Stub {
                reply: reply.map(str::to_string).map_err(str::to_string),
                calls: RefCell::new(Vec::new()),
            }
        }
    }

    impl Exec for Stub {
        fn run(&self, program: &str, args: &[&str], cwd: &Path, stdin: Option<&[u8]>) -> Result<String, CliError> {
            assert_eq!(program, "rustfmt");
            self.calls.borrow_mut().push((
                args.iter().map(|a| a.to_string()).collect(),
                cwd.to_path_buf(),
                stdin.unwrap_or_default().to_vec(),
            ));
            self.reply.clone().map_err(CliError::failure)
        }
    }

    fn call(tool: &str, path: &str) -> String {
        format!(r#"{{"hook_event_name":"PostToolUse","tool_name":"{tool}","tool_input":{{"file_path":"{path}"}},"tool_response":{{}}}}"#)
    }

    fn run(input: &str, exec: &dyn Exec) -> (i32, String) {
        let mut err = Vec::new();
        let code = post_edit_rustfmt(&mut input.as_bytes(), &mut err, exec);
        (code, String::from_utf8(err).unwrap())
    }

    #[test]
    fn an_edited_rust_file_is_replaced_by_what_rustfmt_answers() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        std::fs::write(&file, "fn  a( ){}\n").unwrap();
        let stub = Stub::new(Ok("fn a() {}\n"));
        let (code, err) = run(&call("Edit", file.to_str().unwrap()), &stub);
        assert_eq!((code, err.as_str()), (0, ""));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "fn a() {}\n");
        let calls = stub.calls.borrow();
        assert_eq!(calls.len(), 1, "one rustfmt start for one file");
        assert_eq!(calls[0].0, ["--edition", "2024"]);
        assert_eq!(
            calls[0].1,
            dir.path(),
            "rustfmt starts in the file's folder, so it finds the workspace's rustfmt.toml and the pinned toolchain"
        );
        assert_eq!(
            calls[0].2, b"fn  a( ){}\n",
            "the file's own text goes in on standard input: no mod file is followed"
        );
    }

    #[test]
    fn write_and_multiedit_are_formatted_too() {
        for tool in ["Write", "MultiEdit"] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("a.rs");
            std::fs::write(&file, "fn  a( ){}\n").unwrap();
            run(&call(tool, file.to_str().unwrap()), &Stub::new(Ok("fn a() {}\n")));
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "fn a() {}\n", "{tool}");
        }
    }

    #[test]
    fn other_files_and_other_tools_start_no_rustfmt() {
        let dir = tempfile::tempdir().unwrap();
        let ts = dir.path().join("a.ts");
        let rs = dir.path().join("a.rs");
        std::fs::write(&ts, "x").unwrap();
        std::fs::write(&rs, "x").unwrap();
        let stub = Stub::new(Ok("changed"));
        for input in [
            call("Edit", ts.to_str().unwrap()),
            call("Bash", rs.to_str().unwrap()),
            call("NotebookEdit", rs.to_str().unwrap()),
        ] {
            assert_eq!(run(&input, &stub), (0, String::new()), "{input}");
        }
        assert!(stub.calls.borrow().is_empty());
        assert_eq!(std::fs::read_to_string(&rs).unwrap(), "x");
    }

    #[test]
    fn a_file_rustfmt_leaves_as_it_is_is_not_written_again() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        std::fs::write(&file, "fn a() {}\n").unwrap();
        let before = std::fs::metadata(&file).unwrap().modified().unwrap();
        run(&call("Edit", file.to_str().unwrap()), &Stub::new(Ok("fn a() {}\n")));
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), before);
    }

    #[test]
    fn a_rustfmt_that_fails_or_answers_nothing_leaves_the_file_and_the_edit_alone() {
        for reply in [Err("error: expected one of `;`\nsecond line"), Ok(""), Ok("  \n")] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("a.rs");
            std::fs::write(&file, "fn a( {\n").unwrap();
            let (code, err) = run(&call("Edit", file.to_str().unwrap()), &Stub::new(reply));
            assert_eq!(code, 0);
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "fn a( {\n");
            if reply.is_err() {
                assert_eq!(err.lines().count(), 1, "one line: {err}");
                assert!(err.contains("rustfmt skipped for") && err.contains("expected one of"), "{err}");
                assert!(!err.contains("second line"));
            } else {
                assert_eq!(err, "");
            }
        }
    }

    #[test]
    fn unreadable_input_and_a_missing_file_print_one_line_and_exit_0() {
        let stub = Stub::new(Ok("x"));
        for input in ["", "not json", "{}", &call("Edit", "/nonexistent-folder/a.rs")] {
            let (code, err) = run(input, &stub);
            assert_eq!(code, 0, "{input}");
            assert_eq!(err.lines().count(), 1, "{input}: {err}");
            assert!(!err.contains("not json"), "the input is never echoed");
        }
        assert!(stub.calls.borrow().is_empty());
    }

    /// Positive control (ER-33): the real rustfmt, with the `rustfmt.toml` of the file's folder, formats the file.
    #[test]
    fn the_real_rustfmt_formats_the_file_by_its_folders_rustfmt_toml() {
        let probe = crate::input_hash::Real.run("rustfmt", &["--version"], Path::new("."), None);
        if probe.is_err() {
            paddock_testkit::not_measured!(
                "rustfmt is not installed",
                "install rustfmt (rustup component add rustfmt) and run the test again"
            );
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("rustfmt.toml"), "max_width = 40\n").unwrap();
        let file = dir.path().join("a.rs");
        std::fs::write(&file, "fn  a( ){let x=foo(aaaaaaaaaa,bbbbbbbbbb,cccccccccc);}\n").unwrap();
        let (code, err) = run(&call("Edit", file.to_str().unwrap()), &crate::input_hash::Real);
        assert_eq!((code, err.as_str()), (0, ""));
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(
            text.starts_with("fn a() {\n    let x = foo(\n        aaaaaaaaaa,") && text.ends_with("cccccccccc,\n    );\n}\n"),
            "narrow width from rustfmt.toml applies: {text}"
        );
    }
}
