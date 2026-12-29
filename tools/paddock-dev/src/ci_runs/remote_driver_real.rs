//! The real [`Ports`](super::remote_driver::Ports) (user decision 481a): the push of the gate ref is a plain `git push` of this checkout
//! (the pre-push hook sees a `gate/*` ref as a scratch push, `push_shape::SCRATCH_PREFIXES`), the dispatch is the queue's held dispatch
//! (runner-busy guard, dispatch id, the run found by its token: ER-51), the wait is the CI-run probe, the verdicts come from the job's log.
//! Nothing here deletes a ref (decision 484).

use super::client::{Client, RunInfo};
use super::dispatch::{self, Target};
use super::gate_config::GateConfig;
use super::remote_driver::{Ports, RunEnd, WORKFLOW};
use super::remote_rows::Facts;
use crate::ci_runs::held_dispatch::Sent;
use crate::wait::StopClock;
use crate::wait::{CurlHttp, Outcome, SystemClock, wait_for};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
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

    fn new_dispatch_id(&mut self) -> String {
        dispatch::new_dispatch_id(&dispatch::RunKind::Part, false)
    }

    fn dispatch(&mut self, gate_ref: &str, sha: &str, rows_json: &str, dispatch_id: &str, stop: &AtomicBool) -> Result<Sent, String> {
        let mut begun = crate::wait::begin(self.max);
        let held = crate::ci_runs::held_dispatch::HeldDispatch {
            target: Target {
                server: &self.server,
                repo: &self.repo,
                token: &self.token,
            },
            root: &self.root,
            git_ref: gate_ref,
            until: begun.until,
        };
        let inputs = vec![
            ("sha".to_string(), sha.to_string()),
            ("rows".to_string(), rows_json.to_string()),
            (dispatch::DISPATCH_ID.to_string(), dispatch_id.to_string()),
        ];
        // The stop flag ends the busy-runner wait and the look for the run (the Cancel of the push reaches the dispatch, ER-18).
        let mut clock = StopClock::new(&mut begun.clock, stop);
        crate::ci_runs::held_dispatch::dispatch_held(&mut begun.http, &held, WORKFLOW, &inputs, &mut clock, None, &mut std::io::stderr())
    }

    fn find_run(&mut self, dispatch_id: &str) -> Result<Option<u64>, String> {
        // clock: matter — whether a dispatch that is lost already shows up after all
        let mut begun = crate::wait::begin(Duration::from_secs(20));
        let target = Target {
            server: &self.server,
            repo: &self.repo,
            token: &self.token,
        };
        let token = dispatch::Token {
            workflow: WORKFLOW.into(),
            id: dispatch_id.into(),
            doubt: None,
        };
        let found = dispatch::find_runs(
            &mut begun.http,
            &target,
            &[token],
            dispatch::Enough::All,
            &mut begun.clock,
            begun.until,
            &mut std::io::stderr(),
        );
        found?.remove(dispatch_id).transpose()
    }

    fn wait(&mut self, run: u64, stop: &AtomicBool) -> Result<RunEnd, String> {
        let mut http = CurlHttp;
        let mut probe = crate::wait::CiRunProbe::new(&mut http, &self.server, &self.repo, run, self.token.clone());
        let mut real = SystemClock::new();
        let mut clock = StopClock::new(&mut real, stop);
        let ended = wait_for(&mut probe, &mut clock, self.max, Duration::from_secs(15), &mut std::io::stderr());
        match ended {
            Outcome::Done { .. } | Outcome::Failed { .. } => Ok(RunEnd::Finished),
            Outcome::TimedOut { .. } if stop.load(Ordering::SeqCst) => Ok(RunEnd::Stopped),
            Outcome::TimedOut { .. } => Ok(RunEnd::TimedOut),
            Outcome::Broken { error, .. } => Err(error),
        }
    }

    fn cancel(&mut self, run: u64) -> Result<(), String> {
        let mut http = CurlHttp;
        super::cancel::cancel_run(&mut http, &self.server, &self.repo, &self.token, run).map(|_| ())
    }

    fn job_log(&mut self, run: u64) -> Result<Option<String>, String> {
        self.client_run(|c| {
            let Some(jobs) = c.all_jobs(run)? else { return Ok(None) };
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
        let epoch = crate::git::Git::new(root).text(&["show", "-s", "--format=%ct", sha]);
        let epoch = epoch.map_or(None, |t| t.trim().parse().ok());
        let landed = crate::git::Git::new(root).is_ancestor(sha, "origin/main")? == crate::git_ask::Ancestry::Yes;
        refs.push(super::remote_driver::RefEntry {
            name,
            commit_epoch: epoch,
            landed,
        });
    }
    Ok(refs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = crate::git_env::git()
            .current_dir(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .output()
            .expect("git starts");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn ports(root: &Path) -> RealPorts {
        RealPorts {
            root: root.to_path_buf(),
            server: "http://invalid.example".into(),
            repo: "o/r".into(),
            token: "t".into(),
            max: Duration::from_secs(1),
        }
    }

    /// A bare "origin" and a clone with one commit, both in `d` (local only, ER-14).
    fn origin_and_clone(d: &Path) -> (PathBuf, String) {
        let bare = d.join("origin.git");
        std::fs::create_dir_all(&bare).unwrap();
        git(&bare, &["init", "--bare", "-q", "-b", "main"]);
        let work = d.join("work");
        std::fs::create_dir_all(&work).unwrap();
        git(&work, &["init", "-q", "-b", "feat"]);
        // No hook of the user's global configuration runs in this repository (ER-14).
        git(&work, &["config", "core.hooksPath", "/dev/null"]);
        git(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
        std::fs::write(work.join("f"), "x").unwrap();
        git(&work, &["add", "f"]);
        git(&work, &["commit", "-q", "-m", "x"]);
        let sha = git(&work, &["rev-parse", "HEAD"]);
        (work, sha)
    }

    #[test]
    fn push_ref_puts_the_commit_on_the_gate_ref_of_a_real_bare_origin_and_nothing_else() {
        let d = tempfile::tempdir().unwrap();
        let (work, sha) = origin_and_clone(d.path());
        let gref = super::super::remote_rows::gate_ref("feat/x", &sha).unwrap();
        ports(&work).push_ref(&gref, &sha).expect("the push works");
        let bare = d.path().join("origin.git");
        assert_eq!(git(&bare, &["rev-parse", &format!("refs/heads/{gref}")]), sha);
        assert_eq!(
            git(&bare, &["for-each-ref", "--format=%(refname)"]),
            format!("refs/heads/{gref}"),
            "no other ref is made"
        );
        // The control: a push the origin refuses is an error with its reason, never Ok.
        let none = ports(d.path()).push_ref(&gref, &sha);
        assert!(none.is_err(), "{none:?}");
    }
}
