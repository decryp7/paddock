// ci-runs-reader: ci guard-record: the command over the runs client, moved from ci_runs/mod.rs
use crate::ci_runs::client::Client;
use crate::ci_runs::{SERVER, dispatch, dispatch_guards, token};
use crate::cmd::{Flow, Io};
use crate::wait::CurlHttp;
use paddock_cli::{CliError, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 520;

/// Records a dispatch guard's first green use (failed-first, green-main) in docs/ci-dispatch-guards.toml, which switches it from
/// report-only to blocking (ER-41). Refuses a run that is not a green train run dispatched through `ci dispatch`.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The guard: `failed-first`, `green-main` or `red-nightly`.
    #[arg(long)]
    guard: String,
    /// The run of its first green use: a finished, green run of a train dispatched through `./dev ci dispatch` (its title carries the
    /// dispatch token) after the guard measured and let it go.
    #[arg(long)]
    run: u64,
    /// The repository.
    #[arg(long, default_value = crate::ci_server::REPO)]
    repo: String,
    /// The Gitea server.
    #[arg(long, default_value = SERVER)]
    server: String,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(execute(&args))
}

/// `ci guard-record`: records a dispatch guard's first green use in `docs/ci-dispatch-guards.toml` (of the current repository), which
/// switches it from report-only to blocking in the one step (ER-41). Refuses a run that is not finished and green, not a landing's, or not
/// dispatched through `./dev ci dispatch`, and a guard already recorded.
fn execute(a: &Args) -> Result<Report, CliError> {
    let guard = dispatch_guards::Guard::parse(&a.guard)
        .ok_or_else(|| CliError::usage(format!("unknown guard {:?}", a.guard)).with_hint("Use failed-first, green-main or red-nightly."))?;
    let root = std::env::current_dir().map_err(|e| CliError::failure(format!("The current folder cannot be read: {e}.")))?;
    let file = root.join(crate::registers::DISPATCH_GUARDS);
    let text = std::fs::read_to_string(&file)
        .map_err(|e| CliError::failure(format!("{} cannot be read: {e}.", file.display())).with_hint("Run it from the repository root."))?;
    let updated = dispatch_guards::with_first_green(&text, guard, a.run).map_err(CliError::failure)?;
    let token = token()?;
    let mut http = CurlHttp;
    let mut client = Client::new(&mut http, &a.server, &a.repo, &token);
    let run = client
        .run(a.run)
        .map_err(CliError::failure)?
        .ok_or_else(|| CliError::failure(format!("the server has no run {}.", a.run)))?;
    if let Some(why) = refusal(&run) {
        return Err(
            CliError::failure(format!("run {} cannot be recorded for {}: {why}.", a.run, guard.name()))
                .with_hint("Record a green landing run that `./dev ci dispatch` sent after this guard measured and let it go."),
        );
    }
    std::fs::write(&file, updated).map_err(|e| CliError::failure(format!("{} cannot be written: {e}.", file.display())))?;
    Ok(Report::new(
        serde_json::json!({"guard": guard.name(), "run": a.run}),
        format!(
            "recorded {} at run {} in {}: the guard now refuses (ER-41). Commit the file.",
            guard.name(),
            a.run,
            crate::registers::DISPATCH_GUARDS
        ),
    ))
}

/// Why a run cannot be recorded as a guard's first green use, `None` when it can: finished and green, a landing (its role,
/// [`crate::ci_runs::role`]) and dispatched through `./dev ci dispatch` (its title carries the token).
fn refusal(run: &crate::ci_runs::client::RunInfo) -> Option<String> {
    if !run.finished() || run.conclusion != "success" {
        Some(format!("it is {} {}, not finished and green", run.status, run.conclusion))
    } else if crate::ci_runs::role::of_run(run) != crate::ci_runs::role::Role::Landing {
        Some(format!("it ran on {}, not as a landing", run.git_ref()))
    } else if dispatch::DispatchTag::of_title(&run.title).is_none() {
        Some("its title carries no dispatch token: it was not dispatched through `./dev ci dispatch`".into())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(path: &str, title: &str, conclusion: &str) -> crate::ci_runs::client::RunInfo {
        crate::ci_runs::client::RunInfo {
            id: 1,
            path: path.into(),
            event: "workflow_dispatch".into(),
            status: "completed".into(),
            conclusion: conclusion.into(),
            head_sha: "h".into(),
            head_branch: String::new(),
            created_at: String::new(),
            run_attempt: 1,
            title: title.into(),
        }
    }

    #[test]
    fn a_green_landing_run_is_recorded_and_the_same_run_without_the_landing_token_or_green_is_not() {
        let at = "ci.yml@refs/heads/ci/landing-run-role";
        assert_eq!(refusal(&run(at, "ci [dispatch 0123456789abcdef.full.landing]", "success")), None);
        let plain = refusal(&run(at, "ci [dispatch 0123456789abcdef.full]", "success")).unwrap();
        assert!(plain.contains("not as a landing"), "{plain}");
        assert!(
            refusal(&run(at, "ci [dispatch 0123456789abcdef.full.landing]", "failure"))
                .unwrap()
                .contains("not finished and green")
        );
        // A train still counts until the train code is deleted, but a run with no token was not dispatched by the tool.
        assert!(
            refusal(&run("ci.yml@refs/heads/train/x", "a commit subject", "success"))
                .unwrap()
                .contains("no dispatch token")
        );
    }
}
