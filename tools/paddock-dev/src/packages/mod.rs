//! `./dev packages publish` (ADR 0123 §6, decision 81a; ADR 0022 row 40): publishes the shared crates to the Gitea cargo registry `decryp7`,
//! then makes the Gitea release. It publishes no npm package any more (roadmap 1706).
//!
//! - `./dev packages publish` is the dry run: it lists every crate with what a tag would publish; it uploads nothing.
//! - `--offline` is the dry run without asking the registry which versions it already has; `--publish` runs only in CI on a `v*` tag
//!   (publish.yml, rule 9), and it refuses elsewhere. It holds the registry credentials, so it builds nothing: the crates go up without cargo's
//!   verify build, which publish.yml's gates job runs.
//! - `--versions` only checks that no crate changed under a published version; tag.yml runs it before a `v*` tag is made, and the gates job at the
//!   tag. It stops when the registry gives no answer: not measured is not fine (ER-33).
//!
//! The version of a tag is `version` under `[workspace.metadata.paddock]` in crates/Cargo.toml ([`rules::shared_version`]).
//!
//! Held back, never published: crates still marked as scaffolds (`[package.metadata.paddock] scaffold = true`), crates with
//! `publish = false`, and versions the registry already has (a crate bumps its own version only when it changes, ADR 0006).
//!
//! Auth (publish only): `CARGO_REGISTRIES_DECRYP7_TOKEN`, else `PACKAGE_AUTH` (base64 of user:password, basic auth; CI builds it from the
//! `DOCKER_*` secrets), else `PACKAGE_TOKEN`. `GITEA_TOKEN` creates the release. Secrets are [`paddock_secrets::Secret`]s, go into the child's
//! environment or a curl config on standard input, and are masked in all output. Every crate a run publishes is then linked to the `paddock`
//! repository in Gitea; a failed link is a warning, never a failed release. The dry run prints "would link".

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
use rules::{CrateInfo, LINK_REPO};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// `./dev packages`.
#[derive(Subcommand)]
pub enum PackagesCommand {
    /// Publish the shared crates, then create the release of the tag; a dry run unless `--publish` is given (CI on a `v*` tag only).
    Publish(PublishArgs),
}

/// Arguments of `./dev packages publish`.
#[derive(Args)]
pub struct PublishArgs {
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
    /// `--publish`, `--offline` or `--versions`; anything else is refused.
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

/// One run: the checks, the listing, the plan and, with `--publish`, the uploads, the links and the release.
pub fn run(
    opts: &rules::Options,
    root: &Path,
    vars: &dyn Vars,
    procs: &mut dyn Procs,
    net: &mut dyn Net,
    out: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let crates_dir = root.join("crates");
    // The lock file is current (publishing cannot pass --locked): cargo metadata fails when it would have to change it.
    if opts.publish {
        procs.capture("cargo", &["metadata", "--format-version", "1", "--locked"], &crates_dir)?;
    }
    let (metadata, crate_list) = workspace(procs, root)?;
    let mut warn = |l: &str| eprintln!("{l}");
    if opts.versions {
        let published = net::registry_versions(net, &crate_list, true, &mut warn)?;
        let rows = rules::plan_rows(&crate_list, Some(&published));
        if let Some(text) = rules::unbumped_text(io::unbumped_crates(procs, root, &rows)?.as_deref()) {
            return Err(format!(
                "{text}\nIf a tag started this run, it can't be used again: raise the versions and request a new one"
            ));
        }
        out(&format!("no crate of {} changed under a published version", rows.len()));
        return Ok(());
    }
    let version = rules::shared_version(&metadata)?;
    let names: Vec<String> = crate_list.iter().map(|c| c.name.clone()).collect();
    let coverage = crate_coverage(&coverage_lines(root)?, &names);
    let mut problems = rules::crate_problems(&crate_list);
    problems.extend(coverage.gaps.iter().map(|g| {
        format!(
            "{} is not linted and tested with every feature by a gated command in crates/ (./dev gates model)",
            g.member
        )
    }));
    if opts.publish {
        problems.extend(rules::tag_problems(vars, &version));
    }
    if !problems.is_empty() {
        return Err(format!("refusing to continue:\n  {}", problems.join("\n  ")));
    }

    for c in crate_list.iter().filter(|c| c.publish.as_ref().is_some_and(|p| !p.is_empty())) {
        io::list_crate(procs, c, &crates_dir, out)?;
    }

    let published = if opts.offline {
        None
    } else {
        Some(net::registry_versions(net, &crate_list, opts.publish, &mut warn)?)
    };
    let rows = rules::plan_rows(&crate_list, published.as_ref());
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
        && published.is_some()
        && let Some(text) = rules::unbumped_text(io::unbumped_crates(procs, root, &rows)?.as_deref())
    {
        out(&format!("\n::warning::{}", text.replace('\n', " ")));
    }

    let todo: Vec<rules::Row> = rows.iter().filter(|r| r.action == "publish").cloned().collect();
    if !opts.publish {
        for r in &todo {
            out(&format!("would link crate {} to {LINK_REPO}", r.name));
        }
        out(&format!(
            "\ndry run: a tag v{version} would publish {} of {}; nothing was uploaded",
            todo.len(),
            rows.len()
        ));
        return Ok(());
    }
    if !todo.is_empty() {
        let token =
            rules::cargo_token(vars).ok_or("no cargo registry token (CARGO_REGISTRIES_DECRYP7_TOKEN, PACKAGE_AUTH or PACKAGE_TOKEN)")?;
        // `crate_list` is in publish order, and each row was made from one of its crates.
        for c in crate_list.iter().filter(|c| todo.iter().any(|r| r.name == c.name)) {
            io::publish_crate(procs, c, &token, &crates_dir, out)?;
        }
    }
    net::link_packages(net, &todo, vars, out, &mut warn);
    net::create_release(net, &version, &todo, vars, out)
}
