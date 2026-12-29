//! C100 itself (ADR 0060 §4): every check against the CI model and the register, as a pure function of its inputs. Findings
//! name the file and line, the cause and the next step (ER-27); what the model cannot tell is "check broken" (ER-33).

use super::checks::{self, Check, Kind};
use super::ci::{self, Level, Sources};
use super::docs::{self, Known};
use super::gating::{self, AppFacts, Env, Gating};
use super::register::{self, Entry, Gate, Register, Version};
use super::tree::{Tree, any_glob, glob_regex};
use paddock_approvals::GatesApprovals;
use std::collections::{BTreeMap, BTreeSet};

/// The findings and warnings of the register's approvals at `stage` (`base` is the register at the merge base, if it could be read).
fn approvals(register: &str, base: Option<&GatesApprovals>, stage: paddock_approvals::Stage, out: &mut Outcome) {
    use paddock_approvals::{Severity, Verdict};
    let now = match paddock_approvals::parse_gates(register) {
        Ok(now) => now,
        // conformance: dropped-error — `register::parse` refuses every form that this reader refuses, and its errors are findings already. Should it miss one, this is it.
        Err(_) if out.register_errors > 0 => return,
        Err(why) => {
            out.findings.push(Finding {
                file: Some(REGISTER.to_string()),
                line: None,
                id: "register".to_string(),
                message: format!("not measured: the approvals of the register can't be read: {why}"),
                fix: "Fix the register; it is documented in ADR 0060 section 3.".to_string(),
            });
            return;
        }
    };
    // Without a base each entry counts as main's own, whose missing approval is an error at every stage.
    for j in paddock_approvals::judge_entries(&now, base, stage) {
        let (message, fix) = match &j.verdict {
            Verdict::Missing { line_to_add } => (
                format!("{} lacks approved", j.subject),
                format!("The coordinator or the user records it (never an agent for the user, ER-39): {line_to_add}."),
            ),
            Verdict::Mismatch { why } => (
                format!("{}: {why}", j.subject),
                "Fix the approval; the user alone adopts a ratchet.".to_string(),
            ),
            Verdict::Stale { why } => (
                format!("{} has a stale approval: {why}", j.subject),
                "Remove the approval.".to_string(),
            ),
            Verdict::Approved => continue,
        };
        let f = Finding {
            file: Some(REGISTER.to_string()),
            line: None,
            id: "register".to_string(),
            message,
            fix,
        };
        match j.severity {
            Severity::Error => out.findings.push(f),
            Severity::Warning => out.warnings.push(f),
        }
    }
}

/// The user's approvals of growth in the register's text.
fn growth_records(register: Option<&str>) -> Vec<paddock_approvals::GrowthRecord> {
    // conformance: dropped-error — such a register is a finding of `approvals`, and it approves nothing here
    let gates = register.and_then(|text| paddock_approvals::parse_gates(text).ok());
    gates.map(|g| g.growth).unwrap_or_default()
}

/// The register that the branch is compared with, as its two readers have it.
struct Base {
    register: Register,
    approvals: GatesApprovals,
}

impl Base {
    /// Both or neither: what one of them can't read is not known, and never "it has none".
    fn read(text: &str) -> Result<Base, String> {
        Ok(Base {
            register: register::parse_base(text)?,
            approvals: paddock_approvals::parse_gates(text).map_err(|e| e.to_string())?,
        })
    }
}

/// One row of the probe table (`probe::PROBES`, user decision 476), as C100 reads it: a probe runs one test of the tree by hand, so that test
/// needs no `[[ignored]]` entry. Handed in by the command, because this module never imports `probe` (which imports the scanners here).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeRow {
    /// The probe's name (`./dev probe run <name>`).
    pub name: String,
    /// The file of the test.
    pub file: String,
    /// The test function.
    pub test: String,
    /// The caller-environment variables the test may be gated on (for a test that returns without one instead of being `#[ignore]`d).
    pub vars: Vec<String>,
}

/// The probe that runs `check`, if one does: its file and test, and (for an env-gated test) a variable it names.
fn probe_of<'p>(probes: &'p [ProbeRow], check: &Check) -> Option<&'p ProbeRow> {
    let (file, name) = check.id.split_once("::")?;
    probes.iter().find(|p| {
        p.file == file
            && p.test == name
            && match check.kind {
                Kind::IgnoredTest => true,
                Kind::EnvGatedTest => check.detail.as_ref().is_some_and(|d| p.vars.contains(d)),
                _ => false,
            }
    })
}

/// Everything C100 reads.
pub struct Input<'a> {
    /// The tracked files.
    pub tree: &'a dyn Tree,
    /// The CI files and contracts.
    pub sources: &'a Sources,
    /// `paddock-conformance list --json`, or why it could not be read.
    pub conformance_list: Result<String, String>,
    /// `paddock-conformance commands --json` (a JSON array of subcommand names), if readable.
    pub conformance_commands: Result<String, String>,
    /// The `./dev` command paths.
    pub dev_commands: BTreeSet<String>,
    /// `docs/gates.toml`, if it exists.
    pub register_text: Option<String>,
    /// The probe table: every row covers its test with no register entry, and a row that names no such test is a finding.
    pub probes: Vec<ProbeRow>,
    /// The register at the base (`origin/main`), or why it is not known.
    pub base_register_text: Result<String, String>,
    /// The register's history, oldest first.
    pub history: Vec<Version>,
    /// A release tag about to be made (`debrief-v1.3.0`).
    pub release_tag: Option<String>,
    /// The planner, for the "runs when planned" obligation (ADR 0060 section 2.4).
    pub planner: &'a dyn gating::Planner,
    /// `--warn`: every finding stays, the exit is clean.
    pub warn: bool,
    /// Why the register's history could not be read (`git log` failed), if it could not.
    pub history_error: Option<String>,
    /// The checkout is shallow: the register's history and the base are not all there (ER-33: not measured).
    pub shallow: bool,
    /// Where the check runs: what a missing approval counts as ([`paddock_approvals::severity`]).
    pub stage: paddock_approvals::Stage,
    /// What the checks of the register's NEW `[[report_only]]` entries find on the real tree ([`register::new_report_only_ids`], counted by
    /// [`edge::new_entry_findings`]): the input of rule 118.
    pub new_entry_findings: BTreeMap<String, register::Count>,
}

/// One finding.
#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    /// The file.
    pub file: Option<String>,
    /// The line.
    pub line: Option<usize>,
    /// The check or entry it is about.
    pub id: String,
    /// What is wrong.
    pub message: String,
    /// The next step.
    pub fix: String,
}

impl Finding {
    /// The annotation line (ER-27).
    pub fn annotation(&self) -> String {
        let loc = match (&self.file, self.line) {
            (Some(f), Some(l)) => format!(" file={f},line={l}"),
            (Some(f), None) => format!(" file={f}"),
            _ => String::new(),
        };
        format!("::error{loc}::C100 {} {} Fix: {}", self.id, self.message, self.fix)
    }

    /// The annotation line of a warning: printed, never failing the run (ER-41's time rule: a date never blocks an unrelated push).
    pub fn warning(&self) -> String {
        self.annotation().replacen("::error", "::warning", 1)
    }
}

/// How one check came out.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// The check.
    pub check: Check,
    /// Its gating.
    pub gating: Gating,
    /// `gated`, `conditional`, `report-only`, `registered`, `measurement`, `harness`, `broken` or `not gated`.
    pub state: &'static str,
}

/// The result.
#[derive(Debug, Default)]
pub struct Outcome {
    /// Findings.
    pub findings: Vec<Finding>,
    /// Warnings (they never fail the run).
    pub warnings: Vec<Finding>,
    /// One row per check.
    pub rows: Vec<Row>,
    /// Register problems, kept apart for the summary.
    pub register_errors: usize,
    /// The files of the tree that could not be read, each with why (each is a finding too).
    pub unread: Vec<(String, String)>,
}

fn required(check: &Check, reg: &Register) -> Option<Level> {
    if let Some(e) = reg.level.iter().find(|e| e.id == check.id) {
        return match e.level.as_deref() {
            Some("branch") => Some(Level::Branch),
            Some("main") => Some(Level::Main),
            Some("nightly") => Some(Level::Nightly),
            Some("release") => Some(Level::Release),
            _ => None,
        };
    }
    match check.kind {
        Kind::Conformance | Kind::DevCheck | Kind::Script | Kind::NpmCheck => Some(Level::Branch),
        _ => None,
    }
}

fn levels(set: &BTreeSet<Level>) -> String {
    if set.is_empty() {
        "no level".into()
    } else {
        set.iter().map(|l| l.name()).collect::<Vec<_>>().join(", ")
    }
}

fn entry<'a>(list: &'a [Entry], check: &Check) -> Option<&'a Entry> {
    list.iter().find(|e| e.id == check.id)
}

const REGISTER: &str = "docs/gates.toml";

/// A `[[report_only]]` id that names a CI test step rather than a check: `step:<project>/<phase>`, the phase of a project's
/// `paddock.ci.json` that a workflow runs as `./dev ci run <project> <phase>` with `continue-on-error`. It has no deadline
/// (user decision 526).
const STEP_PREFIX: &str = "step:";

