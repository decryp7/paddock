//! Remote gate rows (user decision 481a, 2026-12-16; docs/plans/remote-gate-rows.md): the host tests of a push run as one short job on an
//! idle Linux runner, and their verdicts come back into the one slow-row record ([`super::slow_record`]) the member gate and
//! `landing-held` already read (ER-22, ER-49).
//!
//! Everything here is pure: the facts (runners, unfinished runs, the pushed ref) are read by the caller and passed in, so a test never
//! starts a process or reads the network (ER-14, ER-45). Three decisions live here:
//!
//! - [`decide`]: remote, or local with the reason. Total: every fact that cannot be confirmed is a reason to run locally (ER-33);
//!   nothing here ever returns a pass.
//! - [`outranks`]: whether an unfinished run goes before a gate job (a train, a rule 54 throwaway, a landing on `main`, a scheduled run).
//!   The gate job asks it at its start and while it runs, and ends its rows `not measured` when it is true.
//! - [`fold`]: the rows' verdicts of a finished (or yielded, or lost) job, as the slow-row record's rows. A row with no verdict is not
//!   measured, never passed.

use super::client::{RunInfo, RunnerInfo};
use serde_json::{Value, json};

/// The ref prefix of a gate dispatch: `gate/<branch>/<short sha>`. A list that grows (decision 479): pruned by `ci trial-prune`.
pub const GATE_PREFIX: &str = "gate/";

/// The Linux runner label a gate job needs (the label `ci.yml`'s Linux jobs use).
pub const LINUX_LABEL: &str = "ubuntu-latest";

/// The gate ref of `branch` at `sha`: `gate/<branch>/<first 12 of sha>`. A branch name the tool would not put in a ref, or a sha that is
/// not hex, is refused (parse, don't validate).
pub fn gate_ref(branch: &str, sha: &str) -> Result<String, String> {
    if !super::trial::valid_branch(branch) {
        return Err(format!("`{branch}` is not a branch name a gate ref can carry"));
    }
    if sha.len() < 12 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("`{sha}` is not a commit id"));
    }
    Ok(format!("{GATE_PREFIX}{branch}/{}", &sha[..12]))
}

/// Whether `git_ref` (with or without `refs/heads/`) is a gate ref.
pub fn is_gate_ref(git_ref: &str) -> bool {
    git_ref.strip_prefix("refs/heads/").unwrap_or(git_ref).starts_with(GATE_PREFIX)
}

/// What the caller read before choosing where the rows run.
#[derive(Debug, Clone, PartialEq)]
pub struct Facts {
    /// The committed switch (`docs/gate-rows.toml`, `remote`).
    pub enabled: bool,
    /// The runner list, or why it could not be read.
    pub runners: Result<Vec<RunnerInfo>, String>,
    /// The unfinished runs, or why they could not be read.
    pub unfinished: Result<Vec<RunInfo>, String>,
    /// Whether the gate ref was pushed (the tree is on the server).
    pub ref_pushed: bool,
}

/// Where the rows run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// Dispatch the gate job.
    Remote,
    /// Run the rows on this machine as before; `why` is the one line the push prints.
    Local {
        /// Why the remote job is not used.
        why: String,
    },
}

/// The one decision. Remote only when everything is confirmed; every other case is local with its reason.
pub fn decide(f: &Facts) -> Plan {
    let local = |why: String| Plan::Local { why };
    if !f.enabled {
        return local("remote gate rows are switched off in docs/gate-rows.toml".into());
    }
    if !f.ref_pushed {
        return local("the gate ref could not be pushed".into());
    }
    match &f.runners {
        Err(e) => return local(format!("the runner list could not be read ({e})")),
        Ok(rs) if !rs.iter().any(|r| !r.offline() && r.labels.iter().any(|l| l == LINUX_LABEL)) => {
            return local(format!("no `{LINUX_LABEL}` runner is online"));
        }
        Ok(_) => {}
    }
    match &f.unfinished {
        Err(e) => local(format!("the unfinished runs could not be read ({e})")),
        Ok(runs) => match runs.iter().find(|r| outranks(r)) {
            Some(r) => local(format!("run {} ({}, {}) goes first", r.id, r.workflow(), r.status)),
            // Gitea's `concurrency` (models/actions/run.go `getConcurrencyEntriesToReplace`, go-gitea/gitea main 255eee7): a new run of a
            // group with `cancel-in-progress: false` CANCELS the older run that is still blocked in it, as on GitHub (one running, one
            // pending). A second gate dispatch would therefore cancel the first one's pending run, so a push that finds another gate job
            // unfinished runs its rows here instead of queueing one.
            None => match runs.iter().find(|r| !r.finished() && is_gate_ref(r.git_ref())) {
                Some(r) => local(format!(
                    "another gate job (run {}, {}) is unfinished; a second one would cancel a pending run",
                    r.id, r.status
                )),
                None => Plan::Remote,
            },
        },
    }
}

