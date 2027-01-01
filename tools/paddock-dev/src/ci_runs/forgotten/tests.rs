// ci-runs-reader: a stand-in server answers for the runs in these tests; no verdict is read here
//! Run 15278, which the server forgot on 1 January 2027, and what is said of it.

use super::*;
use crate::ci_runs::replay::{FORGOTTEN_SHAPE, dir_of};
use crate::ci_runs::testutil::Fake;
use serde_json::json;

const MINUTE: i64 = 60 * 1_000_000;

fn us(time: &str) -> i64 {
    (ts(time).unwrap() * 1000.0) as i64
}

/// When its last job ended.
fn last() -> i64 {
    us("2027-01-01T04:48:06Z")
}

fn recorded() -> Vec<Value> {
    let text = std::fs::read(dir_of(FORGOTTEN_SHAPE).join("jobs-15278.json")).unwrap();
    serde_json::from_slice::<Value>(&text).unwrap()["jobs"].as_array().unwrap().clone()
}

#[test]
fn the_recorded_run_stands_still_and_one_change_makes_it_another_answer() {
    let still = Standing::Still {
        since: last(),
        waits: vec!["run page".into()],
    };
    assert_eq!(forgotten(&recorded(), last() + 6 * MINUTE), still);
    assert_eq!(
        forgotten(&recorded(), last() + 4 * MINUTE),
        Standing::No,
        "the next job may still come"
    );
    let ended = recorded().iter().position(|j| j["completed_at"] == "2027-01-01T04:48:06Z").unwrap();
    for status in ["queued", "in_progress", "pending", "a word of tomorrow", ""] {
        let mut jobs = recorded();
        jobs[ended]["status"] = json!(status);
        assert_eq!(forgotten(&jobs, last() + 60 * MINUTE), Standing::No, "{status:?}");
    }
    let only = |keep: &dyn Fn(&Value) -> bool| recorded().into_iter().filter(|j| keep(j)).collect::<Vec<_>>();
    let waits = only(&|j| j["status"] == "requested");
    let skipped = only(&|j| j["status"] == "requested" || j["conclusion"] == "skipped");
    assert!(waits.len() == 1 && skipped.len() > 1);
    for jobs in [waits, skipped] {
        let got = forgotten(&jobs, last() + 60 * MINUTE);
        assert!(matches!(&got, Standing::Unknown(why) if why.contains("end time")), "{got:?}");
    }
    assert_eq!(forgotten(&[], last()), Standing::No);
}

/// The run that `https://gitea.invalid` lists with this number, time and end.
fn listed(id: u64, made: &str, conclusion: &str) -> Value {
    let status = if conclusion.is_empty() { "in_progress" } else { "completed" };
    json!({"id": id, "path": "ci.yml@refs/heads/x", "event": "push", "status": status, "conclusion": conclusion, "created_at": made})
}

/// 15276 ended before the others stopped. 15284 was made and ended after it: the server works again.
fn after(more: &[(u64, &str, &str)]) -> Vec<RunInfo> {
    let old = [(15276, "2027-01-01T04:30:00Z", "success"), (15279, "2027-01-01T04:50:00Z", "")];
    old.iter()
        .chain(more)
        .map(|(id, made, end)| RunInfo::from_json(&listed(*id, made, end)))
        .collect()
}

const GREEN: (u64, &str, &str) = (15284, "2027-01-01T05:20:00Z", "success");

#[test]
fn the_server_works_again_only_when_a_later_run_has_ended() {
    assert!(!works_since(&after(&[]), last()));
    assert!(works_since(&after(&[GREEN]), last()));
    assert!(works_since(&after(&[(15284, GREEN.1, "failure")]), last()));
    for end in ["cancelled", "skipped", ""] {
        assert!(!works_since(&after(&[(15284, GREEN.1, end)]), last()), "{end}");
    }
}

#[test]
fn what_the_server_is_as_a_table() {
    let (pass, ill) = (Healthz::Pass, Healthz::Fails(vec!["cache"]));
    let forgot = |runs: &[u64], works| CiServer::Forgot {
        runs: runs.to_vec(),
        works,
    };
    for (standing, health, works, want) in [
        (&[][..], &pass, false, CiServer::Well),
        (&[], &ill, true, CiServer::Ill(vec!["cache"])),
        (&[15282, 15278], &ill, true, CiServer::Ill(vec!["cache"])),
        (&[15282, 15278], &pass, true, forgot(&[15282, 15278], true)),
        (&[15278], &pass, false, forgot(&[15278], false)),
    ] {
        assert_eq!(server_state(standing.to_vec(), health, works), Ok(want));
    }
    let unknown = server_state(vec![15278], &Healthz::Unknown("HTTP 404".into()), true).unwrap_err();
    assert!(unknown.contains("HTTP 404") && unknown.ends_with(": 1"), "{unknown}");
}

