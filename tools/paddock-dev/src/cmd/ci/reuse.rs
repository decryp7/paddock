// ci-runs-reader: ci reuse: the command over the runs client, moved from ci_runs/mod.rs
use crate::ci_runs::client::Client;
use crate::ci_runs::{append, green, reuse};
use crate::cmd::{Flow, Io};
use crate::wait::CurlHttp;
use paddock_cli::{CliError, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 460;

/// Whether a push to main ends early because a full green run of the workflow, with no FLAKY test, already tested this exact
/// commit (`reuse=true|false` and `run=<id>` to GITHUB_OUTPUT; ER-49). Fails open: anything unreadable lets the run proceed.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The workflow file being decided (`ci.yml`, `debrief.yml`).
    #[arg(long)]
    workflow: String,
    /// The commit (default: GITHUB_SHA), the whole 40-hex id.
    #[arg(long)]
    sha: Option<String>,
    /// The asking run, left out of the runs read (default: GITHUB_RUN_ID).
    #[arg(long)]
    run_id: Option<u64>,
    /// The repository (default: GITHUB_REPOSITORY, then decryp7/paddock).
    #[arg(long)]
    repo: Option<String>,
    /// The Gitea server (default: GITHUB_SERVER_URL, then the family's).
    #[arg(long)]
    server: Option<String>,
    /// Main's tip before this push, the commit the push moved it from (default: the push event's `before`, from GITHUB_EVENT_PATH).
    #[arg(long)]
    before: Option<String>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(execute(&args))
}

/// The run that asks; `None` outside a run. A number that can't be read isn't "outside": which run is this one's own isn't known then.
fn this_run(given: Option<u64>, set: Option<String>) -> Result<Option<u64>, String> {
    match (given, set) {
        (Some(id), _) => Ok(Some(id)),
        (None, None) => Ok(None),
        (None, Some(text)) => text
            .parse()
            .map(Some)
            .map_err(|e| format!("GITHUB_RUN_ID is {text:?}, no run number ({e}), so which run is this one is not known")),
    }
}

/// `ci reuse`: `reuse=true|false` and `run=<id>` to `GITHUB_OUTPUT` (standard output without it), one annotation, a summary line.
/// Exit 0 whatever the API says: it fails open to running the commit (ER-49 skips only on proof).
fn execute(a: &Args) -> Result<Report, CliError> {
    let env = |k: &str| crate::process_env::var(k).filter(|v| !v.is_empty());
    let sha = a.sha.clone().or_else(|| env("GITHUB_SHA")).unwrap_or_default();
    if sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(CliError::usage(format!("the commit {sha:?} is not a full 40-hex id."))
            .with_hint("Pass --sha, or run it in a CI job (GITHUB_SHA)."));
    }
    let server = crate::ci_server::resolve(a.server.clone(), &env).map_err(CliError::failure)?;
    let repo = a
        .repo
        .clone()
        .or_else(|| env("GITHUB_REPOSITORY"))
        .unwrap_or_else(|| crate::ci_server::REPO.into());
    let current = this_run(a.run_id, env("GITHUB_RUN_ID"));
    let token = env("PLAN_TOKEN").or_else(|| env("GITEA_TOKEN")).unwrap_or_default();
    let d = match current {
        Err(why) => reuse::Reuse::Run(why),
        Ok(_) if token.is_empty() => reuse::Reuse::Run("no token to read the Actions runs (PLAN_TOKEN, GITEA_TOKEN)".into()),
        Ok(current) => {
            let mut http = CurlHttp;
            let mut client = Client::new(&mut http, &server, &repo, &token);
            let before = a.before.clone().or_else(|| green::push_before(&env));
            reuse::decide(&mut client, &a.workflow, &sha, current, before.as_deref())
        }
    };
    let run = if let reuse::Reuse::Skip { run, .. } = &d {
        run.to_string()
    } else {
        String::new()
    };
    let answer = format!("reuse={}\nrun={run}", d.skip());
    let mut text = vec![d.annotation(&a.workflow, &sha)];
    match env("GITHUB_OUTPUT") {
        Some(path) => append(&path, &format!("{answer}\n"))?,
        None => text.push(answer),
    }
    if let Some(path) = env("GITHUB_STEP_SUMMARY") {
        append(&path, &d.summary(&a.workflow))?;
    }
    Ok(Report::new(serde_json::json!({ "reuse": d.skip(), "run": run }), text.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::this_run;

    #[test]
    fn a_run_id_that_is_no_number_is_not_no_run() {
        assert_eq!(this_run(Some(7), Some("x".into())), Ok(Some(7)));
        assert_eq!(this_run(None, Some("8".into())), Ok(Some(8)));
        assert_eq!(this_run(None, None), Ok(None));
        let why = this_run(None, Some("8x".into())).unwrap_err();
        assert!(why.contains("GITHUB_RUN_ID") && why.contains("8x"), "{why}");
    }
}
