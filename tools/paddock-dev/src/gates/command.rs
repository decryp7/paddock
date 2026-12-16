//! The `./dev gates` subcommands: argument handling and output only.

use super::{
    checks::{Check, Kind},
    ci, edge, evaluate,
    first_green::{self, FLIP_MARKER},
    register::{self, Date, Register},
};
use crate::repo_root::repo_root;
use paddock_cli::{CliError, Report};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// `dev gates model`.
pub fn model(root: Option<&Path>) -> Result<Report, CliError> {
    let root = repo_root(root)?;
    let src = edge::load_sources(&root).map_err(CliError::failure)?;
    let m = ci::build(&src);
    let lines: Vec<Value> = m
        .lines
        .iter()
        .map(|l| {
            json!({
                "file": l.file, "line": l.line, "root": l.root, "job": l.job, "app": l.app, "os": l.os, "cwd": l.cwd,
                "text": l.text, "origin": l.origin, "planned": l.planned,
                "levels": l.levels.iter().map(|(k, v)| (k.name().to_string(), format!("{v:?}"))).collect::<std::collections::BTreeMap<_, _>>(),
            })
        })
        .collect();
    let text = format!(
        "{} commands, {} roots, {} workflows and {} actions reached, {} problems",
        m.lines.len(),
        m.roots.len(),
        m.workflows.len(),
        m.actions.len(),
        m.problems.len()
    );
    Ok(Report::new(
        json!({"lines": lines, "roots": m.roots, "workflows": m.workflows.keys().collect::<Vec<_>>(), "actions": m.actions.keys().collect::<Vec<_>>(), "problems": m.problems}),
        text,
    ))
}

/// Arguments of `dev gates check`.
pub struct CheckArgs {
    /// The root.
    pub root: Option<PathBuf>,
    /// A release tag about to be made.
    pub release_tag: Option<String>,
    /// Report findings but exit clean.
    pub warn: bool,
    /// The revision the register may only shrink against.
    pub base: String,
    /// Where the check runs ([`paddock_approvals::Stage`]).
    pub stage: paddock_approvals::Stage,
}

/// `dev gates check`.
/// `dev_commands` is the command tree of `./dev` (every visible subcommand path), handed in by the one place that owns it, `cli`: this
/// module never imports `cli`, which imports every command (conformance C155 follows import edges). `probes` is `probe::coverage()`, handed
/// in for the same reason: `probe` imports the scanners of this module.
pub fn check(a: &CheckArgs, dev_commands: std::collections::BTreeSet<String>, probes: Vec<evaluate::ProbeRow>) -> Result<Report, CliError> {
    let root = repo_root(a.root.as_deref())?;
    let started = std::time::Instant::now();
    // First, so that a sparse checkout is named by one line before anything reads the tree.
    if let Some(line) = edge::sparse_problem(&root) {
        return Err(CliError::failure(line));
    }
    let tree = edge::GitTree::open(&root).map_err(CliError::failure)?;
    let sources = edge::load_sources(&root).map_err(CliError::failure)?;
    let planner = edge::planner(&root);
    let history = edge::register_history(&root, &a.base);
    let register_text = std::fs::read_to_string(root.join("docs/gates.toml")).ok();
    let base_register_text = edge::base_register(&root, &a.base);
    let new_entry_findings = edge::new_entry_findings(&root, register_text.as_deref(), base_register_text.as_deref());
    let input = evaluate::Input {
        tree: &tree,
        sources: &sources,
        conformance_list: edge::conformance_json(&root, "list"),
        conformance_commands: edge::conformance_json(&root, "commands").ok(),
        dev_commands,
        probes,
        register_text,
        base_register_text,
        history: history.clone().unwrap_or_default(),
        history_error: history.as_ref().err().cloned(),
        today: Date::today(),
        release_tag: a.release_tag.clone(),
        planner: &planner,
        warn: a.warn,
        shallow: edge::is_shallow(&root),
        stage: a.stage,
        new_entry_findings,
    };
    let out = evaluate::evaluate(&input);
    let table = evaluate::summary(&out.rows);
    let mut text = String::new();
    for f in &out.findings {
        text.push_str(&f.annotation());
        text.push('\n');
    }
    for w in &out.warnings {
        text.push_str(&w.warning());
        text.push('\n');
    }
    text.push_str(&format!(
        "\nC100: {} checks, {} findings, {} warnings ({} ms)\n\n{table}",
        out.rows.len(),
        out.findings.len(),
        out.warnings.len(),
        started.elapsed().as_millis()
    ));
    let findings: Vec<Value> = out
        .findings
        .iter()
        .map(|f| json!({"file": f.file, "line": f.line, "id": f.id, "message": f.message, "fix": f.fix}))
        .collect();
    let warnings: Vec<Value> = out
        .warnings
        .iter()
        .map(|f| json!({"file": f.file, "line": f.line, "id": f.id, "message": f.message, "fix": f.fix}))
        .collect();
    let report = Report::new(
        json!({"findings": findings, "warnings": warnings, "checks": out.rows.len(), "warn": a.warn}),
        text,
    );
    Ok(if out.findings.is_empty() || a.warn {
        report
    } else {
        report.with_exit(paddock_cli::Exit::Findings)
    })
}