/// Whether an unfinished run goes before a gate job: a train's or a rule 54 throwaway's ref, a landing (a `push` run on `main`) or a
/// scheduled run (the nightly). A gate run never outranks another (so a gate job never yields to a gate job).
pub fn outranks(r: &RunInfo) -> bool {
    if r.finished() || is_gate_ref(r.git_ref()) {
        return false;
    }
    super::dispatch::goes_first(r)
        || r.event == "schedule"
        || (r.event == "push" && r.git_ref().strip_prefix("refs/heads/") == Some("main"))
}

/// What one row came to on the runner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Passed.
    Passed,
    /// Failed, with the first error line.
    Failed(String),
    /// Not measured, with the reason (yielded, cancelled, runner lost, record missing).
    NotMeasured(String),
}

/// The slow-row record's rows for the `wanted` rows: a row the job reported takes its verdict, a row it did not report is not measured
/// (ER-33). `run` is the run id, recorded as `where`. Ids not in `wanted` are ignored (a job never adds a row).
pub fn fold(wanted: &[String], reported: &[(String, Verdict)], run: u64) -> Vec<Value> {
    wanted
        .iter()
        .map(|id| {
            let v = reported.iter().find(|(r, _)| r == id).map(|(_, v)| v);
            let (verdict, why) = match v {
                Some(Verdict::Passed) => ("passed", String::new()),
                Some(Verdict::Failed(e)) => ("failed", e.clone()),
                Some(Verdict::NotMeasured(w)) => ("not measured", w.clone()),
                None => ("not measured", "the gate job reported no verdict for this row".to_string()),
            };
            json!({"id": id, "verdict": verdict, "why": why, "where": format!("remote:{run}")})
        })
        .collect()
}

