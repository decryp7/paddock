// Extracted from mod.rs (user decision 417): one file per concern, so a change edits one place.
use super::{Finding, Kind, Report, json};

/// The `::error::` line for a check that could not look (ER-27, ADR 0089).
pub(super) fn not_measured(why: &str) -> String {
    format!(
        "::error::merge check NOT MEASURED: {why}. Next step: fix what is named, then run it again; a merge that was not measured is not a merge that passed."
    )
}

/// The findings as text: a header, one line per finding in one format, and the `::error::` line with the next step.
pub(super) fn findings_text(label: &str, found: &[Finding]) -> String {
    let mut lines = vec![format!("merge check: {label}: {} finding(s)", found.len())];
    for f in found {
        lines.push(format!("  [{}] {}: {}", f.kind.name(), f.subject, f.detail));
        lines.extend(f.excerpts.iter().map(|e| format!("      {e}")));
    }
    let hack = found.iter().filter(|f| f.kind == Kind::WorkspaceHack).count();
    let measurement = found.iter().filter(|f| f.kind == Kind::Measurement).count();
    let mut next = Vec::new();
    if hack + measurement < found.len() {
        next.push("restore what was dropped, or if it was meant, say so in the merge message with `Hunks-dropped: <path>: <reason>`, `Reverted: <path>: <reason>` or `Tests-removed: <name>: <reason>`".to_string());
    }
    if measurement > 0 {
        next.push("make the merge again without the measurement branch (no merge message excuses it)".to_string());
    }
    if hack > 0 {
        next.push("run `cargo hakari generate` in crates/ and refresh the lockfiles that list a changed crate (a merge message cannot excuse a stale workspace-hack; if cargo-hakari could not run, install it with `cargo install --locked cargo-hakari` and run `cargo hakari generate --diff` yourself)".to_string());
    }
    let causes: Vec<String> = found
        .iter()
        .map(|f| format!("[{}] {}: {}", f.kind.name(), f.subject, f.detail))
        .collect();
    lines.push(format!(
        "::error::{label}: {} finding(s): {}. Next step: {}, then run it again.",
        found.len(),
        causes.join("; "),
        next.join("; and ")
    ));
    lines.join("\n")
}

pub(super) fn clean_report(label: &str, result: &serde_json::Value) -> Report {
    Report::new(
        json!({"outcome": "clean", "merge": label, "result": result}),
        format!("merge check: {label}: nothing a parent added is missing from the result."),
    )
}