/// `dev gates list --json`: every check with its gating.
/// `dev_commands` and `probes`: as for [`check`]. `resolve` answers, for the flip commit of a check that is blocking now, its first
/// complete green run (user decision 495: derived from the verdict records, never written; the edge passes the reader of
/// `./dev ci landing-held`).
pub fn list(
    root: Option<&Path>,
    base: &str,
    dev_commands: std::collections::BTreeSet<String>,
    probes: Vec<evaluate::ProbeRow>,
    resolve: &mut dyn FnMut(&str) -> first_green::FirstGreen,
) -> Result<Report, CliError> {
    let root = repo_root(root)?;
    let tree = edge::GitTree::open(&root).map_err(CliError::failure)?;
    let sources = edge::load_sources(&root).map_err(CliError::failure)?;
    let planner = edge::planner(&root);
    let input = evaluate::Input {
        tree: &tree,
        sources: &sources,
        conformance_list: edge::conformance_json(&root, "list"),
        conformance_commands: None,
        dev_commands,
        probes,
        register_text: std::fs::read_to_string(root.join("docs/gates.toml")).ok(),
        base_register_text: edge::base_register(&root, base),
        history: Vec::new(),
        history_error: None,
        today: Date::today(),
        release_tag: None,
        planner: &planner,
        warn: true,
        shallow: false,
        stage: paddock_approvals::Stage::Landing,
        // `list` reports gating, not the landing rule: nothing is run here.
        new_entry_findings: Default::default(),
    };
    let out = evaluate::evaluate(&input);
    let (reg, _) = register::parse(input.register_text.as_deref().unwrap_or(""));
    // The flip commit of each check that left `[[report_only]]` (one read of the register's history), and what it stands for.
    let flips = match edge::register_history(&root, base) {
        Ok(versions) => Ok(first_green::flip_commits(&versions)),
        Err(why) => Err(format!("the register's history cannot be read ({why})")),
    };
    let mut derived: BTreeMap<String, first_green::FirstGreen> = BTreeMap::new();
    let mut since_lines = String::new();
    let rows: Vec<Value> = out
        .rows
        .iter()
        .map(|r| {
            let review = review_fields(&reg, &r.check);
            let blocking_since = if r.state == "gated" && matches!(r.check.kind, Kind::Conformance | Kind::DevCheck) {
                match &flips {
                    Ok(f) => f.get(&r.check.id).map(|flip| {
                        let got = derived.entry(flip.clone()).or_insert_with(|| resolve(flip)).clone();
                        since_lines.push_str(&format!(
                            "{} {FLIP_MARKER} {}: {}\n",
                            r.check.id,
                            first_green::short(flip),
                            got.line()
                        ));
                        json!({"flip": flip, "first_green": got.json()})
                    }),
                    Err(why) => Some(json!({"first_green": {"not_measured": why}})),
                }
            } else {
                None
            };
            json!({
                "blocking_since": blocking_since,
                "kind": r.check.kind.name(), "id": r.check.id, "file": r.check.file, "line": r.check.line, "state": r.state,
                "review_by": review["review_by"], "since": review["since"], "reason": review["reason"],
                "gated": r.gating.gated.iter().map(|l| l.name()).collect::<Vec<_>>(),
                "conditional": r.gating.conditional.iter().map(|l| l.name()).collect::<Vec<_>>(),
                "report_only": r.gating.report_only.iter().map(|l| l.name()).collect::<Vec<_>>(),
                "missing_apps": r.gating.missing_apps, "unresolved": r.gating.unresolved,
            })
        })
        .collect();
    let mut text = evaluate::summary(&out.rows);
    if let Err(why) = &flips {
        text.push_str(&format!("\nblocking since: not measured: {why}\n"));
    }
    if !since_lines.is_empty() {
        text.push_str(&format!("\n{since_lines}"));
    }
    Ok(Report::new(json!({"checks": rows}), text))
}

