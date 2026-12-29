//! The driver of remote gate rows (user decisions 481a and 484, 2026-12-16; docs/plans/remote-gate-rows.md). One function, [`drive`], over
//! the [`Ports`] it needs, so every branch of it is a test with a script and no network (ER-14, ER-45):
//!
//! 1. read the facts and ask [`super::remote_rows::decide`]; anything not confirmed is [`Outcome::Local`] with the reason;
//! 2. push `gate/<branch>/<short sha>` (the pushed commit itself) and dispatch `gate-rows.yml` on it, held by its dispatch id (ER-51);
//! 3. wait for that run (bounded) and read the rows' verdicts from its job log ([`super::gate_job::parse_log`]);
//! 4. [`Outcome::Remote`] with one verdict per wanted row ([`super::remote_rows::fold`]); a row the job did not report, a run that never
//!    finished, or a log that cannot be read is NOT MEASURED, never a pass (ER-33).
//!
//! What it never does: delete a ref (decision 484: no agent and no tool run by an agent deletes a remote ref; a CI prune workflow does).
//! It only lists the stale `gate/*` refs ([`stale_refs`]) for the user's script.

use super::gate_job::{RowSpec, parse_log, rows_json};
use super::remote_rows::{self, Facts, Plan, Verdict, fold, gate_ref};
use crate::ci_runs::held_dispatch::Sent;
use std::sync::atomic::{AtomicBool, Ordering};

/// The workflow the rows run in.
pub const WORKFLOW: &str = "gate-rows.yml";

/// How a waited-for run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunEnd {
    /// Finished (any conclusion: the verdicts are in the log).
    Finished,
    /// Not finished within the bound (still queued or running).
    TimedOut,
    /// The caller asked to stop (SIGINT or SIGTERM) while the run was unfinished.
    Stopped,
}

/// What the driver needs from the world. The real one is [`super::remote_driver_real`]; a test's is a script. `stop` is the caller's
/// stop flag: a port that waits ends its wait when it is set.
pub trait Ports {
    /// The facts before anything is pushed (`ref_pushed` is set by the driver).
    fn facts(&mut self) -> Facts;
    /// Pushes `sha` to `refs/heads/<gate_ref>`.
    fn push_ref(&mut self, gate_ref: &str, sha: &str) -> Result<(), String>;
    /// A new dispatch id: the token the run is found by and the verdict lines carry (ER-51).
    fn new_dispatch_id(&mut self) -> String;
    /// Seconds on this port's monotonic clock: the driver times the remote row with two reads (dispatch, end of the wait), so a test's
    /// clock is a counter and never the wall clock (ER-12).
    fn now_secs(&mut self) -> f64 {
        static ORIGIN: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        ORIGIN.get_or_init(std::time::Instant::now).elapsed().as_secs_f64()
    }
    /// Dispatches [`WORKFLOW`] on `gate_ref` with the inputs and the driver's `dispatch_id`; the answer says whether a run carries it.
    fn dispatch(&mut self, gate_ref: &str, sha: &str, rows_json: &str, dispatch_id: &str, stop: &AtomicBool) -> Result<Sent, String>;
    /// The run that carries `dispatch_id`, looked for once more (after a dispatch whose run was not seen); `None`: there is none.
    fn find_run(&mut self, dispatch_id: &str) -> Result<Option<u64>, String>;
    /// Waits for run `run` to finish, at most the driver's bound, ending early when `stop` is set.
    fn wait(&mut self, run: u64, stop: &AtomicBool) -> Result<RunEnd, String>;
    /// The log of run `run`'s job, `None` when the server has none.
    fn job_log(&mut self, run: u64) -> Result<Option<String>, String>;
    /// Cancels run `run`, the run this driver itself dispatched, by its own id (`ci cancel`, ER-51): never another run.
    fn cancel(&mut self, run: u64) -> Result<(), String>;
}

/// What the driver decided and found.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The rows run on this machine as before, for this reason (one line the push prints).
    Local {
        /// Why the remote job is not used.
        why: String,
    },
    /// The job ran (or was lost): one verdict per wanted row, as the slow-row record's rows.
    Remote {
        /// The run.
        run: u64,
        /// The record rows ([`fold`]).
        rows: Vec<serde_json::Value>,
        /// The verdicts, for the caller's own decisions.
        verdicts: Vec<(String, Verdict)>,
        /// Seconds from the dispatch to the end of the wait: the remote row's own time, never the Mac's (ER-20).
        secs: f64,
    },
}

