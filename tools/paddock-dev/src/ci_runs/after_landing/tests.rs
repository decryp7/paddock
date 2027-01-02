// ci-runs-reader: the tests of the run after a landing, over the fake runs API
use super::*;
use crate::ci_runs::testutil::Fake;
use serde_json::{Value, json};

const API: &str = "https://gitea.invalid/api/v1/repos/example/paddock/actions";
const PLAN: &str = "everything / plan (affected projects)";
const CRATES: &str = "everything / crate (windows-latest)";

/// Behind a workflow's name: somebody started the run.
const BY_HAND: &str = " by hand";

/// A run on main that tested the commit made of `id`'s last digit.
fn listed(id: u64, workflow: &str, conclusion: &str) -> Value {
    let status = if conclusion.is_empty() { "in_progress" } else { "completed" };
    let (workflow, event) = match workflow.strip_suffix(BY_HAND) {
        Some(workflow) => (workflow, "workflow_dispatch"),
        None if is_a_night(workflow) => (workflow, "schedule"),
        None => (workflow, "push"),
    };
    json!({"id": id, "path": format!("{workflow}@refs/heads/main"), "event": event, "status": status, "conclusion": conclusion,
           "head_sha": sha(id), "head_branch": "main", "created_at": "2027-01-03T02:00:00Z", "display_title": format!("landing {id}")})
}

fn sha(id: u64) -> String {
    (id % 10).to_string().repeat(40)
}

fn job(id: u64, name: &str, conclusion: &str) -> Value {
    json!({"id": id, "name": name, "conclusion": conclusion, "status": "completed", "runner_id": 1,
           "started_at": "2027-01-03T02:01:00Z", "completed_at": "2027-01-03T02:09:00Z",
           "steps": [{"name": "Tests", "number": 1, "conclusion": conclusion, "status": "completed",
                      "started_at": "2027-01-03T02:01:00Z", "completed_at": "2027-01-03T02:09:00Z"}]})
}

/// The line of a plan job that chose the crates on Windows, or nothing at all.
fn scope(windows: bool) -> String {
    let jobs = if windows { vec!["crate@windows-latest"] } else { vec![] };
    let expected = match windows {
        true => json!({"crate (windows-latest)": {"job": "crate", "leg": {"os": "windows-latest"}, "projects": ["crates"]}}),
        false => json!({}),
    };
    let of = json!({"jobs": jobs, "engines": [], "apps": [], "whole": true, "os_full": false, "smoke": [], "affected": []});
    let line = json!({"v": 3, "workflow": "ci.yml", "rerun": false, "os": "windows", "ran": of, "need": of, "need_whole": false, "expected": expected});
    format!("2027-01-03T02:02:00Z plan scope: {line}\n")
}