/// The `review_by`, `since` and `reason` of the register entry that covers `check` (`null` each when no entry does): a `not_gated`,
/// `conditional`, `report_only` or `level` entry by id, an `ignored` entry for a test by its file and name (ER-50: a review of the
/// register reads them here, not from a second parse of docs/gates.toml).
fn review_fields(reg: &Register, check: &Check) -> Value {
    let stamp = if matches!(check.kind, Kind::IgnoredTest | Kind::EnvGatedTest) {
        let (file, name) = check.id.split_once("::").unwrap_or((&check.id, ""));
        reg.ignored
            .iter()
            .find(|e| e.path == file && e.tests.iter().any(|t| t == name || t == "*"))
            .map(|e| &e.stamp)
    } else {
        [&reg.not_gated, &reg.conditional, &reg.report_only, &reg.level]
            .into_iter()
            .flat_map(|list| list.iter())
            .find(|e| e.id == check.id)
            .map(|e| &e.stamp)
    };
    json!({
        "review_by": stamp.map(|s| s.review_by.to_string()),
        "since": stamp.map(|s| s.since.to_string()),
        "reason": stamp.map(|s| s.reason.clone()),
    })
}

/// `dev gates inputs`: the globs whose files change C100's answer, for the planner (ADR 0060 §4).
pub fn inputs() -> Result<Report, CliError> {
    let globs = super::inputs::GLOBS;
    Ok(Report::new(json!({"globs": globs}), globs.join("\n")))
}

/// `dev gates ratchet --release-tag <tag>`: the lint-adoption ratchets of the tag's app and the report-only entries past their expiry
/// date that concern it (the sunset rule), nothing else of C100 (ER-31).
pub fn ratchet(root: Option<&Path>, base: &str, tag: &str) -> Result<Report, CliError> {
    let root = repo_root(root)?;
    let register = std::fs::read_to_string(root.join("docs/gates.toml")).ok();
    let base_text = edge::base_register(&root, base);
    let refusals = super::register::release_refusals(register.as_deref(), base_text.as_deref(), tag, Date::today());
    let mut text = String::new();
    for r in &refusals {
        text.push_str(&format!("::error file=docs/gates.toml::C100 ratchet {r}\n"));
    }
    let reports = super::register::release_reports(register.as_deref(), tag);
    for r in &reports {
        text.push_str(&format!("::warning file=docs/gates.toml::C100 ratchet {r}\n"));
    }
    if refusals.is_empty() {
        text.push_str(&format!("C100 ratchet: tag {tag} is not refused by any lint-adoption ratchet\n"));
    }
    let report = Report::new(json!({"tag": tag, "refusals": refusals, "reports": reports}), text);
    Ok(if refusals.is_empty() {
        report
    } else {
        report.with_exit(paddock_cli::Exit::Findings)
    })
}

/// `dev gates due [--days N]`: the register entries whose `review_by` is within `days` of `today` or has passed, one line each (user
/// decision 324). Exit 5 when some are listed. `today` is passed in; the register is read through its one parser and the history through
/// the one reader the date check uses ([`super::register::date_moves`], ER-22).
pub fn due(root: Option<&Path>, base: &str, days: i64, today: Date) -> Result<Report, CliError> {
    let root = repo_root(root)?;
    let text = std::fs::read_to_string(root.join("docs/gates.toml"))
        .map_err(|e| CliError::failure(format!("cannot read docs/gates.toml: {e}. Next: run it inside a full checkout.")))?;
    let history = edge::register_history(&root, base).map_err(|e| {
        CliError::failure(format!(
            "cannot read the register history against {base}: {e}. Next: run `git fetch origin` and retry."
        ))
    })?;
    due_report(&text, &history, days, today)
}

