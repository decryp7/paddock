//! Remote gate rows inside a push's slow set (user decision 481a; docs/plans/remote-gate-rows.md, ADR-free: one table, `gate_rows::ROWS`).
//!
//! [`prepare`] takes the planned rows and, for each row that [`crate::gate_rows::remote_of`] says may be split and whose placement is
//! known, builds a [`Pending`]: the whole original gate, the spec the runner gets, and the half the Mac keeps (if any). [`action`] says
//! what to do with one pending row once the driver answered. Both are pure: the caller runs the driver and the local rows, so nothing
//! here starts a process (ER-14, ER-45). A row whose placement is not known, or that has no `remote` info, is left exactly as planned.

use super::exec::{Kind, Row};
use super::gates::{Gate, Planned};
use super::row_timings::{Line, Place};
use crate::ci_runs::gate_job::RowSpec;
use crate::ci_runs::remote_driver::Outcome;
use crate::ci_runs::remote_log;
use crate::ci_runs::remote_rows::{Plan, Verdict};
use crate::ci_runs::remote_split::{Halves, halves};
use crate::host_tests::HostScope;
use paddock_cli::Subject;

/// One row split between the runner and the Mac.
#[derive(Debug, Clone)]
pub struct Pending {
    /// The whole row as planned: what runs on the Mac when the runner cannot be used.
    pub original: Gate,
    /// What the runner is asked to run.
    pub spec: RowSpec,
    /// The half the Mac keeps; `None` when no reached package is OS-specific.
    pub mac: Option<Gate>,
}

/// The planned rows with the split ones replaced by their Mac half (or taken out), and the pending list.
#[derive(Debug, Clone, Default)]
pub struct Prepared {
    /// What runs on this machine now.
    pub local: Vec<Planned>,
    /// The rows sent to the runner.
    pub pending: Vec<Pending>,
}

/// Splits `planned` only when `plan` says the runner is usable ([`Plan::Remote`], decided by the caller before anything is split); on
/// [`Plan::Local`] every row stays whole on this machine, so a runner that is not there costs no Mac half and no rerun. `reached` gives a
/// workspace's reached package names (`None`: the whole workspace) and `scope` its host placement.
pub fn prepare(
    planned: Vec<Planned>,
    plan: &Plan,
    reached: &dyn Fn(&str) -> Option<Vec<String>>,
    scope: &dyn Fn(&str) -> Option<HostScope>,
) -> Prepared {
    let mut out = Prepared::default();
    if !matches!(plan, Plan::Remote) {
        out.local = planned;
        return out;
    }
    for p in planned {
        let Planned::Run(g) = p else {
            out.local.push(p);
            continue;
        };
        let Some(info) = g
            .remote
            .clone()
            .filter(|_| crate::gate_rows::remote_of(&g.id) == crate::gate_rows::Remote::Split)
        else {
            out.local.push(Planned::Run(g));
            continue;
        };
        let names = reached(&info.workspace);
        match halves(&info.filter, names.as_deref(), scope(&info.workspace).as_ref()) {
            Halves::LocalOnly { .. } => out.local.push(Planned::Run(g)),
            Halves::Split { remote, mac } => {
                let mac_gate = mac.map(|f| {
                    let mut m = g.clone();
                    m.args = crate::pre_push::gates::with_filter(&m.args, &f);
                    m
                });
                if let Some(m) = &mac_gate {
                    out.local.push(Planned::Run(m.clone()));
                }
                out.pending.push(Pending {
                    spec: RowSpec {
                        id: g.id.clone(),
                        workspace: info.workspace.clone(),
                        filter: remote,
                    },
                    original: g,
                    mac: mac_gate,
                });
            }
        }
    }
    out
}

/// What to do with a pending row once the driver answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// The runner passed it and no Mac half exists: the row passed (remote).
    RemotePass,
    /// The runner passed it: the verdict is the Mac half's own row.
    KeepMac,
    /// The runner failed it: the row failed, with the reason.
    RemoteFail(String),
    /// The runner did not measure it (or was not used): run the whole original on this machine, for this reason.
    RunLocal(String),
}