/// What is wrong with a `step:<project>/<phase>` entry, with the next step: the step is gone, or it already blocks.
fn step_entry_problem(id: &str, src: &Sources, model: &ci::CiModel) -> Option<(String, &'static str)> {
    let Some((project, phase)) = id.strip_prefix(STEP_PREFIX).and_then(|r| r.split_once('/')) else {
        return Some((
            format!("[[report_only]] {id} is not `step:<project>/<phase>`"),
            "Write the id as step:<project>/<phase>, for example step:tools/hooks.",
        ));
    };
    let commands: Result<Vec<String>, String> = src
        .root_contracts
        .get(project)
        .or_else(|| src.contracts.get(project))
        .ok_or_else(|| format!("no contract for `{project}`"))
        .and_then(|t| crate::ci_run::contract::parse_text(t))
        .and_then(|c| crate::ci_run::contract::phase_lines(&c, project, phase))
        .map(|l| {
            super::shell::commands(&l.join("\n"), Some(String::new()))
                .into_iter()
                .map(|c| c.text)
                .collect()
        });
    let commands = match commands {
        Ok(commands) => commands,
        Err(why) => {
            return Some((
                format!("[[report_only]] {id} names a step that is not found: {why}"),
                "Remove the entry if the project or its phase is gone from its paddock.ci.json; else correct that file.",
            ));
        }
    };
    let origin = crate::ci_run::contract::repo_path_of(project);
    let statuses: Vec<ci::Status> = model
        .lines
        .iter()
        .filter(|l| l.origin.as_deref() == Some(origin.as_str()) && commands.contains(&l.text))
        .flat_map(|l| l.levels.values().copied())
        .collect();
    if statuses.is_empty() {
        return Some((
            format!("[[report_only]] {id} names a step that no workflow runs"),
            "Remove the entry, or add the workflow step `./dev ci run <project> <phase>`.",
        ));
    }
    if statuses.iter().all(|s| *s == ci::Status::Gated) {
        return Some((
            format!("[[report_only]] {id} is stale: the step blocks now"),
            "Remove the entry (the step's continue-on-error is gone).",
        ));
    }
    None
}

