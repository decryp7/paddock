//! The `./dev gates` subcommands: argument handling and output only.

use super::{
    checks::{Check, Kind},
    ci, edge, evaluate,
    register::{self, Register},
};
use crate::git::Git;
use crate::repo_root::repo_root;
use paddock_cli::{CliError, Report};
use paddock_env::{There, there};
use serde_json::{Value, json};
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
    let register_text = register_text(&root)?;
    let base_register_text = edge::base_register(&root, &a.base);
    let new_entry_findings = edge::new_entry_findings(&root, register_text.as_deref(), base_register_text.as_deref().ok());
    // conformance: dropped-error — a clone that git can't answer for counts as cut: its ratchet history is then not measured
    let shallow = Git::new(&root).is_shallow().unwrap_or(true);
    let input = evaluate::Input {
        tree: &tree,
        sources: &sources,
        conformance_list: edge::conformance_json(&root, "list"),
        conformance_commands: edge::conformance_json(&root, "commands"),
        dev_commands,
        probes,
        register_text,
        base_register_text,
        // conformance: dropped-error — `history_error` in the next line holds why, and `evaluate` has a finding for it
        history: history.clone().unwrap_or_default(),
        history_error: history.as_ref().err().cloned(),
        release_tag: a.release_tag.clone(),
        planner: &planner,
        warn: a.warn,
        shallow,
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
/// `dev_commands` and `probes`: as for [`check`].
pub fn list(
    root: Option<&Path>,
    base: &str,
    dev_commands: std::collections::BTreeSet<String>,
    probes: Vec<evaluate::ProbeRow>,
) -> Result<Report, CliError> {
    let root = repo_root(root)?;
    let tree = edge::GitTree::open(&root).map_err(CliError::failure)?;
    let sources = edge::load_sources(&root).map_err(CliError::failure)?;
    let planner = edge::planner(&root);
    let input = evaluate::Input {
        tree: &tree,
        sources: &sources,
        conformance_list: edge::conformance_json(&root, "list"),
        conformance_commands: Err("the list of the gates doesn't ask for them".into()),
        dev_commands,
        probes,
        register_text: register_text(&root)?,
        base_register_text: edge::base_register(&root, base),
        history: Vec::new(),
        history_error: None,
        release_tag: None,
        planner: &planner,
        warn: true,
        shallow: false,
        stage: paddock_approvals::Stage::Landing,
        // `list` reports gating, not the landing rule: nothing is run here.
        new_entry_findings: Default::default(),
    };
    let out = evaluate::evaluate(&input);
    for (file, why) in &out.unread {
        crate::log_text::eline(&format!(
            "::warning file={file}::gates list: {file} cannot be read, and nothing of it is listed: {why}"
        ));
    }
    let (reg, errors) = register::parse(input.register_text.as_deref().unwrap_or("version = 1"));
    for why in errors {
        crate::log_text::eline(&format!(
            "::warning file=docs/gates.toml::gates list: {why}. What stands there is missing below; `./dev gates check` is red for it."
        ));
    }
    let rows: Vec<Value> = out
        .rows
        .iter()
        .map(|r| {
            let review = review_fields(&reg, &r.check);
            json!({
                "kind": r.check.kind.name(), "id": r.check.id, "file": r.check.file, "line": r.check.line, "state": r.state,
                "since": review["since"], "reason": review["reason"],
                "gated": r.gating.gated.iter().map(|l| l.name()).collect::<Vec<_>>(),
                "conditional": r.gating.conditional.iter().map(|l| l.name()).collect::<Vec<_>>(),
                "report_only": r.gating.report_only.iter().map(|l| l.name()).collect::<Vec<_>>(),
                "missing_apps": r.gating.missing_apps, "unresolved": r.gating.unresolved,
            })
        })
        .collect();
    let text = evaluate::summary(&out.rows);
    Ok(Report::new(json!({"checks": rows}), text))
}

/// The register of the checkout; `None` when there is none.
fn register_text(root: &Path) -> Result<Option<String>, CliError> {
    match there(std::fs::read_to_string(root.join("docs/gates.toml"))) {
        There::Yes(text) => Ok(Some(text)),
        There::No => Ok(None),
        There::NotKnown(why) => Err(CliError::failure(format!(
            "::error file=docs/gates.toml::the gate register cannot be read: {why}. Next step: make it readable, then run this again."
        ))),
    }
}

/// The `since` and `reason` of the register entry that covers `check` (`null` each when no entry does): a `not_gated`,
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
        "since": stamp.map(|s| s.since.to_string()),
        "reason": stamp.map(|s| s.reason.clone()),
    })
}

/// `dev gates inputs`: the globs whose files change C100's answer, for the planner (ADR 0060 §4).
pub fn inputs() -> Result<Report, CliError> {
    let globs = super::inputs::GLOBS;
    Ok(Report::new(json!({"globs": globs}), globs.join("\n")))
}

