//! `./dev packages publish` (ADR 0123 §6, decision 81a; ADR 0022 row 40): publishes every Paddock package, the crates to the Gitea cargo
//! registry `decryp7`, the npm packages (`@decryp7/paddock-ui` with all its entry points, `@decryp7/paddock-e2e`) to the Gitea npm registry,
//! then the Gitea release. It is the port of `scripts/publish.mjs`, which it replaces: the same decisions, messages and error paths, and
//! `jobs::crate_coverage` of `paddock-ci-config` instead of the script's own reading of the CI model.
//!
//! - `./dev packages publish` is the dry run: it builds the npm packages and lists every crate, npm package and entry point with what a
//!   tag would publish; it uploads nothing.
//! - `--skip-build` is the dry run on the existing `ui/dist` (CI, after its build steps); `--offline` the dry run without asking the
//!   registries which versions they already have; `--publish` only in CI on a `v*` tag (publish.yml, rule 9), and it refuses elsewhere.
//!   It holds the registry credentials, so it builds nothing and runs no package's scripts. It uploads the npm packages as the packed files
//!   publish.yml's gates job made (`--pack`), after it has checked what is in them ([`io::unpack_npm`]), and crates without cargo's verify build,
//!   which that job runs.
//! - `--pack` is the dry run that leaves those files, `ui/dist/packed/<folder>.tgz`.
//! - `--versions` only checks that no crate changed under a published version, as `--pack` does too; tag.yml runs it before a `v*` tag is made.
//!   Both stop when a registry gives no answer: not measured is not fine (ER-33).
//!
//! Held back, never published: crates and npm packages still marked as scaffolds (`[package.metadata.paddock] scaffold = true`,
//! `"paddock": { "scaffold": true }`), crates with `publish = false`, and versions the registry already has (a crate bumps its own version
//! only when it changes, ADR 0006). The npm packages carry the tag's version (lockstep with `@decryp7/paddock-ui`).
//!
//! Auth (publish only): `CARGO_REGISTRIES_DECRYP7_TOKEN`, else `PACKAGE_AUTH` (base64 of user:password, basic auth; CI builds it from the
//! `DOCKER_*` secrets), else `PACKAGE_TOKEN`. `GITEA_TOKEN` creates the release. Secrets are [`paddock_secrets::Secret`]s, go into throw-away
//! files, the child's environment or a curl config on standard input, and are masked in all output. Every package a run publishes is then
//! linked to the `paddock` repository in Gitea; a failed link is a warning, never a failed release. The dry run prints "would link".

pub mod io;
pub mod net;
pub mod rules;

use crate::ci_run::contract;
use crate::gates::ci::{self, Level, Status};
use crate::gates::edge;
use crate::repo_root::repo_root;
use clap::{Args, Subcommand};
use io::Procs;
use net::Net;
use paddock_ci_config::jobs::{Coverage, CoverageLine, crate_coverage};
use paddock_cli::{CliError, Report};
use paddock_env::{ProcessVars, Vars};
use rules::{CrateInfo, LEAD_PACKAGE, LINK_REPO};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// `./dev packages`.
#[derive(Subcommand)]
pub enum PackagesCommand {
    /// Publish the crates and npm packages, then create the release of the tag; a dry run unless `--publish` is given (CI on a `v*` tag only).
    Publish(PublishArgs),
}

/// Arguments of `./dev packages publish`.
#[derive(Args)]
pub struct PublishArgs {
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
    /// `--publish`, `--skip-build`, `--offline`, `--pack` or `--versions` (the script's own flags; anything else is refused, as the script did).
    #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
    flags: Vec<String>,
}

/// Runs `./dev packages <command>`.
pub fn command(c: PackagesCommand) -> Result<Report, CliError> {
    match c {
        PackagesCommand::Publish(a) => {
            let root = repo_root(a.root.as_deref())?;
            let opts = rules::parse_args(&a.flags).map_err(CliError::usage)?;
            let mut out = |l: &str| crate::log_text::oline(l);
            run(&opts, &root, &ProcessVars, &mut io::RealProcs, &mut net::CurlNet, &mut out)
                .map_err(|e| CliError::failure(format!("publish: {e}")))?;
            Ok(Report::new(json!({"publish": opts.publish}), String::new()))
        }
    }
}

