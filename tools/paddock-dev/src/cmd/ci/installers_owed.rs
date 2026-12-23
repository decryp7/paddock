// ci-runs-reader: ci installers-owed: the settled base of installers.yml and what the change since it owes
use crate::ci_runs::installers::{self, GitRepo};
use crate::ci_runs::{SERVER, find_root};
use crate::cmd::{Flow, Io};
use paddock_cli::{CliError, Report};
use serde_json::json;
use std::io::Write;

/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 542;

/// The installers a run of installers.yml owes (decision 930 of 2026-12-23): finds the base (the settled commit of main nearest to `HEAD`,
/// [`installers::base`]), plans `base..HEAD` with the planner `plan --ci` uses, and writes `any_bundle`, `bundle_legs` and one line
/// `installers scope: {...}` (for people; nothing decides on it) to `GITHUB_OUTPUT` and the log. No base, or runs that cannot be read: every
/// wanted app is due. The runs are read with `PLAN_TOKEN` or `GITEA_TOKEN`.
#[derive(clap::Args)]
pub(crate) struct Args {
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

fn execute(a: &Args) -> Result<Report, CliError> {
    let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("The current folder cannot be read: {e}.")))?;
    let root = find_root(&cwd).unwrap_or(cwd);
    let log = |l: &str| crate::log_text::eline(l);
    let token = std::env::var("PLAN_TOKEN")
        .ok()
        .filter(|t| !t.is_empty())
        .or_else(|| std::env::var("GITEA_TOKEN").ok().filter(|t| !t.is_empty()));
    let runs = match token {
        None => Err("neither PLAN_TOKEN nor GITEA_TOKEN is set".to_string()),
        Some(token) => {
            let mut http = crate::wait::CurlHttp;
            installers::read(&mut crate::ci_runs::client::Client::new(&mut http, &a.server, &a.repo, &token))
        }
    };
    let mut repo = GitRepo { root: &root };
    let base = match &runs {
        Ok(runs) => installers::base(runs, "HEAD", &mut repo).map(|b| b.map(|r| (r.sha.clone(), r.id))),
        Err(why) => Err(why.clone()),
    };
    let base = base.unwrap_or_else(|why| {
        log(&format!(
            "::notice::installers: the settled base cannot be found ({why}); every installer is due"
        ));
        None
    });
    let owed = crate::plan_cmd::installers_owed(&root, base.as_ref().map(|(sha, _)| sha.as_str()), &log)?;
    let landings = base
        .as_ref()
        .and_then(|(sha, _)| crate::ci_runs::installers::Repo::between(&mut repo, sha, "HEAD").ok());
    let apps: serde_json::Map<String, serde_json::Value> = owed
        .due
        .iter()
        .map(|(app, d)| (app.clone(), json!({"due": d.due, "why": d.why})))
        .collect();
    let scope = json!({
        "base": base.as_ref().map(|(sha, _)| sha),
        "base_run": base.as_ref().map(|(_, id)| id),
        "landings_since_base": landings,
        "apps": apps,
    });
    let line = format!("installers scope: {scope}");
    log(&line);
    let any = !owed.legs.is_empty();
    let legs = serde_json::to_string(&owed.legs).unwrap_or_else(|_| "[]".to_string());
    if let Ok(path) = std::env::var("GITHUB_OUTPUT") {
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&path)
            .map_err(|e| CliError::failure(format!("{path} cannot be opened for appending: {e}.")))?;
        f.write_all(format!("any_bundle={any}\nbundle_legs={legs}\n").as_bytes())
            .map_err(|e| CliError::failure(format!("{path} cannot be written: {e}.")))?;
    }
    Ok(Report::new(
        json!({"any_bundle": any, "bundle_legs": owed.legs, "scope": scope}),
        line,
    ))
}