/// Runs the driver for the rows `wanted` of `branch` at `sha`. `stop` is the caller's stop flag: when it is set the driver stops
/// waiting, cancels the run it dispatched (its own run id only) and reports the rows not measured.
pub fn drive(ports: &mut dyn Ports, branch: &str, sha: &str, wanted: &[RowSpec], stop: &AtomicBool) -> Outcome {
    let local = |why: String| Outcome::Local { why };
    let gref = match gate_ref(branch, sha) {
        Ok(r) => r,
        Err(e) => return local(e),
    };
    if wanted.is_empty() {
        return local("no row is placed on the runner".into());
    }
    // Decide before anything is pushed, assuming the push works, so an unavailable runner costs no ref.
    let mut facts = ports.facts();
    facts.ref_pushed = true;
    if let Plan::Local { why } = remote_rows::decide(&facts) {
        return local(why);
    }
    if stop.load(Ordering::SeqCst) {
        return local("stopped before the gate ref was pushed".into());
    }
    if let Err(e) = ports.push_ref(&gref, sha) {
        return local(format!("the gate ref could not be pushed ({e})"));
    }
    let id = ports.new_dispatch_id();
    let started = ports.now_secs();
    let run = match ports.dispatch(&gref, sha, &rows_json(wanted), &id, stop) {
        Ok(Sent::Yes { run }) => run,
        Ok(Sent::Busy(why)) => return local(format!("the runner is busy: {why}")),
        Ok(Sent::Refused { why, .. }) => return local(why),
        Ok(Sent::Lost(why)) => return local(lost_dispatch(ports, &id, &why)),
        Err(e) => return local(format!("the gate job could not be dispatched ({e})")),
    };
    let ids: Vec<String> = wanted.iter().map(|r| r.id.clone()).collect();
    let verdicts = match ports.wait(run, stop) {
        Ok(RunEnd::Finished) => match ports.job_log(run) {
            Ok(Some(log)) => parse_log(&log, &id),
            Ok(None) => lost(&ids, "the server has no log for the gate job"),
            Err(e) => lost(&ids, &format!("the gate job's log could not be read ({e})")),
        },
        Ok(RunEnd::TimedOut) => lost(
            &ids,
            &format!("the gate job did not finish within the bound{}", cancel_note(ports, run)),
        ),
        Ok(RunEnd::Stopped) => lost(
            &ids,
            &format!("the push was stopped while the gate job ran{}", cancel_note(ports, run)),
        ),
        Err(e) => lost(
            &ids,
            &format!("the gate run could not be waited for ({e}){}", cancel_note(ports, run)),
        ),
    };
    Outcome::Remote {
        run,
        rows: fold(&ids, &verdicts, run),
        verdicts,
        secs: (ports.now_secs() - started).max(0.0),
    }
}

/// Cancels the run this driver dispatched, by its own id, and says so in one clause for the reason (a cancel that fails is said too).
fn cancel_note(ports: &mut dyn Ports, run: u64) -> String {
    match ports.cancel(run) {
        Ok(()) => format!("; run {run} was cancelled"),
        Err(e) => format!("; run {run} could not be cancelled ({e})"),
    }
}

/// A dispatch that was sent but whose run was not seen: look once more by the dispatch id and cancel what is found (its own handle), so
/// no gate job keeps a runner slot nobody waits for. The reason says what happened.
fn lost_dispatch(ports: &mut dyn Ports, id: &str, why: &str) -> String {
    match ports.find_run(id) {
        Ok(Some(run)) => format!("{why}; the run that carries it was found late{}", cancel_note(ports, run)),
        Ok(None) => format!("{why}; no run carries dispatch id {id}, so there is none to cancel"),
        Err(e) => format!("{why}; the run could not be looked for again ({e}), so it may still run"),
    }
}

fn lost(ids: &[String], why: &str) -> Vec<(String, Verdict)> {
    ids.iter().map(|i| (i.clone(), Verdict::NotMeasured(why.to_string()))).collect()
}

