//! What a job's tests depend on beyond the files of their crate: the CI settings part of the key (ADR 0116 §2, "the test step's own command
//! and `env:`", the pins of the tools, and the actions the job runs). One function, read by the plan side and the record side through
//! [`super::cmd::candidates_in`], so they cannot disagree on what the settings are (ER-22).
//!
//! The text of every `ci.yml` job that runs for the workspace's project ([`crate::plan_gitea::CI_JOBS`], the table the job model is held to),
//! every local action those jobs run (and the actions those run, and their files), the CI kit's scripts (`conformance/ci`) and the files that
//! pin a tool (`rust-toolchain.toml`, `.nvmrc`), and the workflow's header (its own `env:`). The environment a test is launched with is not read
//! here but at the launch ([`super::launch_env`]), where it is known. A change to any of them is a different key: it over-invalidates (a job's text edit that
//! changes no test still misses once), never the other way. What it cannot read it does not guess: the target is then never reused.

use crate::input_hash::digest;
use std::collections::BTreeSet;

/// The files that pin a tool the tests run with, beside the CI image (which the node hash carries).
pub const PIN_FILES: [&str; 2] = ["rust-toolchain.toml", ".nvmrc"];

/// The project of `ci.yml`'s job table a workspace belongs to, and the workflow file of an app of its own (`None` for the shared ones).
fn project_of(workspace: &str) -> Result<(&'static str, Option<String>), String> {
    match workspace {
        "crates" => Ok(("crates", None)),
        "tools/paddock-dev" => Ok(("paddock-dev", None)),
        w => match w.strip_prefix("apps/") {
            Some(app) if !app.is_empty() && !app.contains('/') => Ok(("apps", Some(format!(".gitea/workflows/{app}.yml")))),
            _ => Err(format!("the workspace `{w}` has no CI job the settings could be read from")),
        },
    }
}

/// The local actions a text runs (`./.gitea/actions/<name>`), by name.
fn actions_in(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for part in text.split("./.gitea/actions/").skip(1) {
        let name: String = part
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            .collect();
        if !name.is_empty() {
            out.insert(name);
        }
    }
    out
}

/// The digest of the CI settings of `workspace`: `files` are the tracked files, `text` reads one.
pub fn digest_of(workspace: &str, files: &[String], text: &dyn Fn(&str) -> Option<String>) -> Result<String, String> {
    let (project, own_workflow) = project_of(workspace)?;
    let ci = text(".gitea/workflows/ci.yml").ok_or("`.gitea/workflows/ci.yml` cannot be read")?;
    let workflow = crate::plan_gitea::workflow_jobs(&ci).ok_or("`ci.yml` cannot be split into jobs (anchors or an unknown shape)")?;
    // The header too: the workflow's own `env:` reaches every job's steps (review of `bbab25824e`, P1-1), and its `on:` and `concurrency:` decide
    // which runs there are.
    let mut parts: Vec<String> = vec!["paddock-ci-settings".into(), project.into(), format!("header\n{}", workflow.header)];
    let mut scanned: Vec<String> = Vec::new();
    let mut found = false;
    for (name, body) in &workflow.jobs {
        let runs_for = crate::plan_gitea::CI_JOBS
            .iter()
            .any(|(job, projects)| job == name && *job != "plan" && projects.contains(&project));
        if runs_for {
            found = true;
            parts.push(format!("job {name}\n{body}"));
            scanned.push(body.clone());
        }
    }
    if !found {
        return Err(format!("`ci.yml` has no job that runs for `{project}`"));
    }
    if let Some(f) = &own_workflow {
        // A tracked settings file that cannot be read is an error, never a setting left out of the key (review P3-9).
        let t = text(f).ok_or_else(|| format!("`{f}` cannot be read"))?;
        parts.push(format!("workflow {f}\n{t}"));
        scanned.push(t);
    }
    // The actions the jobs run, and the ones those run: every file of each action folder.
    let mut actions: BTreeSet<String> = scanned.iter().flat_map(|t| actions_in(t)).collect();
    let mut done: BTreeSet<String> = BTreeSet::new();
    while let Some(name) = actions.iter().find(|a| !done.contains(*a)).cloned() {
        done.insert(name.clone());
        let prefix = format!(".gitea/actions/{name}/");
        let mut any = false;
        for f in files.iter().filter(|f| f.starts_with(&prefix)) {
            any = true;
            let t = text(f).ok_or_else(|| format!("`{f}` cannot be read"))?;
            actions.extend(actions_in(&t));
            parts.push(format!("action {f}\n{t}"));
        }
        if !any {
            return Err(format!("the action `{name}` a job runs has no files"));
        }
    }
    for f in files.iter().filter(|f| f.starts_with("conformance/ci/")) {
        parts.push(format!("kit {f}\n{}", text(f).ok_or_else(|| format!("`{f}` cannot be read"))?));
    }
    for f in PIN_FILES {
        parts.push(format!("pin {f}\n{}", text(f).ok_or_else(|| format!("`{f}` cannot be read"))?));
    }
    Ok(digest(&parts))
}