/// A remote verdict against a later local or CI verdict for the same tree: a remote pass against a later red (or a remote red against a
/// later green) is a disagreement, a P1 that switches the remote rows off (user, 2026-12-16). A not-measured side agrees with nothing
/// and disagrees with nothing.
pub fn disagrees(remote: &Verdict, later_passed: bool, later_failed: bool) -> bool {
    matches!(remote, Verdict::Passed) && later_failed || matches!(remote, Verdict::Failed(_)) && later_passed
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    fn runner(status: &str, label: &str) -> RunnerInfo {
        RunnerInfo {
            id: 1,
            name: "r".into(),
            status: status.into(),
            labels: vec![label.into()],
        }
    }

    fn run(event: &str, path: &str, status: &str) -> RunInfo {
        RunInfo {
            id: 9,
            path: path.into(),
            title: if path.contains("/ci/") {
                "ci [dispatch 0123456789abcdef.full.landing]".into()
            } else {
                String::new()
            },
            event: event.into(),
            status: status.into(),
            ..Default::default()
        }
    }

    fn facts() -> Facts {
        Facts {
            enabled: true,
            runners: Ok(vec![runner("online", LINUX_LABEL)]),
            unfinished: Ok(vec![]),
            ref_pushed: true,
        }
    }

    #[test]
    fn a_gate_ref_is_the_branch_and_twelve_of_the_sha_and_bad_input_is_refused() {
        assert_eq!(gate_ref("feat/x", SHA).unwrap(), "gate/feat/x/0123456789ab");
        assert!(is_gate_ref("refs/heads/gate/feat/x/0123456789ab") && !is_gate_ref("refs/heads/trial/x"));
        assert!(gate_ref("../x", SHA).is_err() && gate_ref("x", "xyz").is_err() && gate_ref("-x", SHA).is_err());
    }

    #[test]
    fn positive_control_an_unfinished_gate_job_means_local_so_no_second_pending_run_cancels_the_first() {
        let gate = run("workflow_dispatch", "gate-rows.yml@refs/heads/gate/feat/x/0123456789ab", "queued");
        let p = decide(&Facts {
            unfinished: Ok(vec![gate.clone()]),
            ..facts()
        });
        assert!(matches!(&p, Plan::Local { why } if why.contains("another gate job")), "{p:?}");
        // The control: a finished gate job does not stop the next one.
        let done = RunInfo {
            status: "completed".into(),
            conclusion: "success".into(),
            ..gate
        };
        assert_eq!(
            decide(&Facts {
                unfinished: Ok(vec![done]),
                ..facts()
            }),
            Plan::Remote
        );
    }

    #[test]
    fn everything_confirmed_is_remote() {
        assert_eq!(decide(&facts()), Plan::Remote);
    }

    #[test]
    fn positive_control_a_gone_runner_is_never_remote_and_never_a_pass() {
        for runners in [
            Ok(vec![]),
            Ok(vec![runner("offline", LINUX_LABEL)]),
            Ok(vec![runner("online", "windows-latest")]),
            Err("HTTP 500".to_string()),
        ] {
            let p = decide(&Facts { runners, ..facts() });
            assert!(matches!(p, Plan::Local { .. }), "{p:?}");
        }
    }

    #[test]
    fn an_unreadable_run_list_the_switch_and_an_unpushed_ref_each_fall_back_local_with_a_reason() {
        for f in [
            Facts {
                unfinished: Err("timeout".into()),
                ..facts()
            },
            Facts { enabled: false, ..facts() },
            Facts {
                ref_pushed: false,
                ..facts()
            },
        ] {
            match decide(&f) {
                Plan::Local { why } => assert!(!why.is_empty()),
                p => panic!("{p:?}"),
            }
        }
    }

    #[test]
    fn a_busy_train_a_landing_a_throwaway_and_the_nightly_make_the_job_yield() {
        let cases = [
            run("workflow_dispatch", "ci.yml@refs/heads/ci/2026-12-16-br", "queued"),
            run("workflow_dispatch", "debrief.yml@refs/heads/throwaway/rule54-x", "in_progress"),
            run("push", "ci.yml@refs/heads/main", "in_progress"),
            run("schedule", "nightly.yml@refs/heads/main", "queued"),
        ];
        for r in cases {
            assert!(outranks(&r), "{r:?}");
            let p = decide(&Facts {
                unfinished: Ok(vec![r]),
                ..facts()
            });
            assert!(matches!(p, Plan::Local { .. }), "{p:?}");
        }
    }

    #[test]
    fn a_trial_a_branch_push_a_gate_run_and_a_finished_train_do_not_make_it_yield() {
        for r in [
            run("workflow_dispatch", "ci.yml@refs/heads/trial/feat/x", "queued"),
            run("push", "ci.yml@refs/heads/feat/x", "queued"),
            run(
                "workflow_dispatch",
                "gate-rows.yml@refs/heads/gate/feat/x/0123456789ab",
                "in_progress",
            ),
            run("workflow_dispatch", "ci.yml@refs/heads/ci/t", "completed"),
        ] {
            assert!(!outranks(&r), "{r:?}");
        }
    }

    #[test]
    fn a_row_the_job_did_not_report_is_not_measured_and_a_stray_row_is_ignored() {
        let wanted = vec!["tests crates".to_string(), "overlap-tests crates".to_string()];
        let rows = fold(
            &wanted,
            &[("tests crates".into(), Verdict::Passed), ("other".into(), Verdict::Passed)],
            77,
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["verdict"], "passed");
        assert_eq!(rows[0]["where"], "remote:77");
        assert_eq!(rows[1]["verdict"], "not measured");
    }

    #[test]
    fn a_record_with_a_yielded_row_is_not_held_and_one_with_all_passes_is_green() {
        use super::super::slow_record::{SlowState, state_of};
        let wanted = vec!["tests crates".to_string()];
        let rec = |rows: Vec<Value>| json!({"sha": SHA, "finished": true, "rows": rows}).to_string();
        let yielded = fold(
            &wanted,
            &[("tests crates".into(), Verdict::NotMeasured("yielded to run 5".into()))],
            1,
        );
        assert!(matches!(state_of(&rec(yielded), SHA), SlowState::NotHeld(_)));
        let failed = fold(&wanted, &[("tests crates".into(), Verdict::Failed("panic".into()))], 1);
        assert!(matches!(state_of(&rec(failed), SHA), SlowState::Failed(_)));
        let ok = fold(&wanted, &[("tests crates".into(), Verdict::Passed)], 1);
        assert_eq!(state_of(&rec(ok), SHA), SlowState::Green);
    }

    #[test]
    fn a_remote_pass_against_a_later_red_is_a_disagreement_and_not_measured_never_is() {
        assert!(disagrees(&Verdict::Passed, false, true));
        assert!(disagrees(&Verdict::Failed("x".into()), true, false));
        assert!(!disagrees(&Verdict::Passed, true, false));
        assert!(!disagrees(&Verdict::NotMeasured("x".into()), true, true));
    }
}