/// What a run did on Windows.
#[derive(Clone, Copy)]
enum Did {
    Tested(&'static str),
    Nothing,
    /// It waited behind another one, and a newer one took its place.
    NeverBegan,
    /// Its plan job says nothing that can be read.
    Unread,
}

fn server(runs: &[(u64, &str, &str, Did)]) -> Fake {
    let mut f = Fake::default();
    let list: Vec<Value> = runs.iter().map(|(id, workflow, ended, _)| listed(*id, workflow, ended)).collect();
    f.json(
        &format!("{API}/runs?branch=main&limit=50&page=1"),
        json!({"total_count": list.len(), "workflow_runs": list}),
    );
    for (id, workflow, ended, did) in runs {
        f.json(&format!("{API}/runs/{id}"), listed(*id, workflow, ended));
        let (plan, test) = (id * 10, id * 10 + 1);
        let jobs = match did {
            Did::Tested(ended) => vec![job(plan, PLAN, "success"), job(test, CRATES, ended)],
            Did::Nothing | Did::Unread => vec![job(plan, PLAN, "success"), job(test, CRATES, "skipped")],
            Did::NeverBegan => vec![job(plan, PLAN, "cancelled"), job(test, CRATES, "cancelled")],
        };
        f.json(
            &format!("{API}/runs/{id}/jobs?limit=50&page=1"),
            json!({"jobs": jobs, "total_count": jobs.len()}),
        );
        f.log(
            plan,
            &match did {
                Did::Unread => "cut short\n".to_string(),
                _ => scope(matches!(did, Did::Tested(_))),
            },
        );
        f.log(test, "2027-01-03T02:08:00Z ::error::boom\n");
    }
    f
}

fn asked(f: &mut Fake, below: &mut dyn FnMut(&str) -> Result<bool, String>) -> (Since, Vec<String>) {
    let mut said = Vec::new();
    let mut client = Client::new(f, "https://gitea.invalid", "example/paddock", "t");
    let since = since(&mut client, below, &mut |w| said.push(w.to_string())).unwrap();
    (since, said)
}

const GOOD: Did = Did::Tested("success");

/// What is no green answer of real Windows is passed over, each for its own reason, and the last good one counts.
#[test]
fn only_a_run_that_tested_on_windows_and_ended_well_is_the_last_green_one() {
    for (what, ended, did, warned) in [
        ("a red run", "failure", Did::Tested("failure"), false),
        ("a cancelled run", "cancelled", Did::Tested("cancelled"), false),
        ("a run that never began", "cancelled", Did::NeverBegan, false),
        ("a run without a Windows job", "success", Did::Nothing, false),
        ("a run that still goes", "", Did::Tested("success"), false),
        ("a run of which nobody knows what it tested", "success", Did::Unread, true),
    ] {
        let mut f = server(&[(12, WORKFLOW, ended, did), (11, WORKFLOW, "success", GOOD)]);
        let (since, said) = asked(&mut f, &mut |_| Ok(true));
        assert_eq!(since.green, Some((sha(11), 11)), "{what}");
        assert_eq!(since.landings, [format!("{} landing 12", "2".repeat(9))], "{what}");
        assert_eq!(!said.is_empty(), warned, "{what}: {said:?}");
    }
    let mut f = server(&[(12, WORKFLOW, "success", GOOD), (11, WORKFLOW, "success", GOOD)]);
    let (since, _) = asked(&mut f, &mut |_| Ok(true));
    assert_eq!(
        (since.green, since.landings.len()),
        (Some((sha(12), 12)), 0),
        "the control: a good one is taken"
    );
}

/// The night tests Windows too. A green commit that the checkout does not lie above is no base, and one of which that is not known isn't either.
#[test]
fn a_green_night_counts_and_a_commit_from_elsewhere_does_not() {
    let runs = [
        (13, WORKFLOW, "failure", Did::Tested("failure")),
        (12, nightly_hold::NIGHTLY, "success", GOOD),
        (11, WORKFLOW, "success", GOOD),
    ];
    let (since, _) = asked(&mut server(&runs), &mut |_| Ok(true));
    assert_eq!(since.green, Some((sha(12), 12)));
    let (since, said) = asked(&mut server(&runs), &mut |c| Ok(c != sha(12)));
    assert_eq!((since.green, said.len()), (Some((sha(11), 11)), 0));
    let (since, said) = asked(&mut server(&runs), &mut |_| Err("git can't say".into()));
    assert_eq!((since.green.clone(), since.landings.len(), said.len()), (None, 0, 3), "{said:?}");
    assert!(since.reason().ends_with(": everything"), "{}", since.reason());
}

/// The page of a run names each landing that it tests, those too whose own run never began.
#[test]
fn a_run_names_the_landings_it_tests() {
    let mut f = server(&[
        (14, WORKFLOW, "", Did::Nothing),
        (13, WORKFLOW, "cancelled", Did::NeverBegan),
        (12, WORKFLOW, "failure", Did::Tested("failure")),
        (11, WORKFLOW, "success", GOOD),
    ]);
    let (since, _) = asked(&mut f, &mut |_| Ok(true));
    assert_eq!(
        since.words(),
        "Real Windows tests what changed since real Windows was last green (111111111, run 11). Landings since then, newest first:\n\
         - 444444444 landing 14\n- 333333333 landing 13\n- 222222222 landing 12"
    );
}

/// A landing that came while this run waited is not in its list, and its good run is no base.
#[test]
fn a_landing_above_the_tested_commit_is_not_named() {
    let runs = [
        (14, WORKFLOW, "success", GOOD),
        (13, WORKFLOW, "", Did::Nothing),
        (12, WORKFLOW, "", Did::Nothing),
        (11, WORKFLOW, "success", GOOD),
    ];
    let (since, said) = asked(&mut server(&runs), &mut |c| Ok(![sha(14), sha(13)].contains(&c.to_string())));
    assert_eq!(since.green, Some((sha(11), 11)));
    assert_eq!((since.landings, said.len()), (vec!["222222222 landing 12".to_string()], 0));
}

/// Nothing failed in a cancelled job, so nobody is asked for a fix, which `nightly-ack` would refuse. It is said instead.
#[test]
fn a_cancelled_job_is_not_known_and_asks_for_no_fix() {
    let red = |job: &str| nightly_hold::RedJob {
        job: job.into(),
        error: "why".into(),
    };
    let told = |red: Vec<nightly_hold::RedJob>, acks: &[(&str, Ack)]| {
        let mut f = server(&[(11, WORKFLOW, "failure", Did::Tested("failure"))]);
        let read = newest(&mut Client::new(&mut f, "https://gitea.invalid", "example/paddock", "t"));
        let newest = Nightly {
            red,
            ..read.unwrap().unwrap()
        };
        let acks = acks.iter().map(|(job, ack)| (job.to_string(), ack.clone())).collect();
        open_reds(Some(newest), &acks, &mut |_, _| Ok(false))
    };
    let (failed, cancelled) = (red("a"), red("crate (windows-latest) (cancelled: not measured)"));
    let why = told(vec![cancelled.clone()], &[]).unwrap_err();
    assert!(
        why.starts_with("run 11 did not test everything, because 1 of its jobs was cancelled: crate (windows-latest). The next run"),
        "{why}"
    );
    assert_eq!(
        told(vec![failed.clone(), cancelled.clone()], &[]),
        Ok(Some((11, 1))),
        "only the failed one asks"
    );
    let fix = Ack {
        commit: Some(sha(12)),
        run: Some(11),
        ..Ack::default()
    };
    assert_eq!(told(vec![failed.clone()], &[("a", fix.clone())]), Ok(None));
    assert!(told(vec![failed, cancelled], &[("a", fix)]).is_err());
}

/// A red stays in sight behind a landing that had nothing to do on Windows, until a good run follows or its fix is on its way.
#[test]
fn a_red_run_is_told_until_it_is_repaired() {
    let red = (11, WORKFLOW, "failure", Did::Tested("failure"));
    let told = |runs: &[(u64, &str, &str, Did)], acks: &[(&str, Ack)]| {
        let mut f = server(runs);
        let newest = newest(&mut Client::new(&mut f, "https://gitea.invalid", "example/paddock", "t"))?;
        let acks = acks.iter().map(|(job, ack)| (job.to_string(), ack.clone())).collect();
        open_reds(newest, &acks, &mut |_, _| Ok(false))
    };
    assert_eq!(told(&[red], &[]), Ok(Some((11, 1))));
    assert_eq!(told(&[(12, WORKFLOW, "success", Did::Nothing), red], &[]), Ok(Some((11, 1))));
    assert_eq!(told(&[(12, WORKFLOW, "", GOOD), red], &[]), Ok(Some((11, 1))), "one still goes");
    assert_eq!(told(&[(12, WORKFLOW, "success", GOOD), red], &[]), Ok(None));
    assert_eq!(told(&[], &[]), Ok(None));
    let night = |ended| (12, nightly_hold::NIGHTLY, ended, Did::Tested(ended));
    assert_eq!(told(&[night("success"), red], &[]), Ok(None), "a good night after it");
    assert_eq!(told(&[night("failure"), red], &[]), Ok(None), "the nightly tells its own red");
    let by_hand = |ended| (12, "nightly.yml by hand", ended, Did::Tested(ended));
    assert_eq!(
        told(&[by_hand("failure"), red], &[]),
        Ok(Some((11, 1))),
        "nobody else tells that one's red"
    );
    assert_eq!(told(&[by_hand("success"), red], &[]), Ok(None), "a good one started by hand");
    assert_eq!(
        told(&[red, (10, nightly_hold::NIGHTLY, "success", GOOD)], &[]),
        Ok(Some((11, 1))),
        "a night before it"
    );
    let unread = told(&[(12, WORKFLOW, "success", Did::Unread), red], &[]);
    assert!(unread.is_err(), "not known is neither red nor green: {unread:?}");
    let fix = Ack {
        commit: Some("f".repeat(40)),
        run: Some(11),
        ..Ack::branch("fix/x")
    };
    assert_eq!(told(&[red], &[(CRATES, fix)]), Ok(None));
}