/// The CI model's commands as the crate-coverage query reads them. A line that splices its workspace's build flags from the contract
/// (`ci nextest-args`, [`contract::NEXTEST_ARGS_SPLICE`]) is read with those flags in place (`--all-features` in `crates`), as it runs.
pub fn coverage_lines(root: &Path) -> Result<Vec<CoverageLine>, String> {
    let src = edge::load_sources(root)?;
    let model = ci::build(&src);
    model
        .lines
        .iter()
        .map(|l| {
            // Only a concrete workspace folder: the root (`""`) and a folder the model could not resolve keep their text.
            let text = match l.cwd.as_deref() {
                Some(ws) if !ws.is_empty() && !ws.contains('$') => contract::expand_nextest_args(root, ws, &l.text)?,
                _ => l.text.clone(),
            };
            Ok(CoverageLine {
                job: l.job.clone(),
                os: l.os.clone(),
                cwd: l.cwd.clone(),
                app: l.app.clone(),
                branch_gated: l.levels.get(&Level::Branch) == Some(&Status::Gated),
                text,
            })
        })
        .collect()
}

/// The workspace's crates (`cargo metadata --no-deps` of `crates/`), in publish order.
pub fn workspace(procs: &mut dyn Procs, root: &Path) -> Result<(Value, Vec<CrateInfo>), String> {
    let text = procs.capture("cargo", &["metadata", "--format-version", "1", "--no-deps"], &root.join("crates"))?;
    let metadata: Value = serde_json::from_str(&text).map_err(|e| format!("cargo metadata gave no JSON: {e}"))?;
    let list = rules::publish_order(&rules::workspace_crates(&metadata))?;
    Ok((metadata, list))
}

/// `./dev gates crate-coverage`: the members no gated clippy or nextest command with `--all-features` covers (C37's member-tested half).
pub fn coverage_command(root: Option<&Path>) -> Result<Report, CliError> {
    let root = repo_root(root)?;
    let (_, list) = workspace(&mut io::RealProcs, &root).map_err(CliError::failure)?;
    let names: Vec<String> = list.iter().map(|c| c.name.clone()).collect();
    let coverage = crate_coverage(&coverage_lines(&root).map_err(CliError::failure)?, &names);
    Ok(Report::new(coverage_json(&coverage), coverage_text(&coverage)))
}

fn gap_json(g: &paddock_ci_config::jobs::Gap) -> Value {
    json!({"member": g.member, "noClippy": g.no_clippy, "noNextest": g.no_nextest})
}

/// The query's answer as JSON: `{"gaps": [...], "byOs": {"<os>": [...]}}`.
pub fn coverage_json(c: &Coverage) -> Value {
    let by_os: serde_json::Map<String, Value> = c
        .by_os
        .iter()
        .map(|(os, g)| (os.clone(), g.iter().map(gap_json).collect()))
        .collect();
    json!({"gaps": c.gaps.iter().map(gap_json).collect::<Vec<_>>(), "byOs": by_os})
}