/// The server of 1 January with 15278 and the run that is newest.
#[test]
fn the_server_is_asked_about_each_old_run_and_no_other() {
    let asked = |newest: &[(u64, &str, &str)], now: i64| {
        let mut f = served(newest);
        let state = server(
            &mut Client::new(&mut f, "https://gitea.invalid", "example/paddock", "t"),
            &Healthz::Pass,
            now,
        );
        (state, f.requested().iter().filter(|u| u.contains("/jobs")).count())
    };
    let still = (15278, "2027-01-01T04:43:48Z", "");
    let late = last() + 60 * MINUTE;
    let forgot = |works| Ok(CiServer::Forgot { runs: vec![15278], works });
    assert_eq!(asked(&[GREEN, still], late), (forgot(true), 1));
    assert_eq!(asked(&[still], late), (forgot(false), 1));
    assert_eq!(asked(&[still], us("2027-01-01T04:46:00Z")), (Ok(CiServer::Well), 0));
    // The jobs of 15279 can't be read: how the server is, is not known.
    let (state, _) = asked(&[(15279, "2027-01-01T04:50:00Z", ""), still], late);
    assert!(state.as_ref().is_err_and(|why| why.contains("15279")), "{state:?}");
}

const API: &str = "https://gitea.invalid/api/v1/repos/example/paddock/actions";

/// The recorded run on a server whose newest runs are these.
fn served(newest: &[(u64, &str, &str)]) -> Fake {
    let mut f = Fake::from_dir(&dir_of(FORGOTTEN_SHAPE), "example/paddock");
    let runs: Vec<Value> = newest.iter().map(|(id, made, end)| listed(*id, made, end)).collect();
    f.json(
        &format!("{API}/runs?limit=50&page=1"),
        json!({"total_count": runs.len(), "workflow_runs": runs}),
    );
    f
}

fn run_15278(f: &mut Fake) -> RunInfo {
    Client::new(f, "https://gitea.invalid", "example/paddock", "t")
        .run(15278)
        .unwrap()
        .unwrap()
}

#[test]
fn whoever_waits_is_told_what_to_do() {
    let told_at = |f: &mut Fake, now: i64| {
        let run = run_15278(f);
        told(&mut Client::new(f, "https://gitea.invalid", "example/paddock", "t"), &run, now)
    };
    let late = last() + 60 * MINUTE;
    let begin = "Run 15278 stands still since 04:48 UTC: the server didn't start \"run page\", and no other job is queued or running. ";
    let first = told_at(&mut served(&[(15276, "2027-01-01T04:30:00Z", "success")]), late).unwrap();
    assert_eq!(
        first,
        format!(
            "{begin}Not known yet whether the server starts any waiting job. If a part of it is said to fail, its repair comes first. Then start one small run, `./dev ci run-test` on Linux. If it ends, end this one: `./dev ci cancel 15278 --force`. If it stands still too, tell the user: save Gitea's log, then restart Gitea."
        )
    );
    let second = told_at(&mut served(&[GREEN]), late).unwrap();
    assert_eq!(
        second,
        format!("{begin}The server works again. End it: `./dev ci cancel 15278 --force`. It then counts as cancelled, not as passed.")
    );
    // The newest runs can't be read: whether the server works is not known, and the reason is said.
    let mut f = served(&[GREEN]);
    f.json(&format!("{API}/runs?limit=50&page=1"), json!("no list"));
    let said = told_at(&mut f, late).unwrap();
    assert!(said.starts_with(&first), "{said}");
    assert!(said.contains(" The newest runs could not be read: "), "{said}");
    // A list that is cut says "not known", and a young run costs no question.
    let mut f = served(&[GREEN]);
    f.cut_jobs(15278);
    let said = told_at(&mut f, late).unwrap();
    assert!(said.contains("is not known: its jobs could not be read"), "{said}");
    let mut f = served(&[GREEN]);
    assert_eq!(told_at(&mut f, us("2027-01-01T04:47:00Z")), None);
    assert!(!f.requested().iter().any(|u| u.contains("/jobs")), "{:?}", f.requested());
}
