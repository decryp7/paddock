// ci-runs-reader: ci verdict: the command over the runs client, moved from ci_runs/mod.rs
use crate::ci_runs::client::Client;
use crate::ci_runs::{SERVER, green, token, verdict};
use crate::cmd::{Flow, Io};
use crate::wait::CurlHttp;
use paddock_cli::{CliError, Exit, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 380;

/// Is there a full green run of a workflow on a commit? The one reader of the runs for that verdict (the tag workflow asks
/// it). A run counts if it is a push to main or its plan job logged `plan mode: full=true`; the newest full run decides.
/// Exit 0 full green (with `--landing` also green with fix items: FLAKY tests in untouched code), 5 red, only partial runs, or
/// fix items without `--landing` (a tag needs a run without them), 6 not measured (never a pass).
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The workflow file whose runs are read (`ci.yml`, `debrief.yml`).
    #[arg(long)]
    workflow: String,
    /// The full 40-hex commit id.
    #[arg(long)]
    sha: String,
    /// The repository.
    #[arg(long, default_value = crate::ci_server::REPO)]
    repo: String,
    /// The Gitea server.
    #[arg(long, default_value = SERVER)]
    server: String,
    /// The answer is for a tag: only a run that tested every package on every OS counts, never an OS-scoped one (ER-15).
    #[arg(long, conflicts_with = "landing")]
    tag: bool,
    /// The app the tag releases: the deciding run must have planned it (it was active, or the run planned every app); a run whose
    /// declared scope lists it as inactive (docs/ci-active-apps.toml) is not its full green run (ER-15).
    #[arg(long)]
    app: Option<String>,
    /// The answer is for a landing: a run that ran exactly its own diff's selection counts, and green with fix items (FLAKY
    /// tests in untouched code, each a fix item) is landable (exit 0). Never for a tag.
    #[arg(long)]
    landing: bool,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(execute(&args))
}

/// `ci verdict`: is there a full green run of the workflow on the commit (exit 0), a red or only partial one (5), or is it not
/// measured (6; also without a token)? The token is read from `GITEA_TOKEN`.
fn execute(a: &Args) -> Result<Report, CliError> {
    if a.sha.len() != 40 || !a.sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(CliError::usage(format!("--sha {:?} is not a full 40-hex commit id.", a.sha))
            .with_hint("Pass the whole sha (`git rev-parse HEAD`)."));
    }
    let root = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let v = match token() {
        Err(_) => verdict::Verdict::NotMeasured("GITEA_TOKEN is not set, so the runs cannot be read".into()),
        Ok(token) => {
            let mut http = CurlHttp;
            let mut client = Client::new(&mut http, &a.server, &a.repo, &token);
            let v = if a.tag {
                verdict::verdict_tag(&mut client, &a.workflow, &a.sha)
            } else if a.landing {
                verdict::verdict_landing_at(&mut client, &a.workflow, &a.sha, &root)
            } else {
                verdict::verdict(&mut client, &a.workflow, &a.sha)
            };
            match &a.app {
                Some(app) => verdict::for_app(&mut client, v, app),
                None => v,
            }
        }
    };
    let r = verdict::report_for(&v, &a.workflow, &a.sha, &crate::subject::GitRepo(&root), a.landing);
    if r.exit != Exit::Ok {
        eprintln!("::error::ci verdict: {}", r.text);
    } else if matches!(v, verdict::Verdict::GreenWithFixItems { .. }) {
        eprintln!("::notice::ci verdict: {}", r.text);
    }
    let mut lines = green::take_notices();
    lines.push(r.text.clone());
    green::write_summary(
        &format!("ci verdict: {} on {}", a.workflow, a.sha.get(..10).unwrap_or(&a.sha)),
        &lines,
    );
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> (i32, String, String) {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = crate::run(&args, &mut out, &mut err);
        (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
    }

    #[test]
    fn verdict_needs_a_workflow_and_a_whole_sha_and_never_passes_without_a_token() {
        let (code, _, err) = run(&["ci", "verdict"]);
        assert_eq!(code, Exit::Usage.code(), "{err}");
        let (code, _, err) = run(&["ci", "verdict", "--workflow", "ci.yml", "--sha", "abc1234"]);
        assert_eq!(code, Exit::Usage.code(), "{err}");
        assert!(err.contains("40-hex"), "{err}");
        let (code, out, _) = run(&["ci", "verdict", "--help"]);
        assert_eq!(code, 0);
        for flag in ["--workflow", "--sha", "--repo", "--server"] {
            assert!(out.contains(flag), "{flag} missing in {out}");
        }
    }
}