/// The rows a remote run left not measured: they run on this machine, each with the reason (a failed row is a failure, never rerun).
pub fn rows_for_local_fallback(wanted: &[RowSpec], verdicts: &[(String, Verdict)]) -> Vec<(RowSpec, String)> {
    wanted
        .iter()
        .filter_map(|r| match verdicts.iter().find(|(i, _)| *i == r.id).map(|(_, v)| v) {
            Some(Verdict::Passed | Verdict::Failed(_)) => None,
            Some(Verdict::NotMeasured(w)) => Some((r.clone(), w.clone())),
            None => Some((r.clone(), "the gate job reported no verdict for this row".to_string())),
        })
        .collect()
}

/// One `gate/*` ref of origin, as read by the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefEntry {
    /// The ref name (`gate/feat/x/0123456789ab`).
    pub name: String,
    /// The tip's commit time (epoch seconds) when the object is known here.
    pub commit_epoch: Option<i64>,
    /// Whether the tip is on `origin/main`.
    pub landed: bool,
}

/// The `gate/*` refs the user's prune script may remove: landed, or older than `max_age_days`, or of an unknown age (listed, never removed
/// by this tool: decision 484). One line each, with the reason.
pub fn stale_refs(refs: &[RefEntry], now_epoch: i64, max_age_days: u64) -> Vec<String> {
    let limit = i64::try_from(max_age_days.saturating_mul(86_400)).unwrap_or(i64::MAX);
    refs.iter()
        .filter(|r| remote_rows::is_gate_ref(&r.name))
        .filter_map(|r| {
            let why = if r.landed {
                "its commit is on main".to_string()
            } else {
                match r.commit_epoch {
                    Some(t) if now_epoch.saturating_sub(t) > limit => format!("older than {max_age_days} days"),
                    Some(_) => return None,
                    None => "its age is not known here".to_string(),
                }
            };
            Some(format!("{}: {why}", r.name))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::client::{RunInfo, RunnerInfo};
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    struct Script {
        facts: Facts,
        push: Result<(), String>,
        dispatch: Result<Sent, String>,
        found: Result<Option<u64>, String>,
        end: Result<RunEnd, String>,
        log: Result<Option<String>, String>,
        cancel: Result<(), String>,
        /// Set the caller's stop flag while waiting (the user pressed Ctrl-C).
        stop_in_wait: bool,
        pushed: Vec<String>,
        dispatched: u32,
        cancelled: Vec<u64>,
        ticks: u32,
    }

    impl Ports for Script {
        fn facts(&mut self) -> Facts {
            self.facts.clone()
        }
        fn push_ref(&mut self, g: &str, _: &str) -> Result<(), String> {
            self.pushed.push(g.to_string());
            self.push.clone()
        }
        fn new_dispatch_id(&mut self) -> String {
            "gate-d1".into()
        }
        /// A clock that moves 7.5 s between two reads: the dispatch and the end of the wait.
        fn now_secs(&mut self) -> f64 {
            self.ticks += 1;
            100.0 + 7.5 * f64::from(self.ticks - 1)
        }
        fn dispatch(&mut self, _: &str, _: &str, _: &str, _: &str, _: &AtomicBool) -> Result<Sent, String> {
            self.dispatched += 1;
            self.dispatch.clone()
        }
        fn find_run(&mut self, _: &str) -> Result<Option<u64>, String> {
            self.found.clone()
        }
        fn wait(&mut self, _: u64, stop: &AtomicBool) -> Result<RunEnd, String> {
            if self.stop_in_wait {
                stop.store(true, Ordering::SeqCst);
                return Ok(RunEnd::Stopped);
            }
            self.end.clone()
        }
        fn job_log(&mut self, _: u64) -> Result<Option<String>, String> {
            self.log.clone()
        }
        fn cancel(&mut self, run: u64) -> Result<(), String> {
            self.cancelled.push(run);
            self.cancel.clone()
        }
    }

    fn ok_facts() -> Facts {
        Facts {
            enabled: true,
            runners: Ok(vec![RunnerInfo {
                id: 1,
                name: "r".into(),
                status: "online".into(),
                labels: vec![remote_rows::LINUX_LABEL.into()],
            }]),
            unfinished: Ok(vec![]),
            ref_pushed: false,
        }
    }

    fn script() -> Script {
        Script {
            facts: ok_facts(),
            push: Ok(()),
            dispatch: Ok(Sent::Yes { run: 77 }),
            found: Ok(None),
            end: Ok(RunEnd::Finished),
            log: Ok(Some(super::super::gate_job::verdict_line(
                "gate-d1",
                "tests crates",
                &Verdict::Passed,
            ))),
            cancel: Ok(()),
            stop_in_wait: false,
            pushed: vec![],
            dispatched: 0,
            cancelled: vec![],
            ticks: 0,
        }
    }

    fn go(s: &mut Script) -> Outcome {
        drive(s, "feat/x", SHA, &rows(), &AtomicBool::new(false))
    }

    fn rows() -> Vec<RowSpec> {
        vec![RowSpec {
            id: "tests crates".into(),
            workspace: "crates".into(),
            filter: String::new(),
        }]
    }

    #[test]
    fn a_reported_pass_is_remote_with_the_run_in_the_record() {
        let mut s = script();
        match go(&mut s) {
            Outcome::Remote { run, rows, verdicts, secs } => {
                assert_eq!(run, 77);
                assert!(
                    (secs - 7.5).abs() < f64::EPSILON,
                    "the time is dispatch to the end of the wait: {secs}"
                );
                assert_eq!(rows[0]["where"], "remote:77");
                assert_eq!(verdicts, vec![("tests crates".to_string(), Verdict::Passed)]);
            }
            o => panic!("{o:?}"),
        }
        assert_eq!(s.pushed, vec!["gate/feat/x/0123456789ab".to_string()]);
    }

    #[test]
    fn positive_control_no_runner_no_push_and_never_a_pass() {
        let mut s = script();
        s.facts.runners = Ok(vec![]);
        assert!(matches!(go(&mut s), Outcome::Local { .. }));
        assert!(
            s.pushed.is_empty() && s.dispatched == 0,
            "an unavailable runner pushes and dispatches nothing"
        );
    }

    #[test]
    fn a_landing_in_ci_a_failed_push_and_a_failed_dispatch_each_fall_back_local_with_a_reason() {
        let mut s = script();
        s.facts.unfinished = Ok(vec![RunInfo {
            id: 5,
            event: "workflow_dispatch".into(),
            path: "ci.yml@refs/heads/ci/t".into(),
            title: "ci [dispatch 0123456789abcdef.full.landing]".into(),
            status: "queued".into(),
            ..Default::default()
        }]);
        assert!(matches!(go(&mut s), Outcome::Local { .. }) && s.pushed.is_empty());
        let mut s = script();
        s.push = Err("denied".into());
        assert!(matches!(go(&mut s), Outcome::Local { why } if why.contains("denied")));
        assert_eq!(s.dispatched, 0);
        let mut s = script();
        s.dispatch = Err("busy".into());
        assert!(matches!(go(&mut s), Outcome::Local { why } if why.contains("busy")));
    }

    #[test]
    fn a_run_that_never_finishes_or_has_no_log_or_no_line_for_a_row_is_not_measured_for_that_row() {
        for (end, log) in [
            (Ok(RunEnd::TimedOut), Ok(None)),
            (Err("api".to_string()), Ok(None)),
            (Ok(RunEnd::Finished), Ok(None)),
            (Ok(RunEnd::Finished), Err("api".to_string())),
            (Ok(RunEnd::Finished), Ok(Some("the job died".to_string()))),
        ] {
            let mut s = script();
            s.end = end;
            s.log = log;
            match go(&mut s) {
                Outcome::Remote { rows, verdicts, .. } => {
                    assert_eq!(rows[0]["verdict"], "not measured");
                    assert!(verdicts.iter().all(|(_, v)| !matches!(v, Verdict::Passed)));
                }
                o => panic!("{o:?}"),
            }
        }
    }

    fn not_measured_with(o: Outcome, word: &str) {
        match o {
            Outcome::Remote { rows, verdicts, .. } => {
                assert_eq!(rows[0]["verdict"], "not measured");
                assert!(
                    verdicts
                        .iter()
                        .all(|(_, v)| matches!(v, Verdict::NotMeasured(w) if w.contains(word))),
                    "{verdicts:?}"
                );
            }
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn a_timeout_cancels_the_run_it_dispatched_by_its_own_id_and_is_not_measured() {
        let mut s = script();
        s.end = Ok(RunEnd::TimedOut);
        let o = go(&mut s);
        assert_eq!(s.cancelled, vec![77], "only its own run id");
        not_measured_with(o, "run 77 was cancelled");
        // A cancel that fails is said, and the rows are still not measured.
        let mut s = script();
        s.end = Ok(RunEnd::TimedOut);
        s.cancel = Err("403".into());
        not_measured_with(go(&mut s), "could not be cancelled (403)");
    }

    #[test]
    fn a_stop_while_the_job_runs_cancels_it_and_reports_the_rows_not_measured() {
        let mut s = script();
        s.stop_in_wait = true;
        let stop = AtomicBool::new(false);
        let o = drive(&mut s, "feat/x", SHA, &rows(), &stop);
        assert!(stop.load(Ordering::SeqCst));
        assert_eq!(s.cancelled, vec![77]);
        not_measured_with(o, "stopped");
        // The control: no stop and a finished run cancel nothing.
        let mut s = script();
        go(&mut s);
        assert!(s.cancelled.is_empty());
    }

    #[test]
    fn a_stop_before_the_push_sends_nothing() {
        let mut s = script();
        let stop = AtomicBool::new(true);
        assert!(matches!(drive(&mut s, "feat/x", SHA, &rows(), &stop), Outcome::Local { .. }));
        assert!(s.pushed.is_empty() && s.dispatched == 0 && s.cancelled.is_empty());
    }

    #[test]
    fn a_lost_dispatch_looks_once_more_by_its_dispatch_id_and_cancels_what_it_finds_and_only_that() {
        let mut s = script();
        s.dispatch = Ok(Sent::Lost("no run showed dispatch id gate-d1".into()));
        s.found = Ok(Some(91));
        assert!(matches!(go(&mut s), Outcome::Local { why } if why.contains("run 91 was cancelled")));
        assert_eq!(s.cancelled, vec![91]);
        let mut s = script();
        s.dispatch = Ok(Sent::Lost("no run showed it".into()));
        assert!(matches!(go(&mut s), Outcome::Local { why } if why.contains("none to cancel")));
        assert!(s.cancelled.is_empty(), "nothing is cancelled that was not found by the token");
        let mut s = script();
        s.dispatch = Ok(Sent::Lost("x".into()));
        s.found = Err("api".into());
        assert!(matches!(go(&mut s), Outcome::Local { why } if why.contains("may still run")));
    }

    #[test]
    fn a_verdict_line_of_another_dispatch_in_the_log_is_never_this_runs_verdict() {
        let mut s = script();
        s.log = Ok(Some(super::super::gate_job::verdict_line(
            "gate-other",
            "tests crates",
            &Verdict::Passed,
        )));
        not_measured_with(go(&mut s), "no verdict");
    }

    #[test]
    fn only_a_not_measured_row_runs_again_locally_and_a_failed_one_does_not() {
        let wanted = vec![
            RowSpec {
                id: "a".into(),
                workspace: "crates".into(),
                filter: String::new(),
            },
            RowSpec {
                id: "b".into(),
                workspace: "crates".into(),
                filter: String::new(),
            },
            RowSpec {
                id: "c".into(),
                workspace: "crates".into(),
                filter: String::new(),
            },
            RowSpec {
                id: "d".into(),
                workspace: "crates".into(),
                filter: String::new(),
            },
        ];
        let verdicts = vec![
            ("a".to_string(), Verdict::Passed),
            ("b".to_string(), Verdict::Failed("x".into())),
            ("c".to_string(), Verdict::NotMeasured("yielded to run 5".into())),
        ];
        let again: Vec<String> = rows_for_local_fallback(&wanted, &verdicts).into_iter().map(|(r, _)| r.id).collect();
        assert_eq!(again, vec!["c".to_string(), "d".to_string()]);
    }

    #[test]
    fn stale_gate_refs_are_listed_never_deleted_and_other_refs_are_not_listed() {
        let now = 1_000_000_000;
        let refs = [
            RefEntry {
                name: "gate/a/0123456789ab".into(),
                commit_epoch: Some(now - 8 * 86_400),
                landed: false,
            },
            RefEntry {
                name: "gate/b/0123456789ab".into(),
                commit_epoch: Some(now - 86_400),
                landed: false,
            },
            RefEntry {
                name: "gate/c/0123456789ab".into(),
                commit_epoch: Some(now),
                landed: true,
            },
            RefEntry {
                name: "gate/d/0123456789ab".into(),
                commit_epoch: None,
                landed: false,
            },
            RefEntry {
                name: "trial/e".into(),
                commit_epoch: Some(0),
                landed: true,
            },
        ];
        let got = stale_refs(&refs, now, 7);
        assert_eq!(got.len(), 3, "{got:?}");
        assert!(got[0].starts_with("gate/a/") && got[1].starts_with("gate/c/") && got[2].starts_with("gate/d/"));
    }
}