/// The pure half of [`due`].
pub fn due_report(register_text: &str, history: &[super::register::Version], days: i64, today: Date) -> Result<Report, CliError> {
    let (register, errors) = super::register::parse(register_text);
    if !errors.is_empty() {
        return Err(CliError::failure(format!(
            "docs/gates.toml does not parse ({}). Next: fix the register; `./dev gates check` names every problem.",
            errors.join("; ")
        )));
    }
    let due = super::register::due_dates(&register, history, today, days);
    let mut text = String::new();
    for d in &due {
        text.push_str(&format!(
            "{} owner={} review_by={} days_left={} next_move={}\n",
            d.key,
            d.owner,
            d.review_by,
            d.days_left,
            if d.needs_user {
                "approved: user"
            } else {
                "approved: coordinator or user"
            }
        ));
    }
    if due.is_empty() {
        text.push_str(&format!("gates due: no review_by within {days} days of {today}\n"));
    }
    let rows: Vec<Value> = due
        .iter()
        .map(|d| {
            json!({"id": d.key, "owner": d.owner, "review_by": d.review_by.to_string(), "days_left": d.days_left, "needs_user": d.needs_user})
        })
        .collect();
    let report = Report::new(json!({"days": days, "today": today.to_string(), "due": rows}), text);
    Ok(if due.is_empty() {
        report
    } else {
        report.with_exit(paddock_cli::Exit::Findings)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gates::checks::{Check, Kind, Needs, Scope};
    use crate::gates::register;

    const REG: &str = r#"
version = 1

[[not_gated]]
id = "C13"
reason = "missing lint tables"
owner = "ADR 0060 WP-4"
since = 2026-11-08
review_by = 2026-12-06
approved = "coordinator"

[[level]]
id = "tools/x.sh"
level = "nightly"
reason = "reads the nightly file"
owner = "ADR 0060 WP-7"
since = 2026-11-09
review_by = 2026-12-13
approved = "coordinator"

[[ignored]]
path = "crates/a/tests/it/b.rs"
tests = ["slow_one"]
gate = "not-gated"
reason = "needs a second account"
owner = "Dyno 1.1.1"
since = 2026-11-12
review_by = 2026-12-20
approved = "coordinator"
"#;

    fn check(kind: Kind, id: &str, file: Option<&str>) -> Check {
        Check {
            kind,
            id: id.into(),
            file: file.map(str::to_string),
            line: 1,
            scope: Scope::Both,
            report_only: false,
            needs: Needs::All,
            detail: None,
        }
    }

    /// `./dev gates list --json` names `review_by`, `since` and `reason` of the register entry that covers a check, so a review of the
    /// register needs no second read of docs/gates.toml (ER-50).
    #[test]
    fn a_listed_check_carries_the_review_fields_of_its_register_entry() {
        let (reg, errs) = register::parse(REG);
        assert!(errs.is_empty(), "{errs:?}");
        let got = review_fields(&reg, &check(Kind::Conformance, "C13", None));
        assert_eq!(
            got,
            json!({"review_by": "2026-12-06", "since": "2026-11-08", "reason": "missing lint tables"})
        );
        let got = review_fields(&reg, &check(Kind::Script, "tools/x.sh", Some("tools/x.sh")));
        assert_eq!(got["review_by"], "2026-12-13");
        // An ignored test is covered by the entry of its file that names it.
        let got = review_fields(
            &reg,
            &check(
                Kind::IgnoredTest,
                "crates/a/tests/it/b.rs::slow_one",
                Some("crates/a/tests/it/b.rs"),
            ),
        );
        assert_eq!(got["review_by"], "2026-12-20", "{got}");
    }

    /// A check with no entry says so with nulls, never with a missing key or an invented date (ER-33).
    #[test]
    fn a_check_with_no_register_entry_has_null_review_fields() {
        let (reg, _) = register::parse(REG);
        let got = review_fields(&reg, &check(Kind::Conformance, "C99", None));
        assert_eq!(got, json!({"review_by": null, "since": null, "reason": null}));
        let got = review_fields(
            &reg,
            &check(Kind::IgnoredTest, "crates/a/tests/it/b.rs::other", Some("crates/a/tests/it/b.rs")),
        );
        assert_eq!(got["review_by"], Value::Null, "an ignored test its entry does not name");
    }
}

#[cfg(test)]
mod due_tests {
    use super::*;
    use paddock_cli::Exit;

    const REG: &str = r#"
version = 1
[[not_gated]]
id = "C1"
scope = "apps"
reason = "inside the window"
owner = "own-a"
since = 2026-11-08
review_by = 2026-11-25
approved = "coordinator"

[[not_gated]]
id = "C2"
scope = "apps"
reason = "outside the window"
owner = "own-b"
since = 2026-11-08
review_by = 2027-02-01
approved = "coordinator"
"#;

    fn today() -> Date {
        Date::parse("2026-11-20").unwrap()
    }

    #[test]
    fn it_lists_the_entry_inside_the_window_not_the_one_outside_and_exits_5() {
        let r = due_report(REG, &[], 7, today()).unwrap();
        assert_eq!(r.exit, Exit::Findings);
        let rows = r.json()["due"].as_array().unwrap().clone();
        let ids: Vec<&str> = rows.iter().map(|v| v["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["C1"], "C2 is 73 days away and must not be listed");
        assert_eq!(
            (rows[0]["days_left"].as_i64(), rows[0]["needs_user"].as_bool()),
            (Some(5), Some(false))
        );
    }

    #[test]
    fn it_exits_0_when_nothing_is_within_the_window_and_a_passed_date_counts() {
        let r = due_report(REG, &[], 2, today()).unwrap();
        assert_eq!((r.exit, r.json()["due"].as_array().unwrap().len()), (Exit::Ok, 0));
        let late = Date::parse("2026-11-30").unwrap();
        let r = due_report(REG, &[], 2, late).unwrap();
        assert_eq!(r.json()["due"][0]["days_left"].as_i64(), Some(-5));
        assert_eq!(r.exit, Exit::Findings);
    }

    #[test]
    fn a_register_that_does_not_parse_is_an_error_not_an_empty_list() {
        assert!(due_report("not toml [", &[], 7, today()).is_err());
    }
}
