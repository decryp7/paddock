use crate::cmd::{Flow, Io};
use paddock_cli::{CliError, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 440;

/// The scope line of an app's own workflow (`plan scope: {json}`, ADR 0113): what the run did and what a push to main does, which
/// `ci verdict` compares. ci.yml's plan prints its own (`dev plan --ci`).
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The workflow file whose plan job declares the scope (`debrief.yml`, `dyno-release.yml`).
    #[arg(long)]
    workflow: String,
    /// The app the workflow gates.
    #[arg(long)]
    app: String,
    /// Whether the run has the workflow's full scope (`true` or `false`: a tag, a push to main, a dispatch with its full input).
    #[arg(long)]
    full: String,
    /// Whether the plan ran its jobs at all (`true` or `false`; a schedule skipped for a train or an unchanged main ran none).
    #[arg(long, default_value = "true")]
    run: String,
    /// The `since_run` input of a rerun of failures (empty: not a rerun).
    #[arg(long, default_value = "")]
    since_run: String,
    /// Whether the run is OS-scoped (`true` or `false`): its Windows and macOS tests covered only the packages with OS-specific code
    /// (`hostTests`), so a tag cannot rest on it (`ci verdict --tag`).
    #[arg(long, default_value = "false")]
    os_scoped: String,
    /// The engines a full run tests, comma separated (a run that is not full tests the first only).
    #[arg(long, default_value = "chromium")]
    full_engines: String,
    /// A matrix the plan job emits, `<plan output>=<JSON list of legs>` (`e2e_shards=[{"shard":1}]`), repeatable: the line's `expected`
    /// map renders the workflow's jobs over it. A planned matrix not given leaves its job out of the map (not measured).
    #[arg(long = "legs")]
    legs: Vec<String>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(execute(&args))
}

/// `ci scope`: prints the scope line (`plan scope: {json}`) of an app's own workflow; the one reader (`ci verdict`) compares it
/// with a push to main's. A value other than `true` or `false` is a usage error, never a default (ER-33).
fn execute(a: &Args) -> Result<Report, CliError> {
    let flag = |name: &str, v: &str| match v {
        "true" => Ok(true),
        "false" => Ok(false),
        other => Err(CliError::usage(format!("--{name} {other:?} is not `true` or `false`."))
            .with_hint("Pass the workflow's own expression for it.")),
    };
    let engines: Vec<String> = a
        .full_engines
        .split(',')
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(str::to_string)
        .collect();
    if engines.is_empty() {
        return Err(CliError::usage("--full-engines names no engine.").with_hint("Pass `chromium` or `chromium,webkit`."));
    }
    let d = crate::run_scope::app_scope(
        &a.workflow,
        &a.app,
        flag("full", &a.full)?,
        flag("run", &a.run)?,
        !a.since_run.trim().is_empty(),
        flag("os-scoped", &a.os_scoped)?,
        &engines,
    );
    // The active apps (crate::active_apps): an inactive app's run names it, so its verdict never reads as the app's (`--app`).
    let root = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let expected = scope_expected(&root, &a.workflow, &a.legs)?;
    let d = d.with_expected(expected);
    let set = crate::active_apps::ActiveApps::load(&root).map_err(CliError::failure)?;
    let env = |k: &str| std::env::var(k).ok();
    let tag = env("GITHUB_REF").is_some_and(|r| r.starts_with("refs/tags/"));
    let d = if !crate::active_apps::own_full_run(&env) && !tag && !set.active.contains(&a.app) {
        d.with_inactive([a.app.clone()].into())
    } else {
        d
    };
    Ok(Report::new(serde_json::json!({ "complete": d.complete().is_ok() }), d.line()))
}

/// The planned matrices of `--legs`: output name to legs.
fn planned_legs(args: &[String]) -> Result<std::collections::BTreeMap<String, Vec<serde_json::Value>>, CliError> {
    let mut out = std::collections::BTreeMap::new();
    for a in args {
        let bad = |why: &str| {
            CliError::usage(format!("--legs {a:?} is not `<plan output>=<JSON list of legs>` ({why})."))
                .with_hint("For example `--legs e2e_shards='[{\"shard\":1}]'`.")
        };
        let (name, json) = a.split_once('=').ok_or_else(|| bad("no `=`"))?;
        let legs: Vec<serde_json::Value> = serde_json::from_str(json).map_err(|e| bad(&e.to_string()))?;
        if name.is_empty() || out.insert(name.to_string(), legs).is_some() {
            return Err(bad("an empty or repeated output name"));
        }
    }
    Ok(out)
}

/// The line's `expected` map for an app's own workflow under `root` (ADR 0123 §3): its job names over its matrices, so a reader looks a
/// failed job's leg up. A workflow that cannot be read gives an empty map and a warning (a reader reports the legs as not measured).
fn scope_expected(root: &std::path::Path, workflow: &str, legs: &[String]) -> Result<crate::run_scope::ExpectedMap, CliError> {
    if workflow.contains(['/', '\\']) || workflow == ".." {
        return Err(
            CliError::usage(format!("--workflow {workflow:?} is not a workflow file name.")).with_hint("Pass `debrief.yml`, not a path.")
        );
    }
    let planned = planned_legs(legs)?;
    let path = root.join(".gitea/workflows").join(workflow);
    Ok(std::fs::read_to_string(&path)
        .map_err(|e| format!("{} cannot be read ({e})", path.display()))
        .and_then(|t| crate::run_scope::app_expected(&t.replace("\r\n", "\n"), &planned))
        .unwrap_or_else(|e| {
            crate::log_text::eline(&format!(
                "::warning::dev ci scope: {e}; the scope line expects no job names, so a reader reports them as not measured"
            ));
            crate::run_scope::ExpectedMap::new()
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scope_line_of_an_app_workflow_names_its_jobs_over_the_legs_the_plan_emitted() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(".gitea/workflows");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("app.yml"),
            "jobs:\n  e2e:\n    name: end-to-end (shard ${{ matrix.shard }}/4)\n    strategy:\n      matrix:\n        include: ${{ fromJSON(needs.plan.outputs.e2e_shards) }}\n",
        )
        .unwrap();
        let legs = ["e2e_shards=[{\"shard\":2}]".to_string()];
        let map = scope_expected(root.path(), "app.yml", &legs).unwrap();
        assert_eq!(map["end-to-end (shard 2/4)"].leg["shard"], "2", "{map:?}");
        // No legs given: the job is left out. An unreadable workflow: an empty map. A path, a bad `--legs`: refused.
        assert!(scope_expected(root.path(), "app.yml", &[]).unwrap().is_empty());
        assert!(scope_expected(root.path(), "missing.yml", &[]).unwrap().is_empty());
        for bad in ["../x.yml", "a/b.yml"] {
            assert!(scope_expected(root.path(), bad, &[]).is_err(), "{bad}");
        }
        for bad in ["e2e_shards", "=[]", "e2e_shards=nope", "x=[]"] {
            let r = scope_expected(root.path(), "app.yml", &[bad.to_string()]);
            assert_eq!(r.is_err(), bad != "x=[]", "{bad}");
        }
        assert!(scope_expected(root.path(), "app.yml", &["a=[]".to_string(), "a=[]".to_string()]).is_err());
    }
}
