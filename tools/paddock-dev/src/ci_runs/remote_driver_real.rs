// ci-runs-reader: the real ports of the remote gate rows driver: git, the Actions API, the dispatch
//! The real [`Ports`](super::remote_driver::Ports) (user decision 481a): the push of the gate ref is a plain `git push` of this checkout
//! (the pre-push hook sees a `gate/*` ref as a scratch push, `push_shape::SCRATCH_PREFIXES`), the dispatch is the queue's held dispatch
//! (runner-busy guard, dispatch id, the run found by its token: ER-51), the wait is the CI-run probe, the verdicts come from the job's log.
//! Nothing here deletes a ref (decision 484).

use super::client::{Client, RunInfo};
use super::dispatch::{self, Target};
use super::gate_config::GateConfig;
use super::remote_driver::{Ports, RunEnd, WORKFLOW};
use super::remote_rows::Facts;
use crate::queue::ports::Sent;
use crate::wait::{CurlHttp, Outcome, SystemClock, wait_for};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The real ports of one checkout.
pub struct RealPorts {
    /// The checkout (the workflow files, the repository the ref is pushed from).
    pub root: PathBuf,
    /// The Gitea server.
    pub server: String,
    /// `decryp7/paddock`.
    pub repo: String,
    /// The API token (write scope for the dispatch).
    pub token: String,
    /// The longest to wait for the job (and for a busy runner).
    pub max: Duration,
}

impl RealPorts {
    fn client_run<T>(&self, f: impl FnOnce(&mut Client<'_>) -> T) -> T {
        let mut http = CurlHttp;
        let mut c = Client::new(&mut http, &self.server, &self.repo, &self.token);
        f(&mut c)
    }
}

impl Ports for RealPorts {
    fn facts(&mut self) -> Facts {
        let enabled = GateConfig::read(&self.root).map(|c| c.remote).unwrap_or(false);
        let runners = self.client_run(|c| match c.runners() {
            Ok(Some(r)) => Ok(r),
            Ok(None) => Err("the server does not list its runners".to_string()),
            Err(e) => Err(e),
        });
        let unfinished: Result<Vec<RunInfo>, String> = self.client_run(super::gate_job::unfinished);
        Facts {
            enabled,
            runners,
            unfinished,
            ref_pushed: false,
        }
    }

    fn push_ref(&mut self, gate_ref: &str, sha: &str) -> Result<(), String> {
        let mut cmd = crate::git_env::git();
        cmd.current_dir(&self.root)
            .args(["push", "--quiet", "origin", &format!("{sha}:refs/heads/{gate_ref}")]);
        let out = cmd.output().map_err(|e| format!("git push cannot start: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!(
                "git push exited {:?}: {}",
                out.status.code(),
                String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("")
            ))
        }
    }

    fn dispatch(&mut self, gate_ref: &str, sha: &str, rows_json: &str) -> Result<u64, String> {
        let held = crate::queue::real::HeldDispatch {
            target: Target {
                server: &self.server,
                repo: &self.repo,
                token: &self.token,
            },
            root: &self.root,
            git_ref: gate_ref,
            max_wait: self.max,
            find_max: dispatch::FIND_MAX,
            find_interval: dispatch::FIND_INTERVAL,
            quiet: None,
        };
        let inputs = vec![("sha".to_string(), sha.to_string()), ("rows".to_string(), rows_json.to_string())];
        let mut http = CurlHttp;
        let mut clock = dispatch::system_clock();
        match crate::queue::real::dispatch_held(&mut http, &held, WORKFLOW, &inputs, &mut clock, None, &mut std::io::stderr())? {
            Sent::Yes { run } => Ok(run),
            Sent::Busy(why) => Err(format!("the runner is busy: {why}")),
            Sent::Refused { why, .. } => Err(why),
            Sent::Lost(why) => Err(why),
        }
    }

    fn wait(&mut self, run: u64) -> Result<RunEnd, String> {
        let mut http = CurlHttp;
        let mut probe = crate::wait::CiRunProbe::new(&mut http, &self.server, &self.repo, run, self.token.clone());
        let mut clock = SystemClock::new();
        match wait_for(&mut probe, &mut clock, self.max, Duration::from_secs(15), &mut std::io::stderr()) {
            Outcome::Done { .. } | Outcome::Failed { .. } => Ok(RunEnd::Finished),
            Outcome::TimedOut { .. } => Ok(RunEnd::TimedOut),
            Outcome::Broken { error, .. } => Err(error),
        }
    }

    fn job_log(&mut self, run: u64) -> Result<Option<String>, String> {
        self.client_run(|c| {
            let Some(jobs) = c.timed_jobs(run)? else { return Ok(None) };
            let Some(job) = jobs.first() else { return Ok(None) };
            c.log(job.id)
        })
    }
}

/// The `gate/*` refs of origin that this checkout can age (read with `git ls-remote`, then the commit time of each tip when the object is
/// here), for [`super::remote_driver::stale_refs`]. A read that fails is an empty list with the reason: the listing is a courtesy, never
/// a gate.
pub fn gate_refs(root: &Path) -> Result<Vec<super::remote_driver::RefEntry>, String> {
    let mut ls = crate::git_env::git();
    ls.current_dir(root).args(["ls-remote", "--heads", "origin", "refs/heads/gate/*"]);
    let out = ls.output().map_err(|e| format!("git ls-remote cannot start: {e}"))?;
    if !out.status.success() {
        return Err(format!("git ls-remote exited {:?}", out.status.code()));
    }
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let mut refs = Vec::new();
    for line in text.lines() {
        let mut p = line.split_whitespace();
        let (Some(sha), Some(name)) = (p.next(), p.next()) else { continue };
        let name = name.strip_prefix("refs/heads/").unwrap_or(name).to_string();
        let epoch = crate::git::git_text(root, &["show", "-s", "--format=%ct", sha]).and_then(|t| t.trim().parse().ok());
        let landed = crate::git::git_text(root, &["merge-base", "--is-ancestor", sha, "origin/main"]).is_some();
        refs.push(super::remote_driver::RefEntry {
            name,
            commit_epoch: epoch,
            landed,
        });
    }
    Ok(refs)
}