/// Runs C100.
pub fn evaluate(input: &Input) -> Outcome {
    let mut out = Outcome::default();
    let finding = |out: &mut Outcome, file: Option<&str>, line: Option<usize>, id: &str, message: String, fix: &str| {
        out.findings.push(Finding {
            file: file.map(str::to_string),
            line,
            id: id.to_string(),
            message,
            fix: fix.to_string(),
        });
    };

    // The register.
    let (reg, reg_errors) = match &input.register_text {
        Some(t) => register::parse(t),
        None => (Register::default(), vec![format!("{REGISTER} does not exist")]),
    };
    for e in &reg_errors {
        finding(
            &mut out,
            Some(REGISTER),
            None,
            "register",
            e.clone(),
            "Fix the register; it is documented in ADR 0060 section 3.",
        );
    }
    out.register_errors = reg_errors.len();
    // A ratchet of an app that doesn't exist holds no tag: a typing mistake lets a tag through that the list should refuse.
    let apps = &input.sources.contracts;
    for (i, rt) in reg.ratchet.iter().enumerate().filter(|(_, rt)| !apps.contains_key(&rt.app)) {
        let known: Vec<&str> = apps.keys().map(String::as_str).collect();
        finding(
            &mut out,
            Some(REGISTER),
            None,
            "register",
            format!(
                "[[ratchet]] #{} ({} {}): there is no apps/{}/paddock.ci.json, so it holds no tag. The apps are {}",
                i + 1,
                rt.id,
                rt.app,
                rt.app,
                known.join(", ")
            ),
            "Write the name of the app's folder under apps/. If the app is gone, its ratchet goes with it.",
        );
    }
    // The approvals (`approved` of every entry) have one reader and one policy: `paddock_approvals`. An entry the branch adds (the
    // base register lacks it) without approval is a warning at a push and an error at a landing.
    let mut problems = register::ratchet_history(&input.history);
    // Nothing in the register expires (user decision 526): no date is judged here. An old entry that still has one is refused by
    // `register::parse`; the lists only shrink (ER-46, `check_ratchets` below and the approvals above).
    let all_records = growth_records(input.register_text.as_deref());
    let base = match input.base_register_text.as_deref().map(Base::read) {
        Ok(Ok(base)) => Some(base),
        Ok(Err(why)) => {
            finding(
                &mut out,
                Some(REGISTER),
                None,
                "register",
                format!("not measured: the register at the base revision can't be read, so nothing can be compared with it: {why}"),
                register::BASE_FIX,
            );
            None
        }
        Err(why) => {
            // A shallow checkout has a finding of its own, below.
            if !input.shallow {
                finding(
                    &mut out,
                    Some(REGISTER),
                    None,
                    "register",
                    format!("not measured: the register at the base revision could not be read, so nothing can be compared with it: {why}"),
                    &format!(
                        "{} Or compare with a commit that this clone has: --base <commit>.",
                        crate::base_ref::NOT_READ
                    ),
                );
            }
            None
        }
    };
    if let Some(t) = &input.register_text {
        approvals(t, base.as_ref().map(|b| &b.approvals), input.stage, &mut out);
    }
    // One that the base has is used up; without a base nobody knows which are, so none counts.
    let own = base
        .as_ref()
        .map(|b| paddock_approvals::not_used_up(&b.approvals.growth, &all_records))
        .unwrap_or_default();
    problems.extend(register::growth(
        &reg,
        base.as_ref().map(|b| &b.register),
        &input.new_entry_findings,
        &own,
    ));
    if let Some(why) = &input.history_error {
        finding(
            &mut out,
            Some(REGISTER),
            None,
            "register",
            format!("not measured: the register's history could not be read ({why}), so moved ratchets are unchecked"),
            crate::base_ref::NOT_READ,
        );
    }
    if input.shallow {
        finding(
            &mut out,
            Some(REGISTER),
            None,
            "register",
            "not measured: the checkout is shallow, so the ratchet history of the register and the ratchet base cannot be read".into(),
            "Check out with fetch-depth: 0 (git fetch --unshallow).",
        );
    }
    problems.extend(register::check_ratchets(&reg, None, input.release_tag.as_deref()));
    for p in problems {
        finding(&mut out, Some(REGISTER), None, "register", p.message, &p.fix);
    }

    // The CI model.
    let mut src = input.sources.clone();
    src.vars = reg.vars.clone();
    let model = ci::build(&src);
    for (file, why) in &model.problems {
        finding(
            &mut out,
            Some(file),
            None,
            "ci-model",
            format!("check broken: the CI model cannot read {file}: {why}"),
            "Fix the file, or the reference to it; a CI file the model cannot read gates nothing.",
        );
    }
    let index = gating::index(&model, input.tree);
    let apps = AppFacts::from_contracts(&src.contracts);

    // The checks.
    let mut all: Vec<Check> = Vec::new();
    match &input.conformance_list {
        Ok(j) => match checks::conformance_checks(j) {
            Ok(c) => all.extend(c),
            Err(e) => finding(
                &mut out,
                Some("conformance/src/checks/index.mjs"),
                None,
                "conformance",
                format!("check broken: {e}"),
                "Declare scope and mode in the check module.",
            ),
        },
        Err(e) => finding(
            &mut out,
            None,
            None,
            "conformance",
            format!("check broken: the conformance checks could not be listed: {e}"),
            "Run `node conformance/bin/paddock-conformance.mjs list --json` and fix what it reports.",
        ),
    }
    all.extend(checks::dev_checks());
    all.extend(checks::script_checks(input.tree));
    all.extend(checks::npm_checks(input.tree));
    // An action or a workflow that only a job uses which reports on the run is no check: nothing of a change can fail there.
    let reports = |p: &String| model.reporting.contains(p) && !model.actions.contains_key(p) && !model.called.contains_key(p);
    all.extend(checks::action_checks(
        &src.actions.keys().filter(|d| !reports(d)).cloned().collect(),
    ));
    let callable: BTreeSet<String> = src
        .workflows
        .iter()
        .filter(|(p, t)| t.contains("workflow_call") && !reports(p))
        .map(|(p, _)| p.clone())
        .collect();
    all.extend(checks::workflow_checks(&callable));
    all.extend(checks::test_checks(input.tree));

    // Harness files.
    let mut harness_files: Vec<(String, String, String)> = Vec::new();
    for h in &reg.harness {
        let globs: Vec<_> = h.paths.iter().map(|g| glob_regex(g)).collect();
        for p in input.tree.files().iter().filter(|p| any_glob(&globs, p)) {
            if let Some(t) = input.tree.read(p) {
                harness_files.push((h.name.clone(), p.clone(), t));
            }
        }
    }
    let env = Env {
        model: &model,
        index: &index,
        tree: input.tree,
        apps: &apps,
        harness_files: &harness_files,
        planner: input.planner,
    };

    let inputs: Vec<String> = all
        .iter()
        .flat_map(gating::check_inputs)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    input.planner.prefetch(&inputs);
    if inputs.iter().any(|f| input.planner.marks(f).is_none()) {
        finding(
            &mut out,
            Some("tools/paddock-dev/src/plan.rs"),
            None,
            "planner",
            format!(
                "not measured: the planner could not say which plan outputs a check's files turn on, so 'runs when planned' is unchecked{}",
                input.planner.failure().map(|why| format!(" (cause: {why})")).unwrap_or_default()
            ),
            "Run `./dev plan --files <the check's file> --explain` and fix what it reports.",
        );
    }
    let ids: BTreeSet<String> = all.iter().map(|c| c.id.clone()).collect();
    let measurement_globs: Vec<_> = reg.measurements.iter().map(|g| glob_regex(g)).collect();
    let bench = input
        .tree
        .files()
        .iter()
        .filter(|f| any_glob(&measurement_globs, f))
        .filter_map(|p| input.tree.read(p))
        .collect::<Vec<_>>()
        .join("\n");
    // The tests a probe row may name, kept for the fail-closed check of the table after `all` is consumed.
    let probe_tests: Vec<Check> = all
        .iter()
        .filter(|c| matches!(c.kind, Kind::IgnoredTest | Kind::EnvGatedTest))
        .cloned()
        .collect();
    for check in all {
        let g = gating::gating(&check, &env);
        let want = required(&check, &reg);
        let ok = g.not_applicable
            || match want {
                Some(l) => g.gated.contains(&l),
                // a manual run is not a gate: a check only a dispatch reaches runs when somebody remembers it
                None => g.gated.iter().any(|l| *l != Level::Manual),
            };
        let loc = check.file.clone();
        let line = Some(check.line);
        let label = format!("{} {}", check.kind.name(), check.id);
        let ng = entry(&reg.not_gated, &check);
        if ok && g.missing_apps.is_empty() {
            if let Some(e) = ng.filter(|_| {
                matches!(
                    check.kind,
                    Kind::Conformance | Kind::DevCheck | Kind::Script | Kind::NpmCheck | Kind::Action | Kind::Workflow
                )
            }) {
                finding(
                    &mut out,
                    Some(REGISTER),
                    None,
                    &check.id,
                    format!("[[not_gated]] {} is stale: the check is gated at {}", e.id, levels(&g.gated)),
                    "Remove the entry.",
                );
            }
            for e in reg.conditional.iter().chain(&reg.report_only).filter(|e| e.id == check.id) {
                finding(
                    &mut out,
                    Some(REGISTER),
                    None,
                    &check.id,
                    format!(
                        "the register entry for {} is stale: the check is gated at {}",
                        e.id,
                        levels(&g.gated)
                    ),
                    "Remove the entry.",
                );
            }
            let state = if g.not_applicable { "n/a" } else { "gated" };
            out.rows.push(Row {
                check: check.clone(),
                gating: g,
                state,
            });
            // fall through for tests: a registered gate that is no longer needed is checked below
            if !matches!(check.kind, Kind::IgnoredTest | Kind::EnvGatedTest) {
                continue;
            }
            let (file, name) = check.id.split_once("::").unwrap_or((&check.id, ""));
            if let Some(e) = reg
                .ignored
                .iter()
                .find(|e| e.path == file && (e.tests.iter().any(|t| t == name || t == "*")))
                && e.gate == Gate::NotGated
            {
                finding(
                    &mut out,
                    Some(REGISTER),
                    None,
                    &check.id,
                    format!("[[ignored]] {file} lists {name} as not gated, but CI runs it"),
                    "Remove the test from the entry.",
                );
            }
            continue;
        }

        // Not gated at the required level.
        let mut covered = false;
        let mut state = "not gated";
        if let Some(e) = ng
            && (g.missing_apps.is_empty() || (!e.apps.is_empty() && g.missing_apps.iter().all(|a| e.apps.contains(a))))
        {
            {
                let extra: Vec<&String> = e.apps.iter().filter(|a| !g.missing_apps.contains(a)).collect();
                if !extra.is_empty() {
                    finding(
                        &mut out,
                        Some(REGISTER),
                        None,
                        &check.id,
                        format!(
                            "[[not_gated]] {} lists {} which {} now gated",
                            e.id,
                            extra.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "),
                            if extra.len() == 1 { "is" } else { "are" }
                        ),
                        "Remove those apps from the entry's apps list.",
                    );
                }
                covered = true;
                state = "registered";
            }
        }
        if !covered && !g.conditional.is_empty() && g.gated.is_empty() && entry(&reg.conditional, &check).is_some() {
            covered = true;
            state = "conditional";
        }
        if !covered && !g.report_only.is_empty() && g.gated.is_empty() && entry(&reg.report_only, &check).is_some() {
            covered = true;
            state = "report-only";
        }
        if matches!(check.kind, Kind::IgnoredTest | Kind::EnvGatedTest) {
            let (file, name) = check.id.split_once("::").unwrap_or((&check.id, ""));
            if let Some(row) = probe_of(&input.probes, &check) {
                // User decision 476: a probe proves itself (`./dev probe run`), so its test needs no entry; an entry that still names it
                // is stale (the register only shrinks, ER-46).
                covered = true;
                state = "probe";
                if reg.ignored.iter().any(|e| e.path == file && e.tests.iter().any(|t| t == name)) {
                    finding(
                        &mut out,
                        Some(REGISTER),
                        None,
                        &check.id,
                        format!(
                            "[[ignored]] {file} lists {name}, which the probe `{}` covers (tools/paddock-dev/src/probe.rs PROBES)",
                            row.name
                        ),
                        "Remove the test from the entry.",
                    );
                }
            } else if let Some(e) = reg
                .ignored
                .iter()
                .find(|e| e.path == file && (e.tests.iter().any(|t| t == name) || e.tests.iter().any(|t| t == "*")))
            {
                match &e.gate {
                    Gate::NotGated => {
                        covered = true;
                        state = "registered";
                    }
                    Gate::Measurement => {
                        if bench.contains(file) || (!name.is_empty() && bench.contains(name)) {
                            covered = true;
                            state = "measurement";
                        } else {
                            finding(
                                &mut out,
                                Some(REGISTER),
                                None,
                                &check.id,
                                format!(
                                    "[[ignored]] {file}: {name} is registered as a measurement, but no results block in the register's [measurements] files names it"
                                ),
                                "Record the measurement (rule 48), or register the test as not-gated with an owner.",
                            );
                            covered = true;
                            state = "broken";
                        }
                    }
                    Gate::Job(j) => {
                        finding(
                            &mut out,
                            Some(REGISTER),
                            None,
                            &check.id,
                            format!(
                                "[[ignored]] {file}: {name} claims job:{j}, but no resolved CI line runs it (gated: {})",
                                levels(&g.gated)
                            ),
                            "Fix the entry or add the CI line that runs the test.",
                        );
                        covered = true;
                        state = "broken";
                    }
                    Gate::Harness(h) => {
                        if g.harness.contains(h) {
                            covered = true;
                            state = "harness";
                        } else {
                            finding(
                                &mut out,
                                Some(REGISTER),
                                None,
                                &check.id,
                                format!(
                                    "[[ignored]] {file}: {name} claims harness:{h}, but no file of that harness runs it with a cargo or nextest line that selects it"
                                ),
                                "Register the test as not-gated with an owner, or fix the harness.",
                            );
                            covered = true;
                            state = "broken";
                        }
                    }
                    Gate::Tool(t) => {
                        if input
                            .tree
                            .read(t)
                            .is_some_and(|x| gating::tool_runs(&x, file, name, check.kind == Kind::IgnoredTest))
                        {
                            covered = true;
                            state = "harness";
                        } else {
                            finding(
                                &mut out,
                                Some(REGISTER),
                                None,
                                &check.id,
                                format!("[[ignored]] {file}: {name} claims tool:{t}, but that file does not run it"),
                                "Fix the entry.",
                            );
                            covered = true;
                            state = "broken";
                        }
                    }
                }
            }
        }
        if !covered {
            let broken = !g.unresolved.is_empty();
            if broken {
                state = "broken";
                finding(
                    &mut out,
                    loc.as_deref(),
                    line,
                    &label,
                    format!(
                        "check broken: the CI model cannot resolve {} (a line that would run it), so it cannot say the check is gated",
                        g.unresolved.join(", ")
                    ),
                    "Make the line resolvable (a literal command, a declared input), or register the check under [[not_gated]] in docs/gates.toml with a reason and an owner.",
                );
            } else {
                let how = if !g.missing_apps.is_empty() {
                    format!(
                        "is not gated for {} (no reachable conformance line names it)",
                        g.missing_apps.join(", ")
                    )
                } else if !g.gated.is_empty() {
                    format!(
                        "is gated only at {} but needs {}",
                        levels(&g.gated),
                        want.map_or("any level", |l| l.name())
                    )
                } else if !g.conditional.is_empty() {
                    format!(
                        "runs only under a condition the model cannot decide ({}), so it is not a gate on branches",
                        levels(&g.conditional)
                    )
                } else if !g.report_only.is_empty() {
                    format!("runs only as report-only at {} (it cannot fail the job)", levels(&g.report_only))
                } else {
                    "is run by no reachable, resolved CI line".to_string()
                };
                finding(
                    &mut out,
                    loc.as_deref(),
                    line,
                    &label,
                    how,
                    "Add the CI line that runs it, or register it under the right [[...]] table of docs/gates.toml with a reason and an owner.",
                );
                state = if !g.conditional.is_empty() {
                    "conditional"
                } else if !g.report_only.is_empty() {
                    "report-only"
                } else {
                    "not gated"
                };
            }
        }
        out.rows.push(Row { check, gating: g, state });
    }

    // A probe row that names no such test covers nothing: it fails closed (user decision 476, ER-33).
    for row in &input.probes {
        let seen = probe_tests.iter().any(|c| probe_of(std::slice::from_ref(row), c).is_some());
        if !seen {
            finding(
                &mut out,
                Some("tools/paddock-dev/src/probe.rs"),
                None,
                &format!("{}::{}", row.file, row.test),
                format!(
                    "the probe `{}` names {}::{}, which is no `#[ignore]`d test (nor a test that returns without {}) of the tree",
                    row.name,
                    row.file,
                    row.test,
                    if row.vars.is_empty() {
                        "a variable it names".to_string()
                    } else {
                        row.vars.join(" or ")
                    }
                ),
                "Fix the PROBES row, or restore the test.",
            );
        }
    }
    // Stale entries.
    for e in &reg.not_gated {
        if !ids.contains(&e.id) {
            finding(
                &mut out,
                Some(REGISTER),
                None,
                &e.id,
                "[[not_gated]] names a check that no longer exists".into(),
                "Remove the entry.",
            );
        }
    }
    for (kind, list) in [
        ("conditional", &reg.conditional),
        ("report_only", &reg.report_only),
        ("level", &reg.level),
    ] {
        for e in list
            .iter()
            .filter(|e| !ids.contains(&e.id) && !(kind == "report_only" && e.id.starts_with(STEP_PREFIX)))
        {
            finding(
                &mut out,
                Some(REGISTER),
                None,
                &e.id,
                format!("[[{kind}]] names a check that no longer exists"),
                "Remove the entry.",
            );
        }
    }
    for p in &reg.planned {
        if ids.contains(&p.id) {
            finding(
                &mut out,
                Some(REGISTER),
                None,
                &p.id,
                format!("[[planned]] {} is stale: the check exists now", p.id),
                "Remove the entry.",
            );
        }
    }
    for e in reg.report_only.iter().filter(|e| e.id.starts_with(STEP_PREFIX)) {
        if let Some((message, fix)) = step_entry_problem(&e.id, input.sources, &model) {
            finding(&mut out, Some(REGISTER), None, &e.id, message, fix);
        }
    }
    let present: BTreeSet<(String, String)> = out
        .rows
        .iter()
        .filter_map(|r| r.check.id.split_once("::").map(|(a, b)| (a.to_string(), b.to_string())))
        .collect();
    for e in &reg.ignored {
        for t in &e.tests {
            let found = if t == "*" {
                present.iter().any(|(f, _)| *f == e.path)
            } else {
                present.contains(&(e.path.clone(), t.clone()))
            };
            if !found {
                finding(
                    &mut out,
                    Some(REGISTER),
                    None,
                    &e.path,
                    format!("[[ignored]] lists {t}, which is no longer an ignored or env-gated test in this file"),
                    "Remove it from the entry.",
                );
            }
        }
    }

    // Known defects behind a lint allowance: each source file that says KNOWN DEFECT has a dated entry, and each entry still has its file.
    let marked: BTreeSet<String> = input
        .tree
        .files()
        .iter()
        .filter(|p| {
            p.ends_with(".rs") && !p.starts_with("tools/paddock-dev/") && input.tree.read(p).is_some_and(|t| t.contains("KNOWN DEFECT"))
        })
        .cloned()
        .collect();
    for p in marked.iter().filter(|p| !reg.defects.iter().any(|d| &d.path == *p)) {
        finding(
            &mut out,
            Some(p),
            None,
            "defect",
            "says KNOWN DEFECT in a lint allowance but has no [[defect]] entry".into(),
            "Add a [[defect]] entry (reason, owner, since) to docs/gates.toml, or fix the defect.",
        );
    }
    for d in reg.defects.iter().filter(|d| !marked.contains(&d.path)) {
        finding(
            &mut out,
            Some(REGISTER),
            None,
            "defect",
            format!("[[defect]] {} is stale: the file no longer says KNOWN DEFECT", d.path),
            "Remove the entry.",
        );
    }
    // Docs (§5).
    let commands = match &input.conformance_commands {
        Ok(json) => serde_json::from_str::<BTreeSet<String>>(json).map_err(|why| format!("it is no JSON list of names: {why}")),
        Err(why) => Err(why.clone()),
    };
    let conformance_commands = match commands {
        Ok(names) => Some(names),
        Err(why) => {
            finding(
                &mut out,
                Some("conformance/src/cli.mjs"),
                None,
                "docs",
                format!(
                    "not measured: `paddock-conformance commands --json` could not be read, so the commands docs name are unchecked: {why}"
                ),
                "Run `node conformance/bin/paddock-conformance.mjs commands --json` and fix what it reports (node must be on PATH).",
            );
            None
        }
    };
    let known = Known {
        tree: input.tree,
        check_ids: ids.iter().filter(|i| !i.contains(['/', ':'])).cloned().collect(),
        allowed_ids: reg
            .planned
            .iter()
            .map(|p| p.id.clone())
            .chain(reg.retired.iter().map(|r| r.id.clone()))
            .collect(),
        conformance_commands,
        dev_commands: input.dev_commands.clone(),
    };
    for p in docs::check_docs(input.tree, &reg, &known, &docs::default_kinds()) {
        finding(&mut out, Some(&p.path), Some(p.line), "docs", p.message, &p.fix);
    }
    // Last, after every read. What such a file holds is not known, and nothing was counted for it.
    out.unread = input.tree.unread();
    out.unread.extend(checks::unread_packages(input.tree));
    for (file, why) in out.unread.clone() {
        finding(
            &mut out,
            Some(&file),
            None,
            "unread",
            format!("not measured: {file} cannot be read: {why}"),
            "Correct the file, or make it readable.",
        );
    }
    out
}

