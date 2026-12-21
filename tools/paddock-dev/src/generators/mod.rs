//! `./dev gen check` and the generator step of `./dev merge check` (ER-40: a generated or pinned file is regenerated, never
//! edited by hand, and drift is found where the change is made, not in CI).
//!
//! What goes stale after a merge is always a file some tool derives from other files: a lockfile, the message catalogues, the
//! notices, the workspace hack, a baseline, TypeScript from Rust. `docs/generators.toml` ([`registry`]) lists each family once,
//! with the command that checks it, the command that fixes it and the paths that mark it; this module runs the checks whose
//! paths a change touches ([`run`]) and reports drift with the regenerate command. The integrator's hand list of per-merge
//! checks is that file.
//!
//! Comparable practice (ER-37). Bazel keeps generated files out of the source tree and checks a `diff_test` per generated file;
//! Nx and turborepo declare a task's `inputs` and `outputs` globs and run only the tasks whose inputs changed; `cargo hakari
//! verify`, `cargo metadata --locked` and `npm ci` are each one tool's own check of one family. The registry takes the Nx
//! shape (inputs and outputs per entry, run what a change touches) and keeps each tool's own check as the command; it adds no
//! cache, no dependency graph and no new generator.
//!
//! Outcomes follow ADR 0089: current (exit 0), stale (exit 5, an `::error::` with the regenerate command) and not measured
//! (exit 6: a tool is missing, a required file is not on this tree, a timeout, the checkout is not the merge result). A check
//! that did not look is never a pass.

pub mod graph;
pub mod registry;
pub mod run;

use crate::git::Git;
use paddock_cli::{CliError, Exit, Report};
use paddock_cli::{Outcome, Verdict};
use registry::{PATH, Registry};
use run::{Checked, Runner};
use serde_json::json;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Arguments of `./dev gen check`.
pub struct CheckArgs {
    /// The repository root (default: found from the current folder).
    pub root: Option<PathBuf>,
    /// Run every generator, not only those a change touches.
    pub all: bool,
    /// Run only these ids.
    pub only: Vec<String>,
    /// The changed paths, instead of asking git.
    pub files: Vec<String>,
    /// The revision the change is measured against (its merge base with HEAD).
    pub base: String,
    /// Who the heavy generator builds are for ([`crate::priority`]).
    pub priority: crate::priority::Priority,
}

/// Reads and validates the registry of the repository at `root`.
pub fn load(root: &Path) -> Result<Registry, CliError> {
    let path = root.join(PATH);
    let text = std::fs::read_to_string(&path).map_err(|e| {
        CliError::failure(format!(
            "::error::generator registry NOT MEASURED: {} cannot be read: {e}. Next step: run from a Paddock checkout, or add the registry (see the schema at the top of {PATH}).",
            path.display()
        ))
    })?;
    let reg = Registry::parse(&text).map_err(|errs| {
        CliError::failure(format!(
            "::error::{PATH} is invalid:\n  {}\nNext step: fix the entries named above; the schema is documented at the top of the file.",
            errs.join("\n  ")
        ))
    })?;
    // `needs` names prerequisites of docs/prerequisites.toml: an id it does not declare would print a next step that does nothing.
    let known = match crate::prerequisites::registry::load(root) {
        Ok(Some(r)) => r.ids(),
        Ok(None) => std::collections::BTreeSet::new(),
        Err(e) => return Err(CliError::failure(format!("::error::{e}\nNext step: fix the register."))),
    };
    let unknown = reg.unknown_needs(&known);
    if unknown.is_empty() {
        Ok(reg)
    } else {
        Err(CliError::failure(format!(
            "::error::{PATH}: `needs` names a prerequisite that {} does not declare:\n  {}\nNext step: fix the id, or add the entry.",
            crate::prerequisites::registry::PATH,
            unknown.join("\n  ")
        )))
    }
}