/// The action for a row whose verdict on the runner is `v` (`None`: the driver chose local, with `why`).
pub fn action(v: Option<&Verdict>, local_why: &str, has_mac: bool) -> Action {
    match v {
        Some(Verdict::Passed) if has_mac => Action::KeepMac,
        Some(Verdict::Passed) => Action::RemotePass,
        Some(Verdict::Failed(w)) => Action::RemoteFail(w.clone()),
        Some(Verdict::NotMeasured(w)) => Action::RunLocal(w.clone()),
        None => Action::RunLocal(local_why.to_string()),
    }
}

/// Runs the given gates on this machine and returns their rows (the real one is `run_all_limited`).
pub type Rerun<'a> = dyn FnMut(&[Planned]) -> Vec<(String, Row)> + 'a;

/// What settling the driver's answer produced.
#[derive(Debug, Default)]
pub struct Settled {
    /// The rows of the whole run, in the planned order, remote rows folded in.
    pub rows: Vec<(String, Row)>,
    /// The timing lines of the rows that ran on a runner.
    pub remote_lines: Vec<Line>,
    /// What to put in the first-week log.
    pub log: Vec<remote_log::Entry>,
    /// Lines to print (one per row that fell back, with its reason: ER-27).
    pub notes: Vec<String>,
}

/// Folds the driver's `outcome` (its own `secs`, dispatch to the end of the wait) into the local `rows`. `rerun` runs the given gates on this machine and
/// returns their rows (the real one is `run_all_limited`). A failed row is never rerun; every row the runner did not measure is.
pub fn settle(
    mut rows: Vec<(String, Row)>,
    pending: &[Pending],
    outcome: &Outcome,
    subject: &Subject,
    sha: &str,
    rerun: &mut Rerun<'_>,
) -> Settled {
    let mut out = Settled::default();
    let mut again: Vec<Planned> = Vec::new();
    let (run, verdicts, why, secs) = match outcome {
        Outcome::Remote { run, verdicts, secs, .. } => (Some(*run), verdicts.as_slice(), String::new(), *secs),
        Outcome::Local { why } => (None, &[][..], why.clone(), 0.0),
    };
    for p in pending {
        let v = verdicts.iter().find(|(i, _)| *i == p.spec.id).map(|(_, v)| v);
        let a = action(v, &why, p.mac.is_some());
        if let (Some(run), Some(v)) = (run, v) {
            out.log.push(remote_log::Entry {
                sha: sha.to_string(),
                row: p.spec.id.clone(),
                place: "remote".into(),
                run: run.to_string(),
                verdict: v.clone(),
                seconds: secs,
            });
            out.remote_lines.push(Line {
                place: Place::Remote(run),
                id: p.spec.id.clone(),
                queued: None,
                ran: secs,
                concurrent: 0,
            });
        }
        let slot = rows.iter().position(|(i, _)| *i == p.spec.id);
        match a {
            Action::KeepMac => {}
            Action::RemotePass => {
                let row = Row::remote_pass(&p.spec.id, subject, run.unwrap_or(0), secs);
                put(&mut rows, slot, &p.spec.id, row);
            }
            Action::RemoteFail(w) => {
                let r = run.map_or_else(String::new, |r| format!("remote run {r}: "));
                let row = Row::failed(
                    &p.spec.id,
                    subject,
                    format!("{r}{w}"),
                    String::new(),
                    format!(
                        "read the gate job's log of run {}; re-run the row locally with `./dev check --pre-push --set slow`",
                        run.unwrap_or(0)
                    ),
                    secs,
                );
                put(&mut rows, slot, &p.spec.id, row);
            }
            Action::RunLocal(w) => {
                out.notes.push(format!(
                    "::notice::remote gate rows unavailable for `{}`: {w}; running it locally",
                    p.spec.id
                ));
                again.push(Planned::Run(p.original.clone()));
            }
        }
    }
    if !again.is_empty() {
        for (id, row) in rerun(&again) {
            let slot = rows.iter().position(|(i, _)| *i == id);
            put(&mut rows, slot, &id, row);
        }
    }
    // The first-week log also holds each row's local verdict beside the remote one (the disagreement reader pairs them by commit and row).
    for p in pending {
        if let Some((_, r)) = rows.iter().find(|(i, _)| *i == p.spec.id)
            && (p.mac.is_some() || again.iter().any(|a| matches!(a, Planned::Run(g) if g.id == p.spec.id)))
        {
            let verdict = match r.kind() {
                Kind::Passed => Verdict::Passed,
                Kind::Failed => Verdict::Failed(r.reason()),
                _ => Verdict::NotMeasured(r.reason()),
            };
            out.log.push(remote_log::Entry {
                sha: sha.to_string(),
                row: p.spec.id.clone(),
                place: "local".into(),
                run: "-".into(),
                verdict,
                seconds: r.secs,
            });
        }
    }
    out.rows = rows;
    out
}