/// `dev gates ratchet --release-tag <tag>`: the lint-adoption ratchets of the tag's app, nothing else of C100 (ER-31).
pub fn ratchet(root: Option<&Path>, base: &str, tag: &str) -> Result<Report, CliError> {
    let root = repo_root(root)?;
    let register = register_text(&root)?;
    let base_text = edge::base_register(&root, base);
    let refusals = super::register::release_refusals(register.as_deref(), base_text.as_deref().map_err(String::as_str), tag);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gates::checks::{Check, Kind, Needs, Scope};
    use crate::gates::register;
    use crate::input_hash::{Exec, Real};

    /// A register that is there and cannot be read is no register that is missing, which has no ratchet to hold.
    #[test]
    fn a_register_that_cannot_be_read_stops_the_command() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(register_text(d.path()).ok(), Some(None), "control: none is there");
        std::fs::create_dir_all(d.path().join("docs/gates.toml")).unwrap();
        assert!(Git::new(d.path()).text(&["init", "-q"]).is_ok());
        for run in [
            &(|root: &Path| ratchet(Some(root), "HEAD", "dyno-v1.0.0")) as &dyn Fn(&Path) -> Result<Report, CliError>,
            &|root| {
                let a = CheckArgs {
                    base: "HEAD".into(),
                    release_tag: None,
                    warn: false,
                    stage: paddock_approvals::Stage::Landing,
                    root: Some(root.to_path_buf()),
                };
                super::check(&a, Default::default(), Vec::new())
            },
            &|root| list(Some(root), "HEAD", Default::default(), Vec::new()),
        ] {
            let e = run(d.path()).err().unwrap();
            assert!(e.text().contains("the gate register cannot be read"), "{}", e.text());
        }
    }

    /// Main's register has no version that can be read: both commands that compare with it say so.
    #[test]
    fn a_base_that_cannot_be_read_is_said_by_every_command_that_compares() {
        let d = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let who = [
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ];
            Real.run("git", &[&who[..], args].concat(), d.path(), None).unwrap();
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(d.path().join("docs")).unwrap();
        let own = "version = 1\n[[ratchet]]\nid = \"C13\"\napp = \"dyno\"\nnot_yet = [\"a\"]\nowner = \"o\"\ntarget = \"dyno-v9.0.0\"\napproved = \"user\"\n";
        for text in ["[[", own] {
            std::fs::write(d.path().join("docs/gates.toml"), text).unwrap();
            git(&["add", "-A"]);
            git(&["commit", "-qm", "register"]);
        }
        let refused = ratchet(Some(d.path()), "HEAD^", "dyno-v1.0.0").unwrap();
        let checked = CheckArgs {
            base: "HEAD^".into(),
            release_tag: None,
            warn: false,
            stage: paddock_approvals::Stage::Landing,
            root: Some(d.path().to_path_buf()),
        };
        let checked = super::check(&checked, Default::default(), Vec::new()).unwrap();
        for said in [refused, checked] {
            let text = said.text;
            assert!(text.contains("not measured") && text.contains("every version before it"), "{text}");
        }
    }

    #[test]
    fn a_list_says_which_entries_of_the_register_it_could_not_read() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("docs")).unwrap();
        assert!(Git::new(d.path()).text(&["init", "-q"]).is_ok());
        let said = |register: &str| {
            std::fs::write(d.path().join("docs/gates.toml"), register).unwrap();
            let (listed, said) = crate::log_text::heard(|| list(Some(d.path()), "HEAD", Default::default(), Vec::new()));
            assert!(listed.is_ok(), "{}", listed.err().unwrap().text());
            said
        };
        assert!(!said("version = 1\n").contains("docs/gates.toml"));
        assert!(said("version = 1\n[not_gated]\n").contains("gates list: [[not_gated]] is no list of tables"));
    }

    const REG: &str = r#"
version = 1

[[not_gated]]
id = "C13"
reason = "missing lint tables"
owner = "ADR 0060 WP-4"
since = 2026-11-08
approved = "coordinator"

[[level]]
id = "tools/x.sh"
level = "nightly"
reason = "reads the nightly file"
owner = "ADR 0060 WP-7"
since = 2026-11-09
approved = "coordinator"

[[ignored]]
path = "crates/a/tests/it/b.rs"
tests = ["slow_one"]
gate = "not-gated"
reason = "needs a second account"
owner = "Dyno 1.1.1"
since = 2026-11-12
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

    /// `./dev gates list --json` names `since` and `reason` of the register entry that covers a check, so a review of the
    /// register needs no second read of docs/gates.toml (ER-50).
    #[test]
    fn a_listed_check_carries_the_review_fields_of_its_register_entry() {
        let (reg, errs) = register::parse(REG);
        assert!(errs.is_empty(), "{errs:?}");
        let got = review_fields(&reg, &check(Kind::Conformance, "C13", None));
        assert_eq!(got, json!({"since": "2026-11-08", "reason": "missing lint tables"}));
        let got = review_fields(&reg, &check(Kind::Script, "tools/x.sh", Some("tools/x.sh")));
        assert_eq!(got["since"], "2026-11-09");
        // An ignored test is covered by the entry of its file that names it.
        let got = review_fields(
            &reg,
            &check(
                Kind::IgnoredTest,
                "crates/a/tests/it/b.rs::slow_one",
                Some("crates/a/tests/it/b.rs"),
            ),
        );
        assert_eq!(got["since"], "2026-11-12", "{got}");
    }

    /// A check with no entry says so with nulls, never with a missing key or an invented date (ER-33).
    #[test]
    fn a_check_with_no_register_entry_has_null_review_fields() {
        let (reg, _) = register::parse(REG);
        let got = review_fields(&reg, &check(Kind::Conformance, "C99", None));
        assert_eq!(got, json!({"since": null, "reason": null}));
        let got = review_fields(
            &reg,
            &check(Kind::IgnoredTest, "crates/a/tests/it/b.rs::other", Some("crates/a/tests/it/b.rs")),
        );
        assert_eq!(got["since"], Value::Null, "an ignored test its entry does not name");
    }
}