/// The ids of the generators `changed` makes due, as the pre-push `goldens` row asks (ER-21, decision 228: goldens, lockfiles, notices
/// and the rest, only those the change touches), over the tree at `root` with the graph the planner already built: what the hand paths
/// mark and, for an entry that names `reads`, what the model reaches. The model is built only when an entry with `reads` is not already
/// marked by a path; when it cannot be built every such entry is due (a check that could not look is never a pass, ER-33).
pub fn row_due_in(
    root: &Path,
    history: &dyn paddock_repo_graph::History,
    graph: &crate::plan::RepoGraph,
    changed: &[String],
) -> Result<Vec<String>, String> {
    let reg = load(root).map_err(|e| format!("{e:?}"))?;
    let by_hand = reg.row_due(changed, &BTreeSet::new());
    let open: Vec<&registry::Generator> = reg
        .generators
        .iter()
        .filter(|g| g.manual.is_none() && !g.reads.is_empty() && !by_hand.contains(&g.id))
        .collect();
    if open.is_empty() {
        return Ok(by_hand);
    }
    let reached = match crate::repo_model::build_world(root, history, graph, None) {
        Ok(mut world) => {
            graph::with_generators(&mut world, &reg);
            graph::due(&world, &reg, changed).into_iter().map(|d| d.id).collect()
        }
        Err(why) => {
            eprintln!(
                "::warning::generators: the repository model could not be built ({why}), so every generator with `reads` is due. Next step: fix the cause above; `./dev plan --compare` shows the model."
            );
            open.iter().map(|g| g.id.clone()).collect()
        }
    };
    Ok(reg.row_due(changed, &reached))
}

/// The exit of a set of results, folded by the shared [`Verdict`] (broken 7, stale 5, not measured 6, current 0). No result at
/// all is a run in which nothing was due: it checked nothing and says so, and is exit 0 (a whole-tree run with nothing to check
/// is [`check_with`]'s not-measured).
pub fn exit_of(results: &[Checked]) -> Exit {
    if results.is_empty() {
        return Exit::Ok;
    }
    Verdict::strict(results.iter().map(|r| (format!("gen:{}", r.id), r.outcome.clone()))).exit()
}

/// The text of a finding list: its failing messages.
fn tail_of(o: &Outcome) -> String {
    o.detail()
}

/// The result lines: one per check, and an `::error::` for each stale or unmeasured one with the next step.
pub fn lines_of(results: &[Checked]) -> Vec<String> {
    let mut out = Vec::new();
    for r in results {
        match &r.outcome {
            Outcome::Clean(_) => out.push(format!(
                "gen {}: current ({:.1}s{}) [{}]",
                r.id,
                r.took.as_secs_f64(),
                r.built.map(|b| format!(", built in {:.1}s", b.as_secs_f64())).unwrap_or_default(),
                r.line
            )),
            Outcome::Findings(_) => out.push(format!(
                "::error::gen {}: STALE [{}]: {}. Next step: run `{}`, review and commit the result, then `./dev gen check --only {}`.",
                r.id,
                r.line,
                tail_of(&r.outcome),
                r.regenerate,
                r.id
            )),
            other => out.push(match r.needs.is_empty() {
                false => format!(
                    "::error::gen {}: NOT MEASURED: {}. Next step: run `./dev worktree ready --needs {}`, then `./dev gen check --only {}`; an unmeasured generator is not a current one.",
                    r.id,
                    tail_of(other),
                    r.needs.join(","),
                    r.id
                ),
                true => format!(
                    "::error::gen {}: NOT MEASURED: {}. Next step: make the check runnable ([{}]); an unmeasured generator is not a current one.",
                    r.id,
                    tail_of(other),
                    r.line
                ),
            }),
        }
    }
    out
}