/// The summary table: per kind, how many checks are in each state.
pub fn summary(rows: &[Row]) -> String {
    let mut by: BTreeMap<&str, BTreeMap<&str, usize>> = BTreeMap::new();
    for r in rows {
        *by.entry(r.check.kind.name()).or_default().entry(r.state).or_default() += 1;
    }
    let states = [
        "gated",
        "n/a",
        "conditional",
        "report-only",
        "registered",
        "measurement",
        "harness",
        "broken",
        "not gated",
    ];
    let mut s = format!(
        "| kind | total | {} |\n|---|---|{}|\n",
        states.join(" | "),
        "---|".repeat(states.len())
    );
    for (k, m) in &by {
        let total: usize = m.values().sum();
        s.push_str(&format!(
            "| {k} | {total} | {} |\n",
            states
                .iter()
                .map(|st| m.get(st).copied().unwrap_or(0).to_string())
                .collect::<Vec<_>>()
                .join(" | ")
        ));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gates::tree::MemTree;

    const LIST: &str = r#"[{"id":"C06","scope":"root","mode":"gate","needs":"all","file":"conformance/src/checks/C06.mjs"},{"id":"C13","scope":"apps","mode":"gate","needs":"rust","file":"conformance/src/checks/C13.mjs"}]"#;
    const CI: &str = "on:\n  pull_request:\njobs:\n  c:\n    runs-on: ubuntu-latest\n    steps:\n      - run: node conformance/bin/paddock-conformance.mjs --app paddock --root . --only C06\n      - run: ./dev gates check\n      - run: ./dev check test-features\n";
    const REG_HEAD: &str = "version = 1\n[docs]\ninclude = [\"AGENTS.md\"]\nexclude = []\n[measurements]\nfiles = [\"notes/*.txt\"]\n";

    fn run(register: Option<&str>, files: &[(&str, &str)], contracts: &[(&str, &str)]) -> Outcome {
        run_with(register, files, contracts, &AllMarks)
    }

    fn run_with(register: Option<&str>, files: &[(&str, &str)], contracts: &[(&str, &str)], planner: &dyn gating::Planner) -> Outcome {
        run_probes(register, files, contracts, planner, Vec::new())
    }

    fn run_probes(
        register: Option<&str>,
        files: &[(&str, &str)],
        contracts: &[(&str, &str)],
        planner: &dyn gating::Planner,
        probes: Vec<ProbeRow>,
    ) -> Outcome {
        let tree = MemTree::new(files);
        let mut sources = Sources::default();
        sources.workflows.insert(".gitea/workflows/ci.yml".into(), CI.into());
        for (a, t) in contracts {
            sources.contracts.insert(a.to_string(), t.to_string());
        }
        evaluate(&Input {
            tree: &tree,
            sources: &sources,
            conformance_list: Ok(LIST.into()),
            conformance_commands: Ok(r#"["list","commands"]"#.into()),
            dev_commands: ["gates", "gates check"].iter().map(|s| s.to_string()).collect(),
            register_text: register.map(str::to_string),
            base_register_text: Ok(register.unwrap_or(REG_HEAD).to_string()),
            history: Vec::new(),
            release_tag: None,
            planner,
            history_error: None,
            warn: false,
            shallow: false,
            stage: paddock_approvals::Stage::Landing,
            new_entry_findings: Default::default(),
            probes,
        })
    }

    fn messages(o: &Outcome) -> Vec<String> {
        o.findings.iter().map(|f| format!("{} {}", f.id, f.message)).collect()
    }

    /// What of the real tree the register leaves out, because only a job uses it that reports on the run: the page's workflow and action, no other.
    /// A check that is moved into that job would leave the register without a word, and one that other jobs use too must stay in it.
    #[test]
    fn tree_only_the_action_of_the_runs_page_is_left_out() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let sources = crate::gates::edge::load_sources(&root).expect("the checkout reads");
        let name = |dir: &String| format!("action:{}", dir.rsplit('/').next().unwrap());
        let mut left: BTreeSet<String> = sources.actions.keys().map(name).collect();
        let callable = sources.workflows.iter().filter(|(_, text)| text.contains("workflow_call"));
        left.extend(callable.map(|(p, _)| format!("workflow:{}", p.rsplit('/').next().unwrap())));
        assert!(left.len() > 10 && left.contains("action:dev-tool-cache"), "{left:?}");
        let out = evaluate(&Input {
            tree: &MemTree::new(&[]),
            sources: &sources,
            conformance_list: Ok(LIST.into()),
            conformance_commands: Ok(r#"["list","commands"]"#.into()),
            dev_commands: BTreeSet::new(),
            register_text: None,
            base_register_text: Ok(REG_HEAD.into()),
            history: Vec::new(),
            release_tag: None,
            planner: &AllMarks,
            history_error: None,
            warn: false,
            shallow: false,
            stage: paddock_approvals::Stage::Landing,
            new_entry_findings: Default::default(),
            probes: Vec::new(),
        });
        for row in &out.rows {
            left.remove(&row.check.id);
        }
        assert_eq!(
            left,
            BTreeSet::from(["action:run-page".to_string(), "workflow:run-page.yml".to_string()])
        );
    }

    /// Every file turns every output on.
    struct AllMarks;
    impl gating::Planner for AllMarks {
        fn marks(&self, _: &str) -> Option<BTreeSet<String>> {
            Some(
                ["conformance", "any_app", "ui", "crates", "tools"]
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
            )
        }
    }

    /// A planner that cannot answer and says why.
    struct Down;
    impl gating::Planner for Down {
        fn marks(&self, _: &str) -> Option<BTreeSet<String>> {
            None
        }
        fn failure(&self) -> Option<String> {
            Some("the planner did not finish within 60 seconds".into())
        }
    }

    /// `run`, with a workflow of its own and the contract of a root project (`tools`).
    fn run_step(register: &str, workflow: &str, tools_contract: Option<&str>) -> Outcome {
        let tree = MemTree::new(&[]);
        let mut sources = Sources::default();
        sources.workflows.insert(".gitea/workflows/ci.yml".into(), workflow.into());
        if let Some(c) = tools_contract {
            sources.root_contracts.insert("tools".into(), c.into());
        }
        evaluate(&Input {
            tree: &tree,
            sources: &sources,
            conformance_list: Ok(LIST.into()),
            conformance_commands: Ok(r#"["list","commands"]"#.into()),
            dev_commands: ["gates", "gates check"].iter().map(|s| s.to_string()).collect(),
            register_text: Some(register.to_string()),
            base_register_text: Ok(register.to_string()),
            history: Vec::new(),
            release_tag: None,
            planner: &AllMarks,
            history_error: None,
            warn: false,
            shallow: false,
            stage: paddock_approvals::Stage::Landing,
            new_entry_findings: Default::default(),
            probes: Vec::new(),
        })
    }

    const STEP_CI: &str = "on:\n  pull_request:\njobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: ./dev ci run tools hooks\n        continue-on-error: true\n";
    const STEP_CONTRACT: &str = r#"{"hooks": ["bash .claude/hooks/run-tests.sh"]}"#;
    fn step_register() -> String {
        format!(
            "{REG_HEAD}\n[[report_only]]\nid = \"step:tools/hooks\"\nreason = \"x\"\nowner = \"o\"\nsince = 2026-11-08\napproved = \"coordinator\"\n"
        )
    }

    /// Positive control for the push gate's `gates-register` row (ER-33): the command it runs does see a root conformance check that
    /// no CI line names, says which one, and stays silent for the wired one (C06; CI's line names only C06).
    #[test]
    fn a_conformance_check_no_ci_line_runs_is_a_finding_that_names_it_and_a_wired_one_is_not() {
        let list = r#"[{"id":"C06","scope":"root","mode":"gate","needs":"all","file":"conformance/src/checks/C06.mjs"},{"id":"C999","scope":"root","mode":"gate","needs":"all","file":"conformance/src/checks/C999.mjs"}]"#;
        let tree = MemTree::new(&[]);
        let mut sources = Sources::default();
        sources.workflows.insert(".gitea/workflows/ci.yml".into(), CI.into());
        let o = evaluate(&Input {
            tree: &tree,
            sources: &sources,
            conformance_list: Ok(list.into()),
            conformance_commands: Ok(r#"["list","commands"]"#.into()),
            dev_commands: ["gates", "gates check"].iter().map(|s| s.to_string()).collect(),
            register_text: Some(REG_HEAD.to_string()),
            base_register_text: Ok(REG_HEAD.to_string()),
            history: Vec::new(),
            release_tag: None,
            planner: &AllMarks,
            history_error: None,
            warn: false,
            shallow: false,
            stage: paddock_approvals::Stage::Landing,
            new_entry_findings: Default::default(),
            probes: Vec::new(),
        });
        let m = messages(&o);
        assert!(
            m.iter()
                .any(|x| x.contains("C999") && x.contains("is run by no reachable, resolved CI line")),
            "C999 is unwired and must be named: {m:?}"
        );
        assert!(!m.iter().any(|x| x.contains("C06")), "C06 is wired: {m:?}");
    }

    /// What the check could not read is a finding with the reason, whatever the readers behind it make of the gap.
    #[test]
    fn what_cannot_be_read_is_a_finding() {
        let found = |o: &Outcome, id: &str, words: &str| o.findings.iter().any(|f| f.id == id && f.message.contains(words));
        let fine = run(Some(REG_HEAD), &[("ui/package.json", "{}")], &[("x", "{}")]);
        for id in ["unread", "ci-model", "docs"] {
            assert!(!found(&fine, id, ""), "control: {:?}", messages(&fine));
        }
        let o = run(Some(REG_HEAD), &[("ui/package.json", "{")], &[("x", "{")]);
        assert!(found(&o, "unread", "ui/package.json cannot be read"), "{:?}", messages(&o));
        assert!(found(&o, "ci-model", "apps/x/paddock.ci.json"), "{:?}", messages(&o));

        /// A tree with one file that cannot be read.
        struct Shut;
        impl Tree for Shut {
            fn files(&self) -> &[String] {
                &[]
            }
            fn read(&self, _: &str) -> Option<String> {
                None
            }
            fn unread(&self) -> Vec<(String, String)> {
                vec![("AGENTS.md".into(), "Permission denied".into())]
            }
        }
        let of = |commands: Result<String, String>| {
            evaluate(&Input {
                tree: &Shut,
                sources: &Sources::default(),
                conformance_list: Ok(LIST.into()),
                conformance_commands: commands,
                dev_commands: Default::default(),
                register_text: Some(REG_HEAD.to_string()),
                base_register_text: Ok(REG_HEAD.to_string()),
                history: Vec::new(),
                release_tag: None,
                planner: &AllMarks,
                history_error: None,
                warn: false,
                shallow: false,
                stage: paddock_approvals::Stage::Landing,
                new_entry_findings: Default::default(),
                probes: Vec::new(),
            })
        };
        let o = of(Ok("[]".into()));
        assert!(
            found(&o, "unread", "AGENTS.md cannot be read: Permission denied") && !found(&o, "docs", ""),
            "{:?}",
            messages(&o)
        );
        assert!(found(&of(Err("no node".into())), "docs", "unchecked: no node"));
        assert!(found(&of(Ok("no json".into())), "docs", "unchecked: it is no JSON list of names"));
    }

    /// `./dev ci run conformance` runs with the checks that its contract lists.
    #[test]
    fn a_contract_that_does_not_say_which_checks_run_is_a_finding() {
        let ci =
            "on:\n  pull_request:\njobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: ./dev ci run conformance paddock\n";
        let of = |lists: &str| {
            let mut sources = Sources::default();
            sources.workflows.insert(".gitea/workflows/ci.yml".into(), ci.into());
            let contract = format!(
                r#"{{"paddock": ["node a.mjs $PADDOCK_CONFORMANCE_ARGS"], "conformance": {{"app": "paddock", "root": ".", "strict": [], {lists}}}}}"#
            );
            sources.root_contracts.insert("conformance".into(), contract);
            ci::build(&sources).problems
        };
        assert_eq!(of(r#""only": ["C06"], "rust": ["C39"]"#), []);
        let js = of(r#""rust": ["C39"]"#);
        assert!(
            js.iter().any(|(_, why)| why.starts_with("PADDOCK_CONFORMANCE_ARGS is not known")),
            "{js:?}"
        );
        let rust = of(r#""only": ["C06"], "rust": []"#);
        assert!(
            rust.iter()
                .any(|(_, why)| why.starts_with("PADDOCK_CONFORMANCE_RUST_ARGS is not known")),
            "{rust:?}"
        );
    }

    #[test]
    fn a_report_only_test_step_is_registered_by_step_id_and_the_flip_is_enforced() {
        let step = |o: &Outcome| {
            messages(o)
                .into_iter()
                .filter(|m| m.contains("step:tools/hooks"))
                .collect::<Vec<_>>()
        };
        // a continue-on-error step with an entry: no finding about the entry
        assert!(step(&run_step(&step_register(), STEP_CI, Some(STEP_CONTRACT))).is_empty());
        // the step blocks (continue-on-error removed): the entry is stale
        let blocking = STEP_CI.replace("        continue-on-error: true\n", "");
        let m = step(&run_step(&step_register(), &blocking, Some(STEP_CONTRACT)));
        assert!(m.iter().any(|x| x.contains("is stale: the step blocks now")), "{m:?}");
        // no workflow runs it, or the phase is gone
        let none = "on:\n  pull_request:\njobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo hi\n";
        let m = step(&run_step(&step_register(), none, Some(STEP_CONTRACT)));
        assert!(m.iter().any(|x| x.contains("no workflow runs")), "{m:?}");
        let m = step(&run_step(&step_register(), STEP_CI, Some(r#"{"tests": []}"#)));
        assert!(m.iter().any(|x| x.contains("is not found: ")), "{m:?}");
        // the contract cannot be read: the entry isn't stale
        let m = step(&run_step(&step_register(), STEP_CI, Some("{")));
        assert!(m.iter().any(|x| x.contains("is not found: not valid JSON")), "{m:?}");
        // a malformed id
        let bad = step_register().replace("step:tools/hooks", "step:tools");
        let m = messages(&run_step(&bad, STEP_CI, Some(STEP_CONTRACT)));
        assert!(m.iter().any(|x| x.contains("is not `step:<project>/<phase>`")), "{m:?}");
    }

    /// C100 over a register with the wired `step:tools/hooks` entry, against `base`, at `stage`.
    fn run_approvals(register: &str, base: Result<&str, &str>, stage: paddock_approvals::Stage) -> Outcome {
        let tree = MemTree::new(&[]);
        let mut sources = Sources::default();
        sources.workflows.insert(".gitea/workflows/ci.yml".into(), STEP_CI.into());
        sources.root_contracts.insert("tools".into(), STEP_CONTRACT.into());
        sources.contracts.insert("debrief".into(), "{}".into());
        evaluate(&Input {
            tree: &tree,
            sources: &sources,
            conformance_list: Ok(LIST.into()),
            conformance_commands: Ok(r#"["list","commands"]"#.into()),
            dev_commands: ["gates", "gates check"].iter().map(|s| s.to_string()).collect(),
            register_text: Some(register.to_string()),
            base_register_text: base.map(str::to_string).map_err(str::to_string),
            history: Vec::new(),
            release_tag: None,
            planner: &AllMarks,
            history_error: None,
            warn: false,
            shallow: false,
            stage,
            new_entry_findings: Default::default(),
            probes: Vec::new(),
        })
    }

    /// The C178/C179 case: a branch adds a report-only entry without `approved`. A push may carry it (a warning); a trial and
    /// landing refuse it; an entry main already carries without it is refused at every stage (ER-39, ER-41).
    #[test]
    fn a_report_only_entry_the_branch_adds_without_approval_warns_at_a_push_and_fails_a_trial() {
        use paddock_approvals::Stage;
        let with = step_register();
        let without = with.replace("approved = \"coordinator\"\n", "");
        let lacks = |o: &Outcome| messages(o).iter().any(|m| m.contains("step:tools/hooks") && m.contains("approved"));
        let warned = |o: &Outcome| {
            o.warnings
                .iter()
                .any(|w| w.message.contains("step:tools/hooks") && w.message.contains("approved"))
        };
        let base = Ok(REG_HEAD);
        let push = run_approvals(&without, base, Stage::BranchPush);
        assert!(!lacks(&push) && warned(&push), "a push: warning only: {:?}", messages(&push));
        for stage in [Stage::Trial, Stage::Landing] {
            let o = run_approvals(&without, base, stage);
            assert!(lacks(&o) && !warned(&o), "{stage:?}: {:?}", messages(&o));
        }
        // Main carries the entry without approval: an error even at a push.
        assert!(lacks(&run_approvals(&without, Ok(&without), Stage::BranchPush)));
        // Approved: nothing at any stage; an unknown approver is a mismatch (error) at a push too.
        assert!(!lacks(&run_approvals(&with, base, Stage::Trial)) && !warned(&run_approvals(&with, base, Stage::Trial)));
        let bad = with.replace("\"coordinator\"", "\"agent\"");
        assert!(lacks(&run_approvals(&bad, base, Stage::BranchPush)));
    }

    /// A ratchet that got a member is refused, the user's record lets it in, and the same record on the base is used up.
    #[test]
    fn a_ratchet_grows_by_a_record_that_this_branch_brings_and_no_other_way() {
        let with = |members: &str| {
            format!(
                "{REG_HEAD}\n[[ratchet]]\nid = \"C13\"\napp = \"debrief\"\nnot_yet = [{members}]\nowner = \"DBR-LINT\"\ntarget = \"debrief-v1.3.0\"\napproved = \"user\"\n"
            )
        };
        let line = paddock_approvals::growth_line("C100", &["not_yet C13 debrief b".to_string()]);
        let record = format!(
            "\n{}\n",
            line.replace("<day>", "2026-12-29").replacen("]] ", "]]\n", 1).replace(", ", "\n")
        );
        let (base, now) = (with("\"a\""), with("\"a\", \"b\""));
        let refused = |register: &str, base: &str| {
            let o = run_approvals(register, Ok(base), paddock_approvals::Stage::Landing);
            messages(&o).iter().any(|m| m.contains("`b` was added to not_yet"))
        };
        assert!(refused(&now, &base));
        assert!(!refused(&format!("{now}{record}"), &base));
        assert!(refused(&format!("{now}{record}"), &format!("{base}{record}")), "it is used up");
    }

    /// A list for an app that doesn't exist lets every tag of the app through that was meant.
    #[test]
    fn a_ratchet_names_an_app_that_there_is() {
        let of = |app: &str| {
            format!(
                "{REG_HEAD}\n[[ratchet]]\nid = \"C13\"\napp = \"{app}\"\nnot_yet = [\"a\"]\nowner = \"o\"\ntarget = \"debrief-v1.3.0\"\napproved = \"user\"\n"
            )
        };
        for (app, there) in [("debrief", true), ("Debrief", false), ("debreif", false), ("tools", false)] {
            let register = of(app);
            let m = messages(&run_approvals(&register, Ok(&register), paddock_approvals::Stage::BranchPush));
            assert_eq!(!m.iter().any(|m| m.contains("there is no apps/")), there, "{app}: {m:?}");
        }
    }

    /// Everybody who compares with the register at the base, over each form that a base can have: a list that grew, or an approval that is used
    /// up, never passes because the base could not be read. The register of this branch says so for itself.
    #[test]
    fn no_reader_of_the_base_takes_one_it_cannot_read_for_an_empty_one() {
        use paddock_approvals::Stage::Landing;
        const TAG: &str = "debrief-v1.0.0";
        let ratchet = |members: &str, more: &str| {
            format!(
                "{REG_HEAD}\n[[ratchet]]\nid = \"C13\"\napp = \"debrief\"\nnot_yet = [{members}]\ntarget = \"debrief-v1.3.0\"\napproved = \"user\"\n{more}"
            )
        };
        let owner = "owner = \"DBR-LINT\"\n";
        let line = paddock_approvals::growth_line("C100", &["not_yet C13 debrief b".to_string()]);
        let record = format!(
            "\n{}\n",
            line.replace("<day>", "2026-12-29").replacen("]] ", "]]\n", 1).replace(", ", "\n")
        );
        let now = ratchet("\"a\", \"b\"", owner);
        let good = ratchet("\"a\"", owner);
        let dated =
            format!("{good}\n[[not_gated]]\nid = \"C1\"\nreason = \"r\"\nowner = \"o\"\nsince = 2026-12-01\nreview_by = 2027-01-01\n");
        let no_toml = format!("{good}\n[[");
        let (no_owner, no_table) = (ratchet("\"a\"", ""), format!("ratchet = [3]\n{REG_HEAD}"));
        let no_approvals = format!("defect = 3\n{good}");
        // The form, the base, what every reader says of it, and the next step.
        let grew = "`b` was added to not_yet";
        let table: [(&str, Result<&str, &str>, &str, &str); 7] = [
            ("readable", Ok(&good), grew, "remove it from not_yet"),
            (
                "an old form that the reader still knows",
                Ok(&dated),
                grew,
                "remove it from not_yet",
            ),
            (
                "missing or unreadable",
                Err("its file object is missing"),
                "its file object is missing",
                "In a shallow clone run `git fetch --unshallow origin`",
            ),
            ("no TOML", Ok(&no_toml), "not valid TOML", "read main's old form too"),
            (
                "a list without its owner",
                Ok(&no_owner),
                "lacks id, app, owner or target",
                "read main's old form too",
            ),
            ("a list that is no table", Ok(&no_table), "is no table", "read main's old form too"),
            (
                "approvals of another form",
                Ok(&no_approvals),
                "is not an array of tables",
                "read main's old form too",
            ),
        ];
        for (form, base, says, next) in table {
            // The record approves this growth once, so it counts only where the base is known not to have it.
            for (register, approved) in [(now.clone(), false), (format!("{now}{record}"), true)] {
                let known = says == grew;
                let o = run_approvals(&register, base, Landing);
                let of_base: Vec<&Finding> = o.findings.iter().filter(|f| f.id == "register").collect();
                assert_eq!(of_base.len(), usize::from(!(known && approved)), "{form}: {:?}", o.findings);
                assert!(
                    of_base
                        .iter()
                        .all(|f| f.message.contains(says) && f.fix.contains(next) && (known || f.message.contains("not measured"))),
                    "{form}: {of_base:?}"
                );
            }
            // The release reads no approvals.
            if form != "approvals of another form" {
                let refused = register::release_refusals(Some(&now), base, TAG);
                assert!(
                    refused.len() == 1 && refused[0].contains(says) && refused[0].contains(next),
                    "{form}: {refused:?}"
                );
            }
        }
        assert!(register::release_refusals(Some(&good), Ok(&good), TAG).is_empty());
    }

    /// A new `[[report_only]]` entry is compared with the base too, so an unreadable base is said without any ratchet or record.
    #[test]
    fn an_unreadable_base_is_said_for_a_register_without_a_ratchet() {
        let o = run_approvals(REG_HEAD, Err("its file object is missing"), paddock_approvals::Stage::Landing);
        let said = o.findings.iter().filter(|f| f.id == "register");
        let said: Vec<&str> = said.map(|f| f.message.as_str()).collect();
        assert!(said.len() == 1 && said[0].contains("its file object is missing"), "{said:?}");
    }

    /// The branch's own register is read strictly: in a form that one of the two readers doesn't know, no approval is judged, and the check, the
    /// release and the landing are red instead.
    #[test]
    fn a_register_in_another_form_never_passes() {
        use paddock_approvals::Stage::{BranchPush, Landing};
        let good = "version = 1\n[[ratchet]]\nid = \"C13\"\napp = \"debrief\"\nowner = \"o\"\ntarget = \"debrief-v1.3.0\"\napproved = \"user\"\nnot_yet = [\"a\"]\n";
        let unapproved = "[[not_gated]]\nid = \"C1\"\nreason = \"r\"\nowner = \"o\"\nsince = 2026-12-01\n";
        let tail = |form: &str| format!("{good}{unapproved}{form}\n");
        let head = |form: &str| format!("{form}\nversion = 1\n{unapproved}");
        let table = [
            (tail("[defect]"), "[[defect]] is no list of tables"),
            (tail("[planned]"), "[[planned]] is no list of tables"),
            (tail("[register_growth]"), "[[register_growth]] is no list of tables"),
            (head("ratchet = 3"), "[[ratchet]] is no list of tables"),
            (head("ratchet = [3]"), "[[ratchet]] #1 is no table"),
            (tail("[["), "not valid TOML"),
            (tail("").replace("[\"a\"]", "\"a\""), "not_yet is not a list of texts"),
            (
                tail("").replace("owner = \"o\"\ntarget", "target"),
                "lacks id, app, owner or target",
            ),
        ];
        let said = |register: &str, stage| messages(&run_approvals(register, Ok(good), stage));
        let lacks = |m: &[String]| m.iter().any(|m| m.contains("[[not_gated]] C1 lacks approved"));
        assert!(lacks(&said(&tail(""), Landing)), "the entry that no form may hide");
        for (register, says) in table {
            for stage in [BranchPush, Landing] {
                let m = said(&register, stage);
                assert_eq!(m.iter().filter(|m| m.contains(says)).count(), 1, "{register}: {m:?}");
            }
            let refused = register::release_refusals(Some(&register), Ok(good), "debrief-v1.0.0");
            assert!(refused.iter().any(|r| r.contains(says)), "{register}: {refused:?}");
        }
        // A form that only the approvals don't know would be said by themselves.
        let mut out = Outcome::default();
        approvals("defect = 3", None, Landing, &mut out);
        assert!(
            out.findings.len() == 1 && out.findings[0].message.contains("[[defect]]"),
            "{:?}",
            out.findings
        );
    }

    /// User decision 526, positive controls: a report-only entry open since 2025 neither blocks (landing, tag) nor warns, an entry that
    /// still has a `review_by` is a finding, and the same register without the date is clean.
    #[test]
    fn a_long_open_entry_blocks_nothing_and_a_dated_entry_is_refused() {
        use paddock_approvals::Stage;
        let old = step_register().replace("since = 2026-11-08", "since = 2025-01-01");
        for stage in [Stage::BranchPush, Stage::Trial, Stage::Landing] {
            let o = run_approvals(&old, Ok(&old), stage);
            assert!(
                !messages(&o).iter().any(|m| m.contains("step:tools/hooks")),
                "{stage:?}: {:?}",
                messages(&o)
            );
            assert!(o.warnings.is_empty(), "{stage:?}: {:?}", o.warnings);
        }
        let dated = old.replace("approved", "review_by = 2025-02-01\napproved");
        let m = messages(&run_approvals(&dated, Ok(&old), Stage::Landing));
        assert!(m.iter().any(|x| x.contains("review_by") && x.contains("decision 526")), "{m:?}");
    }

    #[test]
    fn a_planner_that_cannot_answer_is_not_measured_and_the_finding_names_why() {
        let o = run_with(Some(REG_HEAD), &[], &[], &Down);
        let m = messages(&o);
        let f = m
            .iter()
            .find(|x| x.contains("planner could not say"))
            .unwrap_or_else(|| panic!("{m:?}"));
        assert!(
            f.contains("the planner did not finish within 60 seconds"),
            "the cause is in the finding: {f}"
        );
    }

    const RUST_APP: &str = r#"{"cargo": "."}"#;

    #[test]
    fn an_ungated_check_is_a_finding_and_a_registered_one_is_not() {
        let o = run(Some(REG_HEAD), &[], &[("dyno", RUST_APP)]);
        let m = messages(&o);
        assert_eq!(m.len(), 1, "{m:?}");
        assert!(m[0].starts_with("conformance C13 is not gated for dyno"), "{m:?}");
        assert!(
            o.findings[0]
                .annotation()
                .starts_with("::error file=conformance/src/checks/C13.mjs,line=1::C100 conformance C13 ")
        );
        assert!(o.findings[0].annotation().contains(" Fix: "));
        // registered: no finding
        let reg = format!(
            "{REG_HEAD}\n[[not_gated]]\nid = \"C13\"\napps = [\"dyno\"]\nreason = \"x\"\nowner = \"o\"\nsince = 2026-11-08\napproved = \"coordinator\"\n"
        );
        assert!(run(Some(&reg), &[], &[("dyno", RUST_APP)]).findings.is_empty());
    }

    #[test]
    fn the_register_cannot_go_stale() {
        // the entry still lists an app that is no longer a gap (pitcrew has no Rust, so it is not applicable)
        let reg = format!(
            "{REG_HEAD}\n[[not_gated]]\nid = \"C13\"\napps = [\"dyno\", \"pitcrew\"]\nreason = \"x\"\nowner = \"o\"\nsince = 2026-11-08\napproved = \"coordinator\"\n"
        );
        let m = messages(&run(Some(&reg), &[], &[("dyno", RUST_APP), ("pitcrew", "{}")]));
        assert!(m.iter().any(|x| x.contains("lists pitcrew which is now gated")), "{m:?}");
        // an entry for a check that is gated, and one that does not exist
        let reg = format!(
            "{REG_HEAD}\n[[not_gated]]\nid = \"C06\"\nreason = \"x\"\nowner = \"o\"\nsince = 2026-11-08\napproved = \"coordinator\"\n\n[[not_gated]]\nid = \"C99\"\nreason = \"x\"\nowner = \"o\"\nsince = 2026-11-08\napproved = \"coordinator\"\n"
        );
        let m = messages(&run(Some(&reg), &[], &[]));
        assert!(m.iter().any(|x| x.contains("C06") && x.contains("stale")), "{m:?}");
        assert!(m.iter().any(|x| x.contains("C99") && x.contains("no longer exists")), "{m:?}");
    }

    #[test]
    fn a_missing_or_broken_register_is_a_finding() {
        assert!(
            messages(&run(None, &[], &[]))
                .iter()
                .any(|m| m.contains("docs/gates.toml does not exist"))
        );
        assert!(
            messages(&run(Some("version = 1\n[[not_gated]]\nid = \"C13\"\n"), &[], &[]))
                .iter()
                .any(|m| m.contains("lacks"))
        );
    }

    #[test]
    fn ignored_tests_are_registered_by_file_with_a_gate() {
        let files = [
            ("crates/a/Cargo.toml", "[workspace]\n"),
            (
                "crates/a/tests/it.rs",
                "#[test]\n#[ignore = \"vm\"]\nfn vm_one() {}\n#[test]\n#[ignore]\nfn bench_one() {}\n",
            ),
        ];
        // bad: no entry
        let m = messages(&run(Some(REG_HEAD), &files, &[]));
        assert_eq!(m.iter().filter(|x| x.starts_with("ignored-test")).count(), 2, "{m:?}");
        // good: one entry not-gated, one measurement that a results block records
        let reg = format!(
            "{REG_HEAD}\n[[ignored]]\npath = \"crates/a/tests/it.rs\"\ntests = [\"vm_one\"]\ngate = \"not-gated\"\nreason = \"vm\"\nowner = \"o\"\nsince = 2026-11-08\napproved = \"coordinator\"\n\n[[ignored]]\npath = \"crates/a/tests/it.rs\"\ntests = [\"bench_one\"]\ngate = \"measurement\"\nreason = \"bench\"\nowner = \"o\"\nsince = 2026-11-08\napproved = \"coordinator\"\n"
        );
        let mut with_bench = files.to_vec();
        with_bench.push(("notes/bench.txt", "results: crates/a/tests/it.rs bench_one 12 ms"));
        assert!(run(Some(&reg), &with_bench, &[]).findings.is_empty());
        // bad: the measurement nobody records
        let m = messages(&run(Some(&reg), &files, &[]));
        assert!(m.iter().any(|x| x.contains("registered as a measurement")), "{m:?}");
        // bad: an entry for a test that is gone
        let gone = reg.replace("vm_one", "vm_gone");
        let m = messages(&run(Some(&gone), &with_bench, &[]));
        assert!(m.iter().any(|x| x.contains("vm_gone")), "{m:?}");
    }

    fn probe_row(file: &str, test: &str, vars: &[&str]) -> ProbeRow {
        ProbeRow {
            name: "p".into(),
            file: file.into(),
            test: test.into(),
            vars: vars.iter().map(|v| v.to_string()).collect(),
        }
    }

    /// User decision 476, with its positive control (ER-33): a probe row covers its `#[ignore]`d test with no register entry; hide the row
    /// and the register goes red for that test; an entry that still lists a covered test, a row naming a test that is gone or not ignored are findings.
    #[test]
    fn a_probe_row_covers_its_ignored_test_and_hiding_the_row_turns_it_red() {
        let files = [
            ("crates/a/Cargo.toml", "[workspace]\n"),
            (
                "crates/a/tests/it.rs",
                "#[test]\n#[ignore = \"reads the machine\"]\nfn real_one() {}\n#[test]\nfn plain() {}\n",
            ),
        ];
        let row = probe_row("crates/a/tests/it.rs", "real_one", &[]);
        // covered: no entry, no finding
        let o = run_probes(Some(REG_HEAD), &files, &[], &AllMarks, vec![row.clone()]);
        assert!(o.findings.is_empty(), "{:?}", messages(&o));
        assert!(o.rows.iter().any(|r| r.check.id.ends_with("::real_one") && r.state == "probe"));
        // positive control: the same tree with the row hidden is red for that test
        let m = messages(&run_probes(Some(REG_HEAD), &files, &[], &AllMarks, Vec::new()));
        assert!(m.iter().any(|x| x.starts_with("ignored-test") && x.contains("real_one")), "{m:?}");
        // an entry that still lists the covered test is stale
        let reg = format!(
            "{REG_HEAD}\n[[ignored]]\npath = \"crates/a/tests/it.rs\"\ntests = [\"real_one\"]\ngate = \"not-gated\"\nreason = \"r\"\nowner = \"o\"\nsince = 2026-11-08\napproved = \"coordinator\"\n"
        );
        let m = messages(&run_probes(Some(&reg), &files, &[], &AllMarks, vec![row]));
        assert!(m.iter().any(|x| x.contains("which the probe `p` covers")), "{m:?}");
        // a row naming a test that is gone, or one that is not ignored, fails closed
        for test in ["gone", "plain"] {
            let m = messages(&run_probes(
                Some(REG_HEAD),
                &files,
                &[],
                &AllMarks,
                vec![probe_row("crates/a/tests/it.rs", test, &[])],
            ));
            assert!(
                m.iter()
                    .any(|x| x.contains(&format!("the probe `p` names crates/a/tests/it.rs::{test}"))),
                "{test}: {m:?}"
            );
        }
        // an ignored test with neither a row nor an entry is still a finding
        let m = messages(&run_probes(
            Some(REG_HEAD),
            &files,
            &[],
            &AllMarks,
            vec![probe_row("crates/a/tests/it.rs", "gone", &[])],
        ));
        assert!(m.iter().any(|x| x.starts_with("ignored-test") && x.contains("real_one")), "{m:?}");
    }

    /// A test that returns at once without the probe's own variable is covered by the row that names that variable, and by no other row.
    #[test]
    fn a_probe_row_covers_an_env_gated_test_only_for_its_own_variable() {
        let files = [
            ("crates/a/Cargo.toml", "[workspace]\n"),
            (
                "crates/a/tests/it.rs",
                "#[test]\nfn replay() {\n    let Ok(spec) = std::env::var(\"MODEL_REPLAY\") else {\n        return;\n    };\n    let _ = spec;\n}\n",
            ),
        ];
        let ok = probe_row("crates/a/tests/it.rs", "replay", &["MODEL_REPLAY"]);
        let o = run_probes(Some(REG_HEAD), &files, &[], &AllMarks, vec![ok]);
        assert!(o.findings.is_empty(), "{:?}", messages(&o));
        let other = probe_row("crates/a/tests/it.rs", "replay", &["SOMETHING_ELSE"]);
        let m = messages(&run_probes(Some(REG_HEAD), &files, &[], &AllMarks, vec![other]));
        assert!(m.iter().any(|x| x.contains("the probe `p` names")), "{m:?}");
        assert!(m.iter().any(|x| x.starts_with("env-gated-test")), "{m:?}");
    }

    #[test]
    fn docs_naming_a_missing_check_fail_unless_planned() {
        let files = [("AGENTS.md", "register check C58 and C06\n")];
        let m = messages(&run(Some(REG_HEAD), &files, &[]));
        assert!(m.iter().any(|x| x.starts_with("docs names check C58")), "{m:?}");
        let reg = format!(
            "{REG_HEAD}\n[[planned]]\nid = \"C58\"\nadr = \"0034\"\nowner = \"o\"\nsince = 2026-11-08\napproved = \"coordinator\"\n"
        );
        assert!(run(Some(&reg), &files, &[]).findings.is_empty());
    }

    #[test]
    fn what_cannot_be_measured_is_reported_not_passed() {
        // a ratchet with no base to compare against, and a shallow checkout
        let reg = format!(
            "{REG_HEAD}\n[[ratchet]]\nid = \"C13\"\napp = \"debrief\"\nnot_yet = [\"x\"]\nowner = \"o\"\ntarget = \"debrief-v1.3.0\"\napproved = \"user\"\n"
        );
        let m = messages(&run_approvals(&reg, Err("no base"), paddock_approvals::Stage::Landing));
        assert!(
            m.iter().any(|x| x.contains("not measured: the register at the base revision")),
            "{m:?}"
        );
    }

    #[test]
    fn a_known_defect_allowance_needs_a_dated_entry_and_a_stale_entry_is_a_finding() {
        let files = [(
            "apps/dyno/crates/a/src/paths.rs",
            "#[expect(clippy::disallowed_methods, reason = \"KNOWN DEFECT, not a justification\")]\nfn f() {}\n",
        )];
        let m = messages(&run(Some(REG_HEAD), &files, &[]));
        assert!(
            m.iter().any(|x| x.contains("says KNOWN DEFECT") && x.starts_with("defect")),
            "{m:?}"
        );
        let reg = format!(
            "{REG_HEAD}\n[[defect]]\npath = \"apps/dyno/crates/a/src/paths.rs\"\nreason = \"shared /tmp folder\"\nowner = \"Dyno security fix (fix/dyno-no-shared-tmp-fallback)\"\nsince = 2026-11-08\napproved = \"coordinator\"\n"
        );
        assert!(run(Some(&reg), &files, &[]).findings.is_empty());
        // the defect is fixed (the marker is gone) but the entry stays
        let fixed = [("apps/dyno/crates/a/src/paths.rs", "fn f() {}\n")];
        assert!(messages(&run(Some(&reg), &fixed, &[])).iter().any(|x| x.contains("is stale")));
    }

    #[test]
    fn the_summary_counts_every_kind() {
        let o = run(Some(REG_HEAD), &[], &[]);
        let s = summary(&o.rows);
        assert!(s.contains("| conformance | 2 |"), "{s}");
        assert!(s.contains("| dev-check | 2 | 2 |"), "{s}");
    }
}
