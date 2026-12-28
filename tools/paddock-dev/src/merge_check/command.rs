// Extracted from mod.rs (user decision 417): one file per concern, so a change edits one place.
use super::{CliError, Exit, Report, Request, check, clean_report, findings_text, json};

/// `./dev merge check`. Detector findings are an error (exit 5), so the text goes to standard error like every other failure.
/// A stale generated file is exit 5 and a generator check that could not look is exit 6, both with their `::error::` lines; the
/// member gate (`--gates`) adds its own rows and, once enforced, the same two exits.
pub fn command(req: &Request) -> Result<Report, CliError> {
    let (label, found, steps, result) = check(req)?;
    let lines = steps.text();
    let exit = steps.exit();
    if !found.is_empty() {
        let mut text = findings_text(&label, &found);
        if let Some(l) = lines {
            text.push('\n');
            text.push_str(&l);
        }
        return Err(CliError::new(Exit::Findings, text));
    }
    let mut report = clean_report(&label, &result);
    if let Some(l) = lines {
        report.text.push('\n');
        report.text.push_str(&l);
    }
    for (k, v) in steps.data() {
        report.data[k] = v;
    }
    Ok(if exit == Exit::Ok { report } else { report.with_exit(exit) })
}

/// `./dev merge check --json`: one object on standard output. Findings are `"ok": false, "kind": "findings"` with the
/// structured list (`kind`, `subject`, `detail`), and the text goes to standard error as without `--json`. `"generators"` holds
/// the generator checks' results when they ran, `"gates"` the member gate's.
pub fn command_json(req: &Request, out: &mut dyn std::io::Write, err: &mut dyn std::io::Write) -> i32 {
    match check(req) {
        Err(e) => paddock_cli::finish(paddock_cli::Format::Json, Err(e), out, err).code(),
        Ok((label, found, steps, result)) if found.is_empty() => {
            let exit = steps.exit();
            let mut report = clean_report(&label, &result);
            if let Some(l) = steps.text() {
                report.text.push('\n');
                report.text.push_str(&l);
            }
            for (k, v) in steps.data() {
                report.data[k] = v;
            }
            let report = if exit == Exit::Ok { report } else { report.with_exit(exit) };
            paddock_cli::finish(paddock_cli::Format::Json, Ok(report), out, err).code()
        }
        Ok((label, found, steps, result)) => {
            let mut text = findings_text(&label, &found);
            if let Some(l) = steps.text() {
                text.push('\n');
                text.push_str(&l);
            }
            let mut object = json!({
                "ok": false,
                "kind": "findings",
                "exit": Exit::Findings.code(),
                "merge": label,
                "result": result,
                "error": text,
                "findings": found.iter().map(|f| json!({"kind": f.kind.name(), "subject": f.subject, "detail": f.detail, "excerpts": f.excerpts})).collect::<Vec<_>>(),
                "generators": serde_json::Value::Null,
            });
            for (k, v) in steps.data() {
                object[k] = v;
            }
            paddock_cli::note(out, &format!("{object}"));
            paddock_cli::note(err, &format!("error: {text}"));
            Exit::Findings.code()
        }
    }
}
