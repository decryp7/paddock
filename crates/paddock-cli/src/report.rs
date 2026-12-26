use crate::{CliError, Exit, Format};
use serde_json::{Map, Value, json};
use std::io::Write;

/// A successful result: the data for JSON mode, the text for people, and the exit code (`Ok`, or `Findings` when a
/// check found something).
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    /// Merged into the JSON object next to `"ok": true` (an object's fields) or stored as `"result"` (anything else).
    pub data: Value,
    /// What people see.
    pub text: String,
    /// `Exit::Ok` or `Exit::Findings`.
    pub exit: Exit,
}

impl Report {
    /// A result that ends with exit 0.
    pub fn new(data: Value, text: impl Into<String>) -> Report {
        Report {
            data,
            text: text.into(),
            exit: Exit::Ok,
        }
    }

    /// Ends with `exit` instead (`Exit::Findings`).
    pub fn with_exit(mut self, exit: Exit) -> Report {
        self.exit = exit;
        self
    }

    /// The JSON object printed in JSON mode.
    pub fn json(&self) -> Value {
        let mut m = Map::new();
        m.insert("ok".into(), Value::Bool(true));
        match &self.data {
            Value::Object(o) => m.extend(
                o.iter()
                    .filter(|(k, _)| k.as_str() != "ok")
                    .map(|(k, v)| (k.clone(), v.clone())),
            ),
            Value::Null => {}
            other => {
                m.insert("result".into(), other.clone());
            }
        }
        Value::Object(m)
    }
}

/// The JSON object printed when a command fails in JSON mode.
pub fn error_json(e: &CliError) -> Value {
    json!({"ok": false, "error": e.message, "hint": e.hint, "exit": e.exit.code(), "kind": e.exit.name()})
}

/// Writes the outcome of a command and returns the exit code: the result to `out` (text or one JSON object), a failure
/// to `err` as text, or to `out` as the JSON error object (so a script reads one stream) and its text to `err` as well.
/// A closed pipe does not change the exit code; a result that could not be written for another reason (a full disk) is a failure.
pub fn finish(
    format: Format,
    result: Result<Report, CliError>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Exit {
    match result {
        Ok(r) => {
            let written = match format {
                Format::Json => print(out, err, &format!("{}\n", r.json())),
                Format::Text if r.text.is_empty() => Exit::Ok,
                Format::Text => print(out, err, &format!("{}\n", r.text.trim_end_matches('\n'))),
            };
            if written == Exit::Ok { r.exit } else { written }
        }
        Err(e) => {
            if format == Format::Json {
                // Its own exit code stands: the command failed before this.
                print(out, err, &format!("{}\n", error_json(&e)));
            }
            note(err, &format!("error: {}", e.text()));
            e.exit
        }
    }
}

/// Writes `text` to `out`. Whoever closed the pipe wants no more, so that is [`Exit::Ok`]; any other error is said on `err` and is
/// [`Exit::Failure`], because the text is lost.
pub fn print(out: &mut dyn Write, err: &mut dyn Write, text: &str) -> Exit {
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Err(why) if why.kind() != std::io::ErrorKind::BrokenPipe => {
            note(
                err,
                &format!("error: the output could not be written: {why}"),
            );
            Exit::Failure
        }
        _ => Exit::Ok,
    }
}

/// Writes the line `text` for the person to `err`.
pub fn note(err: &mut dyn Write, text: &str) {
    #[expect(
        clippy::let_underscore_must_use,
        reason = "the errors are the last place to tell somebody; when they are closed, nobody listens any more"
    )]
    let _ = writeln!(err, "{text}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::FailAfter;

    fn run(format: Format, r: Result<Report, CliError>) -> (Exit, String, String) {
        let (mut o, mut e) = (Vec::new(), Vec::new());
        let x = finish(format, r, &mut o, &mut e);
        (
            x,
            String::from_utf8(o).unwrap(),
            String::from_utf8(e).unwrap(),
        )
    }

    #[test]
    fn json_is_one_object_and_text_is_for_people() {
        let (x, o, e) = run(
            Format::Json,
            Ok(Report::new(json!({"count": 3}), "3 items")),
        );
        assert_eq!(x, Exit::Ok);
        assert_eq!(
            serde_json::from_str::<Value>(o.trim()).unwrap(),
            json!({"ok": true, "count": 3})
        );
        assert!(e.is_empty());
        let (_, o, _) = run(
            Format::Text,
            Ok(Report::new(json!({"count": 3}), "3 items\n")),
        );
        assert_eq!(o, "3 items\n");
        let (_, o, _) = run(Format::Text, Ok(Report::new(Value::Null, "")));
        assert!(o.is_empty());
    }

    #[test]
    fn non_object_data_goes_under_result_and_ok_cannot_be_overridden() {
        assert_eq!(
            Report::new(json!([1, 2]), "").json(),
            json!({"ok": true, "result": [1, 2]})
        );
        assert_eq!(
            Report::new(json!({"ok": false, "a": 1}), "").json(),
            json!({"ok": true, "a": 1})
        );
        assert_eq!(Report::new(Value::Null, "").json(), json!({"ok": true}));
    }

    #[test]
    fn findings_end_with_their_own_code() {
        let (x, _, _) = run(
            Format::Text,
            Ok(Report::new(Value::Null, "2 findings").with_exit(Exit::Findings)),
        );
        assert_eq!(x, Exit::Findings);
    }

    #[test]
    fn failures_name_the_next_step_in_both_modes() {
        let err = || CliError::not_running("Pitwall", "Start the app, then try again.");
        let (x, o, e) = run(Format::Text, Err(err()));
        assert_eq!((x, o.as_str()), (Exit::NotRunning, ""));
        assert_eq!(
            e,
            "error: Pitwall is not running. Start the app, then try again.\n"
        );
        let (x, o, e) = run(Format::Json, Err(err()));
        assert_eq!(x.code(), 3);
        let v: Value = serde_json::from_str(o.trim()).unwrap();
        assert_eq!(v["ok"], false);
        assert_eq!(v["exit"], 3);
        assert_eq!(v["kind"], "not-running");
        assert_eq!(v["hint"], "Start the app, then try again.");
        assert!(e.starts_with("error: "));
    }

    #[test]
    fn a_result_that_cannot_be_written_is_a_failure() {
        struct Full;
        impl Write for Full {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::StorageFull.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut said = Vec::new();
        let report = Report::new(Value::Null, "2 findings").with_exit(Exit::Findings);
        let exit = finish(Format::Text, Ok(report), &mut Full, &mut said);
        assert_eq!(exit, Exit::Failure);
        let said = String::from_utf8(said).unwrap();
        assert!(said.contains("could not be written"), "{said}");
        let exit = finish(
            Format::Json,
            Err(CliError::usage("x")),
            &mut Full,
            &mut Vec::new(),
        );
        assert_eq!(exit, Exit::Usage);
    }

    #[test]
    fn a_closed_pipe_keeps_the_exit_code() {
        assert_eq!(
            finish(
                Format::Json,
                Ok(Report::new(Value::Null, "")),
                &mut FailAfter(0),
                &mut FailAfter(0)
            ),
            Exit::Ok
        );
        assert_eq!(
            finish(
                Format::Json,
                Err(CliError::usage("x")),
                &mut FailAfter(0),
                &mut FailAfter(0)
            ),
            Exit::Usage
        );
    }
}