fn put(rows: &mut Vec<(String, Row)>, slot: Option<usize>, id: &str, row: Row) {
    match slot {
        Some(i) => rows[i] = (id.to_string(), row),
        None => rows.push((id.to_string(), row)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pre_push::exec::test_subject;
    use serde_json::json;

    fn gate_of(id: &str) -> Gate {
        let mut g = crate::pre_push::gates::gate(id.into(), "", "x", &[], 5, "next".into());
        g.remote = Some(Box::new(crate::pre_push::gates::RemoteInfo {
            workspace: "crates".into(),
            filter: String::new(),
        }));
        g
    }

    fn pending(id: &str, mac: bool) -> Pending {
        Pending {
            spec: RowSpec {
                id: id.into(),
                workspace: "crates".into(),
                filter: String::new(),
            },
            original: gate_of(id),
            mac: mac.then(|| gate_of(id)),
        }
    }

    fn remote(run: u64, v: Vec<(&str, Verdict)>) -> Outcome {
        Outcome::Remote {
            run,
            rows: vec![json!({})],
            verdicts: v.into_iter().map(|(i, v)| (i.to_string(), v)).collect(),
            secs: 3.0,
        }
    }

    #[test]
    fn a_remote_pass_without_a_mac_half_is_a_pass_a_failure_is_a_failure_and_neither_reruns() {
        let s = test_subject();
        let mut reran = 0;
        let rows = vec![
            ("a".to_string(), Row::not_measured("placeholder", "")),
            ("b".to_string(), Row::not_measured("placeholder", "")),
        ];
        let out = settle(
            rows,
            &[pending("a", false), pending("b", false)],
            &remote(9, vec![("a", Verdict::Passed), ("b", Verdict::Failed("boom".into()))]),
            &s,
            "abc",
            &mut |_| {
                reran += 1;
                vec![]
            },
        );
        assert_eq!(reran, 0);
        assert_eq!(out.rows[0].1.kind(), Kind::Passed);
        assert_eq!(out.rows[1].1.kind(), Kind::Failed);
        assert!(out.rows[1].1.reason().contains("remote run 9"), "{}", out.rows[1].1.reason());
        assert_eq!(out.remote_lines.len(), 2);
    }

    #[test]
    fn positive_control_a_row_the_runner_did_not_measure_runs_on_the_mac_and_its_result_replaces_the_placeholder() {
        let s = test_subject();
        let rows = vec![("a".to_string(), Row::not_measured("placeholder", ""))];
        let mut asked = Vec::new();
        let out = settle(
            rows,
            &[pending("a", true)],
            &remote(9, vec![("a", Verdict::NotMeasured("yielded to run 5".into()))]),
            &s,
            "abc",
            &mut |g| {
                asked.push(g.len());
                vec![(
                    "a".to_string(),
                    Row::failed("a", &test_subject(), "red".into(), String::new(), String::new(), 1.0),
                )]
            },
        );
        assert_eq!(asked, vec![1]);
        assert_eq!(out.rows[0].1.kind(), Kind::Failed);
        assert!(out.notes[0].contains("yielded to run 5"), "{:?}", out.notes);
    }

    #[test]
    fn a_driver_that_chose_local_reruns_everything_with_its_reason_and_a_pass_keeps_the_mac_row() {
        let s = test_subject();
        let out = settle(
            vec![("a".to_string(), Row::not_measured("x", ""))],
            &[pending("a", true)],
            &Outcome::Local { why: "no runner".into() },
            &s,
            "abc",
            &mut |_| vec![("a".to_string(), Row::remote_pass("a", &test_subject(), 0, 1.0))],
        );
        assert!(out.notes[0].contains("no runner") && out.remote_lines.is_empty());
        let mac = Row::remote_pass("a", &s, 0, 2.0);
        let out = settle(
            vec![("a".to_string(), mac)],
            &[pending("a", true)],
            &remote(4, vec![("a", Verdict::Passed)]),
            &s,
            "abc",
            &mut |_| panic!("no rerun"),
        );
        assert_eq!(out.rows[0].1.kind(), Kind::Passed);
        assert!(out.log.iter().any(|e| e.place == "local") && out.log.iter().any(|e| e.place == "remote"));
    }

    #[test]
    fn the_remote_rows_time_is_the_drivers_own_not_the_time_of_the_whole_push() {
        let s = test_subject();
        let mut o = remote(4, vec![("a", Verdict::Passed)]);
        if let Outcome::Remote { secs, .. } = &mut o {
            *secs = 7.5;
        }
        let out = settle(
            vec![("a".to_string(), Row::not_measured("x", ""))],
            &[pending("a", false)],
            &o,
            &s,
            "abc",
            &mut |_| panic!("no rerun"),
        );
        assert!((out.remote_lines[0].ran - 7.5).abs() < f64::EPSILON && (out.log[0].seconds - 7.5).abs() < f64::EPSILON);
    }

    fn two_split_rows() -> Vec<Planned> {
        vec![Planned::Run(gate_of("tests crates")), Planned::Run(gate_of("tests apps/dyno"))]
    }

    #[test]
    fn rows_are_split_only_when_the_plan_is_remote_and_stay_whole_when_the_runner_is_not_usable() {
        let reached = |_: &str| Some(vec!["a".to_string(), "b".to_string()]);
        let scope = |_: &str| {
            Some(HostScope {
                packages: ["b".to_string()].into(),
                filter: String::new(),
            })
        };
        let split = prepare(two_split_rows(), &Plan::Remote, &reached, &scope);
        assert_eq!(split.pending.len(), 2, "the control: a usable runner splits");
        let whole = prepare(two_split_rows(), &Plan::Local { why: "no runner".into() }, &reached, &scope);
        assert!(whole.pending.is_empty());
        assert_eq!(whole.local.len(), 2, "every row stays whole on the Mac");
        assert!(whole.local.iter().all(|p| matches!(p, Planned::Run(g) if g.args.is_empty())));
    }

    #[test]
    fn a_pass_keeps_the_mac_half_when_there_is_one_and_never_invents_one_when_there_is_not() {
        assert_eq!(action(Some(&Verdict::Passed), "", true), Action::KeepMac);
        assert_eq!(action(Some(&Verdict::Passed), "", false), Action::RemotePass);
    }

    #[test]
    fn a_failure_is_a_failure_and_everything_unmeasured_runs_whole_on_the_mac() {
        assert_eq!(action(Some(&Verdict::Failed("x".into())), "", true), Action::RemoteFail("x".into()));
        assert_eq!(
            action(Some(&Verdict::NotMeasured("yielded to run 5".into())), "", true),
            Action::RunLocal("yielded to run 5".into())
        );
        assert_eq!(action(None, "no runner", true), Action::RunLocal("no runner".into()));
    }
}