/// The JSON array of results.
pub fn json_of(results: &[Checked]) -> serde_json::Value {
    results
        .iter()
        .map(|r| {
            let verdict = match &r.outcome {
                Outcome::Clean(_) => "current",
                Outcome::Findings(_) => "stale",
                _ => "not measured",
            };
            let detail = if matches!(r.outcome, Outcome::Clean(_)) {
                String::new()
            } else {
                tail_of(&r.outcome)
            };
            json!({"id": r.id, "verdict": verdict, "detail": detail, "check": r.line, "regenerate": r.regenerate,
                   "cost": r.cost.name(), "seconds": r.took.as_secs_f64(), "outcome": r.outcome.json(),
                   "build_seconds": r.built.map(|b| b.as_secs_f64()), "needs": r.needs})
        })
        .collect()
}

fn summary(due: &[&registry::Generator], total: usize) -> String {
    let ids: Vec<&str> = due.iter().map(|g| g.id.as_str()).collect();
    if due.is_empty() {
        format!("gen check: no generator is due ({total} registered; none of their paths changed)")
    } else {
        format!("gen check: {} of {total} due: {}", due.len(), ids.join(", "))
    }
}

/// Selects what is due for `changed` (or everything), runs it and builds the report. Pure but for the runner.
pub fn check_with(
    reg: &Registry,
    root: &Path,
    changed: &[String],
    all: bool,
    only: &[String],
    runner: &dyn Runner,
    log: &(dyn Fn(&str) + Sync),
) -> Result<Report, CliError> {
    check_with_due(reg, root, changed, &BTreeSet::new(), all, only, runner, log)
}

/// [`check_with`] with the ids the repository model made due as well (`graph_due`, from [`graph::due_ids`]): what is due is what
/// the hand paths mark and what the graph reaches.
#[allow(clippy::too_many_arguments)]
pub fn check_with_due(
    reg: &Registry,
    root: &Path,
    changed: &[String],
    graph_due: &BTreeSet<String>,
    all: bool,
    only: &[String],
    runner: &dyn Runner,
    log: &(dyn Fn(&str) + Sync),
) -> Result<Report, CliError> {
    for id in only {
        if reg.get(id).is_none() {
            return Err(CliError::usage(format!("No generator `{id}` in {PATH}.")).with_hint(format!(
                "Known: {}.",
                reg.generators.iter().map(|g| g.id.as_str()).collect::<Vec<_>>().join(", ")
            )));
        }
    }
    // `--only` names what to run whatever the change is; otherwise everything (`--all`) or what the change touches.
    let due: Vec<&registry::Generator> = if !only.is_empty() {
        reg.generators.iter().filter(|g| only.contains(&g.id)).collect()
    } else if all {
        reg.generators.iter().collect()
    } else {
        let hand = reg.due(changed);
        reg.generators
            .iter()
            .filter(|g| graph_due.contains(&g.id) || hand.iter().any(|h| h.id == g.id))
            .collect()
    };
    // A manual entry has no check: it is named, with what to do by hand, and does not change the exit.
    let (manual, due): (Vec<_>, Vec<_>) = due.into_iter().partition(|g| g.manual.is_some());
    let results = run::execute(root, &due, runner, log);
    let mut text = vec![summary(&due, reg.generators.len())];
    text.extend(lines_of(&results));
    for g in &manual {
        text.push(format!(
            "gen {}: no automatic check ({}); its paths changed, so regenerate by hand if its inputs did: `{}`",
            g.id,
            g.manual.as_deref().unwrap_or_default(),
            g.regenerate_line()
        ));
    }
    let exit = exit_of(&results);
    let data = json!({"outcome": match exit { Exit::Ok => "clean", Exit::Findings => "stale", _ => "not measured" },
                      "registered": reg.generators.len(), "due": due.iter().map(|g| g.id.clone()).collect::<Vec<_>>(),
                      "manual": manual.iter().map(|g| g.id.clone()).collect::<Vec<_>>(),
                      "results": json_of(&results)});
    let report = Report::new(data, text.join("\n"));
    Ok(if exit == Exit::Ok { report } else { report.with_exit(exit) })
}