fn coverage_text(c: &Coverage) -> String {
    if c.gaps.is_empty() {
        return "every workspace member is linted and tested with every feature by a gated command in crates/".into();
    }
    c.gaps
        .iter()
        .map(|g| format!("{}: {}", g.member, gap_what(g)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn gap_what(g: &paddock_ci_config::jobs::Gap) -> &'static str {
    match (g.no_clippy, g.no_nextest) {
        (true, true) => "no gated clippy and no gated nextest with --all-features",
        (true, false) => "no gated clippy with --all-features",
        _ => "no gated nextest with --all-features",
    }
}

/// One run: the checks, the builds, the listings, the plan and, with `--publish`, the uploads, the links and the release.
pub fn run(
    opts: &rules::Options,
    root: &Path,
    vars: &dyn Vars,
    procs: &mut dyn Procs,
    net: &mut dyn Net,
    out: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let crates_dir = root.join("crates");
    let ui = root.join("ui");
    // The lock file is current (publishing cannot pass --locked): cargo metadata fails when it would have to change it.
    if opts.publish {
        procs.capture("cargo", &["metadata", "--format-version", "1", "--locked"], &crates_dir)?;
    }
    let (_, crate_list) = workspace(procs, root)?;
    let mut warn = |l: &str| eprintln!("{l}");
    if opts.versions || opts.pack {
        let published = net::registry_versions(net, &crate_list, &[], true, &mut warn)?;
        let rows = rules::plan_rows(&crate_list, &[], Some(&published));
        if let Some(text) = rules::unbumped_text(io::unbumped_crates(procs, root, &rows)?.as_deref()) {
            let burnt = "\nIf a tag started this run, it can't be used again: raise the versions and request a new one";
            return Err(format!("{text}{}", if opts.pack { burnt } else { "" }));
        }
        out(&format!("no crate of {} changed under a published version", rows.len()));
        if opts.versions {
            return Ok(());
        }
    }
    let packages = io::npm_packages(&ui.join("projects"), &ui.join("dist"))?;
    let lead = packages.iter().find(|p| p.name == LEAD_PACKAGE).cloned();
    let names: Vec<String> = crate_list.iter().map(|c| c.name.clone()).collect();
    let coverage = crate_coverage(&coverage_lines(root)?, &names);
    let mut problems = rules::crate_problems(&crate_list);
    problems.extend(rules::lockstep_problems(&packages));
    problems.extend(rules::shell_version_problems(&crate_list, &packages));
    problems.extend(coverage.gaps.iter().map(|g| {
        format!(
            "{} is not linted and tested with every feature by a gated command in crates/ (./dev gates model)",
            g.member
        )
    }));
    if opts.publish {
        problems.extend(rules::tag_problems(vars, lead.as_ref().map_or("", |l| l.version.as_str())));
    }
    if !problems.is_empty() {
        return Err(format!("refusing to continue:\n  {}", problems.join("\n  ")));
    }

    let entries = io::entry_points(&ui.join("projects/paddock-ui"))?;
    // A publishing run takes the packed files; the dry run that made them checked what the built package exports.
    if !opts.publish {
        io::prepare_npm(procs, root, !opts.skip_build)?;
        let dist_text = std::fs::read_to_string(ui.join("dist/paddock-ui/package.json"))
            .map_err(|e| format!("cannot read the built package.json: {e}"))?;
        let dist_pkg: Value = serde_json::from_str(&dist_text).map_err(|e| format!("the built package.json: {e}"))?;
        let missing = rules::missing_exports(&entries, &dist_pkg);
        if !missing.is_empty() {
            return Err(format!("the built {LEAD_PACKAGE} does not export: {}", missing.join(", ")));
        }
    }

    for c in crate_list.iter().filter(|c| c.publish.as_ref().is_some_and(|p| !p.is_empty())) {
        io::list_crate(procs, c, &crates_dir, out)?;
    }
    for p in &packages {
        if opts.publish {
            io::unpack_npm(procs, root, p)?;
        }
        io::list_npm(procs, root, p, out)?;
        if opts.pack {
            io::pack_npm(procs, root, p)?;
        }
    }
    let points: Vec<String> = entries.iter().map(|e| format!("  {LEAD_PACKAGE}/{e}")).collect();
    out(&format!(
        "\nnpm {LEAD_PACKAGE} entry points ({}):\n  {LEAD_PACKAGE}\n{}",
        entries.len() + 1,
        points.join("\n")
    ));

    let published = if opts.offline {
        None
    } else {
        let required = opts.publish || opts.pack;
        Some(net::registry_versions(net, &crate_list, &packages, required, &mut warn)?)
    };
    let rows = rules::plan_rows(&crate_list, &packages, published.as_ref());
    out(&format!(
        "\n{}, in publish order:\n{}",
        if opts.publish {
            "Publishing"
        } else {
            "Dry run (nothing is published)"
        },
        rules::format_table(&rows)
    ));

    if !opts.publish
        && !opts.pack
        && published.is_some()
        && let Some(text) = rules::unbumped_text(io::unbumped_crates(procs, root, &rows)?.as_deref())
    {
        out(&format!("\n::warning::{}", text.replace('\n', " ")));
    }

    let version = lead.as_ref().map_or(String::new(), |l| l.version.clone());
    let todo: Vec<rules::Row> = rows.iter().filter(|r| r.action == "publish").cloned().collect();
    if !opts.publish {
        for r in &todo {
            out(&format!(
                "would link {} {} to {LINK_REPO}",
                if r.kind == "crate" { "crate" } else { "npm" },
                r.name
            ));
        }
        out(&format!(
            "\ndry run: a tag v{version} would publish {} of {}; nothing was uploaded",
            todo.len(),
            rows.len()
        ));
        return Ok(());
    }
    let token = rules::cargo_token(vars);
    if todo.iter().any(|r| r.kind == "crate") && token.is_none() {
        return Err("no cargo registry token (CARGO_REGISTRIES_DECRYP7_TOKEN, PACKAGE_AUTH or PACKAGE_TOKEN)".into());
    }
    for r in todo.iter().filter(|r| r.kind == "crate") {
        if let (Some(c), Some(t)) = (crate_list.iter().find(|c| c.name == r.name), token.as_ref()) {
            io::publish_crate(procs, c, t, &crates_dir, out)?;
        }
    }
    for r in todo.iter().filter(|r| r.kind == "npm") {
        if let Some(p) = packages.iter().find(|p| p.name == r.name) {
            io::publish_npm(procs, p, vars, &ui, out)?;
        }
    }
    net::link_packages(net, &todo, vars, out, &mut warn);
    net::create_release(net, &version, &todo, vars, out)
}