/// `./dev gen check`.
pub fn command(a: &CheckArgs) -> Result<Report, CliError> {
    let root = crate::repo_root::repo_root(a.root.as_deref())?;
    let reg = load(&root)?;
    let changed = if a.all || !a.files.is_empty() {
        a.files.clone()
    } else {
        changed_since(&root, &a.base)?
    };
    // What the graph makes due (WP-7): when the model cannot be built, every generator is due (never fewer than the hand paths).
    let graph_due = if a.all || !a.only.is_empty() || reg.generators.iter().all(|g| g.reads.is_empty()) {
        BTreeSet::new()
    } else {
        let history = paddock_repo_graph::GitHistory::new(&root, std::time::Duration::from_secs(60));
        graph::due_ids(&root, &history, &reg, &changed).unwrap_or_else(|why| {
            eprintln!("::warning::gen check: the repository model could not be built ({why}), so every generator is due. Next step: fix the cause above; run `./dev plan --compare` to see the model.");
            reg.generators.iter().map(|g| g.id.clone()).collect()
        })
    };
    check_with_due(
        &reg,
        &root,
        &changed,
        &graph_due,
        a.all,
        &a.only,
        &run::Real::new(&root).with_priority(a.priority),
        &|l| crate::log_text::eline(l),
    )
}

/// The paths changed in the working tree since the merge base of `base` and HEAD (committed, staged, unstaged and new files).
fn changed_since(root: &Path, base: &str) -> Result<Vec<String>, CliError> {
    let git = Git::new(root);
    let gap = |e: String| {
        CliError::failure(format!(
            "::error::gen check NOT MEASURED: git could not list the change: {e}. Next step: give --base <rev> that exists, or --files a,b, or --all."
        ))
    };
    let tip = crate::base_ref::resolve(root, base).map_err(gap)?;
    let mb = git.text(&["merge-base", &tip, "HEAD"]).map_err(|e| gap(e.to_string()))?;
    let mut paths = git
        .paths(&["diff", "--name-only", "-z", "--no-renames", mb.trim()])
        .map_err(|e| gap(e.to_string()))?;
    paths.extend(
        git.paths(&["ls-files", "-z", "--others", "--exclude-standard"])
            .map_err(|e| gap(e.to_string()))?,
    );
    paths.sort();
    paths.dedup();
    Ok(paths)
}

/// The prerequisites (docs/prerequisites.toml ids) that the generators `changed` makes due `need` (`docs/generators.toml`, `needs`), in
/// order; `changed` gives the change's paths, or why they cannot be listed, and is called only when a registry exists. A registry or a change that cannot be read gives none, and says why; the rows then name
/// what is missing (ER-33).
pub fn needs_of(root: &Path, changed: &dyn Fn() -> Result<Vec<String>, String>) -> (Vec<String>, Option<String>) {
    needs_where(root, changed, &|_| true)
}

/// [`needs_of`] for the generators `keep` accepts only. The merge check defers a heavy generator that has a check (it runs beside the
/// member gate), so what the merge made due is judged with `|g| !(g.cost == Cost::Heavy && g.manual.is_none())`.
pub fn needs_where(
    root: &Path,
    changed: &dyn Fn() -> Result<Vec<String>, String>,
    keep: &dyn Fn(&registry::Generator) -> bool,
) -> (Vec<String>, Option<String>) {
    // A tree with no generator registry has no generator to need anything.
    if !root.join(registry::PATH).exists() {
        return (Vec::new(), None);
    }
    let Ok(reg) = load(root) else {
        return (
            Vec::new(),
            Some("the generator registry cannot be read (run `./dev gen check` for the cause)".to_string()),
        );
    };
    // Read only now: a tree with no registry costs no git start (ready-check's spawn budget counts them).
    let changed = match changed() {
        Ok(c) => c,
        Err(e) => return (Vec::new(), Some(format!("the paths the change touches cannot be listed ({e})"))),
    };
    let mut needs: Vec<String> = Vec::new();
    for n in reg.due(&changed).iter().filter(|g| keep(g)).flat_map(|g| g.needs.iter()) {
        if !needs.contains(n) {
            needs.push(n.clone());
        }
    }
    (needs, None)
}

#[cfg(test)]
mod tests;
