//! Each decision of `./dev land` from fakes (user decision 758): main moved or not, a verdict reused or not, rule 54's gates decided up
//! front, a red that stops, an infrastructure fault rerun once, the queue's order, and the refusals.

use super::events::Events;
use super::*;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

const MAIN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MAIN2: &str = "cccccccccccccccccccccccccccccccccccccccc";
const HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const MERGED: &str = "dddddddddddddddddddddddddddddddddddddddd";

/// A scripted world. Each list is answered in order and its last answer repeats; `calls` records every step with its arguments.
struct Fake {
    mains: VecDeque<String>,
    heads: VecDeque<String>,
    /// The (head, main) pairs where the head holds main.
    holds: Vec<(String, String)>,
    merge: Result<Merge, String>,
    merge_check: Result<(), String>,
    push_check: Result<(), String>,
    /// What numbering the NEW- rules answers (`None`: nothing to number, the head stays).
    numbering: Option<Result<Numbering, String>>,
    ci: VecDeque<CiState>,
    faults: VecDeque<Faults>,
    dispatch: Result<u64, String>,
    /// The red run a failed-only round would rerun (decision 759), when one is due.
    round_due: Option<Due>,
    /// Whether the head differs from the red run's commit only by merges of main.
    only_main: bool,
    /// What each look at the quiet window says (`Some`: inside it, why).
    window: VecDeque<Result<Option<String>, String>>,
    /// The tools the steps ran since the last look (as the real ports name them).
    tools: Vec<String>,
    /// Whether each failed-only round ended green.
    round_green: VecDeque<bool>,
    gates: Gates,
    rule54: Rule54,
    held: Held,
    remote: Option<String>,
    pushed: Option<String>,
    calls: Vec<String>,
}

impl Default for Fake {
    fn default() -> Fake {
        Fake {
            mains: VecDeque::from([MAIN.to_string()]),
            heads: VecDeque::from([HEAD.to_string()]),
            holds: vec![
                (HEAD.into(), MAIN.into()),
                (MERGED.into(), MAIN.into()),
                (MERGED.into(), MAIN2.into()),
            ],
            merge: Ok(Merge::Made(MERGED.into())),
            merge_check: Ok(()),
            push_check: Ok(()),
            numbering: None,
            ci: VecDeque::from([CiState::Green { run: 7 }]),
            faults: VecDeque::new(),
            dispatch: Ok(9),
            round_due: None,
            only_main: false,
            window: VecDeque::from([Ok(None)]),
            tools: Vec::new(),
            round_green: VecDeque::from([true]),
            gates: Gates::On,
            rule54: Rule54::Held("shell-demo: green".into()),
            held: Held::Landable,
            remote: None,
            pushed: None,
            calls: Vec::new(),
        }
    }
}

fn next<T: Clone>(q: &mut VecDeque<T>) -> T {
    if q.len() > 1 {
        q.pop_front().unwrap()
    } else {
        q.front().cloned().unwrap()
    }
}

impl Ports for Fake {
    fn fetch(&mut self) -> Result<String, String> {
        self.calls.push("fetch".into());
        Ok(next(&mut self.mains))
    }
    fn head(&mut self, branch: &str) -> Result<String, String> {
        self.calls.push(format!("head {branch}"));
        Ok(next(&mut self.heads))
    }
    fn holds(&mut self, head: &str, main: &str) -> Result<bool, String> {
        Ok(self.holds.iter().any(|(h, m)| h == head && m == main))
    }
    fn prepare(&mut self, branch: &str, head: &str) -> Result<(), String> {
        self.calls.push(format!("prepare {branch} {}", &head[..1]));
        Ok(())
    }
    fn merge_main(&mut self, _: &str, main: &str) -> Result<Merge, String> {
        self.calls.push(format!("merge {}", &main[..1]));
        self.merge.clone()
    }
    fn merge_check(&mut self, _: &str) -> Result<(), String> {
        self.calls.push("merge-check".into());
        self.merge_check.clone()
    }
    fn number_rules(&mut self, _: &str, head: &str) -> Result<Numbering, String> {
        self.calls.push(format!("number-rules {}", &head[..1]));
        self.numbering.clone().unwrap_or_else(|| {
            Ok(Numbering {
                head: head.to_string(),
                assigned: Vec::new(),
            })
        })
    }
    fn push_check(&mut self, _: &str) -> Result<(), String> {
        self.calls.push("push-check".into());
        self.tools.push("main's tool m1".into());
        self.tools.push("the merged tree's tool t1".into());
        self.push_check.clone()
    }
    fn push_branch(&mut self, branch: &str, head: &str) -> Result<(), String> {
        self.calls.push(format!("push-branch {branch} {}", &head[..1]));
        Ok(())
    }
    fn ci_state(&mut self, _: &str) -> CiState {
        self.calls.push("verdict".into());
        next(&mut self.ci)
    }
    fn dispatch(&mut self, branch: &str, _: &str) -> Result<u64, String> {
        self.calls.push(format!("dispatch {branch}"));
        self.dispatch.clone()
    }
    fn wait(&mut self, run: u64) -> Result<(), String> {
        self.calls.push(format!("wait {run}"));
        Ok(())
    }
    fn failed_first(&mut self, branch: &str, _: &str) -> Result<Option<Due>, String> {
        self.calls.push(format!("failed-first {branch}"));
        Ok(self.round_due.clone())
    }
    fn quiet_window(&mut self) -> Result<Option<String>, String> {
        self.calls.push("window".into());
        next(&mut self.window)
    }
    fn only_main_merges(&mut self, from: &str, to: &str) -> Result<bool, String> {
        self.calls.push(format!("only-main {} {}", &from[..1], &to[..1]));
        Ok(self.only_main)
    }
    fn dispatch_round(&mut self, branch: &str, _: &str, since: u64) -> Result<u64, String> {
        self.calls.push(format!("round {branch} since {since}"));
        Ok(11)
    }
    fn run_green(&mut self, run: u64) -> Result<bool, String> {
        self.calls.push(format!("green? {run}"));
        Ok(next(&mut self.round_green))
    }
    fn faults(&mut self, run: u64) -> Faults {
        self.calls.push(format!("faults {run}"));
        next(&mut self.faults)
    }
    fn rerun(&mut self, run: u64) -> Result<(), String> {
        self.calls.push(format!("rerun {run}"));
        Ok(())
    }
    fn rule54_gates(&mut self, _: &str, _: &str, run: u64) -> Result<Gates, String> {
        self.calls.push(format!("gates {run}"));
        self.tools.push("the merged tree's tool t1".into());
        Ok(self.gates)
    }
    fn rule54(&mut self, _: &str, _: &str, gates: Gates) -> Rule54 {
        self.calls.push(format!("rule54 {gates:?}"));
        self.tools.push("the merged tree's tool t1".into());
        self.rule54.clone()
    }
    fn landing_held(&mut self, head: &str) -> Held {
        self.calls.push(format!("landing-held {}", &head[..1]));
        self.tools.push("the merged tree's tool t1".into());
        self.held.clone()
    }
    fn push_main(&mut self, head: &str, _: &str) -> Result<(), String> {
        self.calls.push(format!("push-main {}", &head[..1]));
        self.pushed = Some(head.to_string());
        Ok(())
    }
    fn remote_main(&mut self) -> Result<String, String> {
        self.calls.push("ls-remote".into());
        Ok(self.remote.clone().or_else(|| self.pushed.clone()).unwrap_or_else(|| MAIN.into()))
    }
    fn fix_items(&mut self, _: &str, run: u64) -> Result<String, String> {
        self.calls.push(format!("fix-items {run}"));
        Ok(format!("run {run} is plain green: no fix items"))
    }
    fn clean(&mut self, branch: &str) -> Result<String, String> {
        self.calls.push(format!("clean {branch}"));
        Ok("dropped 1".into())
    }
    fn leftovers(&mut self, branch: &str) -> Result<Vec<String>, String> {
        Ok(vec![format!("refs/heads/{branch}")])
    }
    fn take_tools(&mut self) -> Vec<String> {
        std::mem::take(&mut self.tools)
    }
}

/// An event writer with a clock that moves one second a call, and its console lines.
fn events() -> (Events, Rc<RefCell<Vec<String>>>) {
    let t = Rc::new(RefCell::new(1_797_000_000_000_000u64));
    let console = Rc::new(RefCell::new(Vec::new()));
    let c = console.clone();
    let ev = Events::new(
        "land-test".into(),
        Box::new(move || {
            let mut v = t.borrow_mut();
            *v += 1_000_000;
            *v
        }),
        None,
        Box::new(move |l: &str| c.borrow_mut().push(l.to_string())),
    );
    (ev, console)
}

fn land(f: &mut Fake) -> Ended {
    let (mut ev, _) = events();
    land_one(f, &mut ev, "fix/x")
}

fn has(f: &Fake, call: &str) -> bool {
    f.calls.iter().any(|c| c == call)
}

fn stopped_at(e: &Ended) -> Option<(Step, StopKind)> {
    match e {
        Ended::Stopped { step, kind, .. } => Some((*step, *kind)),
        _ => None,
    }
}

#[test]
fn a_branch_that_holds_main_reuses_its_green_run_and_lands_without_a_merge_or_a_new_run() {
    let mut f = Fake::default();
    let e = land(&mut f);
    assert!(
        matches!(&e, Ended::Landed { run: 7, merged: false, sha, .. } if sha == HEAD),
        "{e:?}"
    );
    assert_eq!(
        f.calls,
        [
            "fetch",
            "head fix/x",
            "prepare fix/x b",
            "number-rules b",
            "verdict",
            "gates 7",
            "rule54 On",
            "landing-held b",
            "fetch",
            "push-main b",
            "ls-remote",
            "fix-items 7",
            "clean fix/x"
        ]
    );
}

#[test]
fn a_branch_that_lacks_main_is_merged_checked_with_mains_tool_pushed_and_given_one_full_run() {
    let mut f = Fake {
        mains: VecDeque::from([MAIN2.to_string()]),
        ci: VecDeque::from([CiState::NoRun("no run".into()), CiState::Green { run: 9 }]),
        ..Fake::default()
    };
    let e = land(&mut f);
    assert!(
        matches!(&e, Ended::Landed { run: 9, merged: true, sha, .. } if sha == MERGED),
        "{e:?}"
    );
    let order: Vec<&str> = f.calls.iter().map(String::as_str).collect();
    let pos = |c: &str| {
        order
            .iter()
            .position(|x| *x == c)
            .unwrap_or_else(|| panic!("{c} missing: {order:?}"))
    };
    assert!(pos("merge c") < pos("merge-check") && pos("merge-check") < pos("push-check"));
    assert!(pos("push-check") < pos("push-branch fix/x d") && pos("push-branch fix/x d") < pos("dispatch fix/x"));
    assert!(pos("dispatch fix/x") < pos("wait 9") && pos("wait 9") < pos("gates 9"));
    assert_eq!(f.calls.iter().filter(|c| c.starts_with("dispatch")).count(), 1, "one full run");
}

#[test]
fn a_branch_already_in_main_is_reported_and_the_queue_goes_on_without_touching_it() {
    // Main moved to (or past) the branch's head: it landed earlier.
    let mut f = Fake {
        heads: VecDeque::from([MAIN.to_string(), HEAD.to_string()]),
        ..Fake::default()
    };
    f.holds.push((MAIN.into(), MAIN.into()));
    let (mut ev, _) = events();
    let out = land_queue(&mut f, &mut ev, &["old".to_string(), "new".to_string()], false);
    assert!(
        matches!(&out[0], Ended::AlreadyLanded { branch, sha } if branch == "old" && sha == MAIN),
        "{out:?}"
    );
    assert!(matches!(&out[1], Ended::Landed { branch, .. } if branch == "new"), "{out:?}");
    assert!(!has(&f, "prepare old a"), "nothing is made for a landed branch: {:?}", f.calls);
}

#[test]
fn a_run_of_the_head_still_going_is_waited_on_never_dispatched_again() {
    let mut f = Fake {
        ci: VecDeque::from([CiState::Running { run: 5 }, CiState::Green { run: 5 }]),
        ..Fake::default()
    };
    assert!(matches!(land(&mut f), Ended::Landed { run: 5, .. }));
    assert!(has(&f, "wait 5") && !f.calls.iter().any(|c| c.starts_with("dispatch")));
}

#[test]
fn a_real_red_stops_with_its_job_error_and_link_and_touches_nothing_more() {
    let mut f = Fake {
        ci: VecDeque::from([CiState::Red {
            run: 7,
            reason: "red".into(),
        }]),
        faults: VecDeque::from([Faults::Real {
            job: "crate (ubuntu-latest)".into(),
            error: "test x failed".into(),
            url: "https://gitea.invalid/r/7/jobs/1".into(),
        }]),
        ..Fake::default()
    };
    let e = land(&mut f);
    assert_eq!(stopped_at(&e), Some((Step::Verdict, StopKind::Red)), "{e:?}");
    let Ended::Stopped { why, .. } = &e else { unreachable!() };
    assert!(
        why.contains("crate (ubuntu-latest)") && why.contains("test x failed") && why.contains("/jobs/1"),
        "{why}"
    );
    for never in ["rerun 7", "gates 7", "landing-held b", "push-main b"] {
        assert!(!has(&f, never), "{never} after a red: {:?}", f.calls);
    }
}

#[test]
fn an_infrastructure_fault_is_rerun_once_and_a_second_one_stops() {
    let red = || CiState::Red {
        run: 7,
        reason: "red".into(),
    };
    let infra = || Faults::Infra(vec!["the artifact upload timed out".into()]);
    let mut f = Fake {
        ci: VecDeque::from([red(), CiState::Green { run: 7 }]),
        faults: VecDeque::from([infra()]),
        ..Fake::default()
    };
    assert!(matches!(land(&mut f), Ended::Landed { run: 7, .. }));
    assert!(has(&f, "rerun 7") && has(&f, "wait 7"));
    // Red on infrastructure again after the one rerun: stop, no second rerun.
    let mut f = Fake {
        ci: VecDeque::from([red()]),
        faults: VecDeque::from([infra()]),
        ..Fake::default()
    };
    let e = land(&mut f);
    assert_eq!(stopped_at(&e), Some((Step::Rerun, StopKind::Red)), "{e:?}");
    assert_eq!(f.calls.iter().filter(|c| c.starts_with("rerun")).count(), 1);
    assert!(!has(&f, "push-main b"));
}

#[test]
fn rule_54_runs_once_with_the_gates_decided_before_it_from_the_counting_run() {
    for gates in [Gates::On, Gates::Off] {
        let mut f = Fake { gates, ..Fake::default() };
        assert!(matches!(land(&mut f), Ended::Landed { .. }));
        assert_eq!(f.calls.iter().filter(|c| c.starts_with("rule54")).count(), 1, "{:?}", f.calls);
        assert!(
            has(&f, &format!("rule54 {gates:?}")),
            "the decided gates are the ones run: {:?}",
            f.calls
        );
        let (g, r) = (
            f.calls.iter().position(|c| c == "gates 7").unwrap(),
            f.calls.iter().position(|c| c.starts_with("rule54")).unwrap(),
        );
        assert!(g < r, "decided up front");
    }
    for (rule54, kind) in [
        (Rule54::Red("pitcrew: red".into()), StopKind::Red),
        (Rule54::NotMeasured("no run".into()), StopKind::NotMeasured),
    ] {
        let mut f = Fake { rule54, ..Fake::default() };
        assert_eq!(stopped_at(&land(&mut f)), Some((Step::Rule54, kind)));
        assert!(!has(&f, "landing-held b") && !has(&f, "push-main b"));
    }
}

#[test]
fn nothing_lands_unless_landing_held_says_so_and_ls_remote_confirms_it() {
    for (held, kind) in [
        (Held::Refused("ci red".into()), StopKind::Refused),
        (Held::NotHeld("no record".into()), StopKind::NotMeasured),
    ] {
        let mut f = Fake { held, ..Fake::default() };
        assert_eq!(stopped_at(&land(&mut f)), Some((Step::LandingHeld, kind)));
        assert!(!f.calls.iter().any(|c| c.starts_with("push-main")), "{:?}", f.calls);
    }
    let mut f = Fake {
        remote: Some(MAIN.into()),
        ..Fake::default()
    };
    let e = land(&mut f);
    assert_eq!(stopped_at(&e), Some((Step::Confirm, StopKind::NotMeasured)), "{e:?}");
    assert!(
        !has(&f, "fix-items 7") && !has(&f, "clean fix/x"),
        "no after-landing step on an unconfirmed main"
    );
}

#[test]
fn a_conflict_a_merge_finding_or_a_red_push_check_stops_before_anything_is_pushed() {
    let lacks = || Fake {
        mains: VecDeque::from([MAIN2.to_string()]),
        ..Fake::default()
    };
    let cases: [(Fake, Step); 3] = [
        (
            Fake {
                merge: Err("git merge refused: not something we can merge".into()),
                ..lacks()
            },
            Step::MergeMain,
        ),
        (
            Fake {
                merge_check: Err("Hunks dropped".into()),
                ..lacks()
            },
            Step::MergeCheck,
        ),
        (
            Fake {
                push_check: Err("clippy red".into()),
                ..lacks()
            },
            Step::PushCheck,
        ),
    ];
    for (mut f, step) in cases {
        assert_eq!(stopped_at(&land(&mut f)), Some((step, StopKind::Red)));
        assert!(
            !f.calls.iter().any(|c| c.starts_with("push-") && c != "push-check"),
            "{:?}",
            f.calls
        );
        assert!(!f.calls.iter().any(|c| c.starts_with("dispatch")));
    }
}

#[test]
fn a_main_that_moved_while_the_branch_was_tested_is_merged_and_tested_again() {
    // Main is MAIN when the round starts and MAIN2 right before the push: the head lacks it, so a second round merges MAIN2.
    let mut f = Fake {
        mains: VecDeque::from([MAIN.to_string(), MAIN2.to_string()]),
        ci: VecDeque::from([
            CiState::Green { run: 7 },
            CiState::NoRun("new head".into()),
            CiState::Green { run: 9 },
        ]),
        ..Fake::default()
    };
    let e = land(&mut f);
    assert!(
        matches!(&e, Ended::Landed { run: 9, merged: true, sha, .. } if sha == MERGED),
        "{e:?}"
    );
    assert!(has(&f, "merge c") && has(&f, "dispatch fix/x"));
    assert_eq!(f.calls.iter().filter(|c| c.starts_with("push-main")).count(), 1);
}

#[test]
fn a_dispatched_run_the_reader_still_cannot_find_is_not_measured_and_never_dispatched_twice() {
    let mut f = Fake {
        ci: VecDeque::from([CiState::NoRun("none".into())]),
        ..Fake::default()
    };
    assert_eq!(stopped_at(&land(&mut f)), Some((Step::Verdict, StopKind::NotMeasured)));
    assert_eq!(f.calls.iter().filter(|c| c.starts_with("dispatch")).count(), 1);
}

#[test]
fn a_queue_lands_in_the_given_order_and_stops_at_the_first_branch_that_does_not_land() {
    struct Named(Fake);
    let mut f = Named(Fake::default());
    let (mut ev, _) = events();
    let out = land_queue(&mut f.0, &mut ev, &["a".to_string(), "b".to_string()], false);
    let landed: Vec<&str> = out
        .iter()
        .filter_map(|e| match e {
            Ended::Landed { branch, .. } => Some(branch.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(landed, ["a", "b"]);
    let heads: Vec<&String> = f.0.calls.iter().filter(|c| c.starts_with("head")).collect();
    assert_eq!(heads, ["head a", "head b"], "in order, each from a fresh fetch");
    // A red first branch: the second is not touched.
    let mut f = Fake {
        held: Held::Refused("red".into()),
        ..Fake::default()
    };
    let out = land_queue(&mut f, &mut ev, &["a".to_string(), "b".to_string()], false);
    assert_eq!(out.len(), 1);
    assert!(!has(&f, "head b"), "{:?}", f.calls);
}

#[test]
fn a_dry_run_reads_only_and_says_the_plan() {
    let mut f = Fake {
        mains: VecDeque::from([MAIN2.to_string()]),
        ..Fake::default()
    };
    let (mut ev, _) = events();
    let out = land_queue(&mut f, &mut ev, &["a".to_string()], true);
    let Ended::Planned { lines, .. } = &out[0] else { panic!("{out:?}") };
    assert!(lines.iter().any(|l| l.contains("lacks main")), "{lines:?}");
    for write in [
        "prepare",
        "merge",
        "push",
        "dispatch",
        "rerun",
        "rule54",
        "clean",
        "fix-items",
        "wait",
    ] {
        assert!(!f.calls.iter().any(|c| c.starts_with(write)), "{write} in a dry run: {:?}", f.calls);
    }
}

#[test]
fn every_step_has_a_start_and_an_end_event_with_one_id_and_utc_times() {
    let mut f = Fake {
        mains: VecDeque::from([MAIN2.to_string()]),
        ci: VecDeque::from([CiState::NoRun("none".into()), CiState::Green { run: 9 }]),
        ..Fake::default()
    };
    let (mut ev, console) = events();
    land_one(&mut f, &mut ev, "fix/x");
    let parsed: Vec<serde_json::Value> = ev.lines().iter().map(|l| serde_json::from_str(l).unwrap()).collect();
    let starts: Vec<&str> = parsed
        .iter()
        .filter(|v| v["Event"] == "start")
        .map(|v| v["EventId"].as_str().unwrap())
        .collect();
    let ends: Vec<&str> = parsed
        .iter()
        .filter(|v| v["Event"] == "end")
        .map(|v| v["EventId"].as_str().unwrap())
        .collect();
    assert!(starts.len() >= 12, "{starts:?}");
    assert_eq!(starts, ends, "each start ends, in order, with the same id");
    assert!(parsed.iter().all(|v| v["@t"].as_str().is_some_and(|t| t.ends_with('Z'))), "UTC");
    assert!(parsed.iter().all(|v| v["SessionId"] == "land-test"), "one correlation id");
    let ended_with_outcome = parsed
        .iter()
        .filter(|v| v["Event"] == "end")
        .all(|v| v["Outcome"].is_string() && v["DurationMs"].is_u64());
    assert!(ended_with_outcome);
    assert!(
        console.borrow().iter().any(|l| l.contains("dispatch start")),
        "{:?}",
        console.borrow()
    );
    // A stopped step still ends, as failed.
    let mut f = Fake {
        held: Held::Refused("red".into()),
        ..Fake::default()
    };
    let (mut ev, _) = events();
    land_one(&mut f, &mut ev, "fix/x");
    let last_end: serde_json::Value = ev
        .lines()
        .iter()
        .rev()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
        .find(|v| v["Event"] == "end")
        .unwrap();
    assert_eq!(
        (last_end["Step"].as_str(), last_end["Outcome"].as_str()),
        (Some("landing-held"), Some("failed"))
    );
}

/// User decision 759: after a red landing run, the fixed head gets a failed-only round first (`since_run` = the red run), and only when
/// that round is green the full run that counts (ER-8: the full green run on the exact commit stays required).
#[test]
fn after_a_red_landing_run_a_failed_only_round_goes_first_then_the_full_run() {
    let mut f = Fake {
        ci: VecDeque::from([CiState::NoRun("a new head after a fix".into()), CiState::Green { run: 9 }]),
        round_due: Some(red7()),
        ..Fake::default()
    };
    let e = land(&mut f);
    assert!(matches!(&e, Ended::Landed { run: 9, .. }), "{e:?}");
    let order: Vec<&str> = f.calls.iter().map(String::as_str).collect();
    let pos = |c: &str| {
        order
            .iter()
            .position(|x| *x == c)
            .unwrap_or_else(|| panic!("{c} missing: {order:?}"))
    };
    assert!(pos("round fix/x since 7") < pos("wait 11") && pos("wait 11") < pos("green? 11"));
    assert!(
        pos("green? 11") < pos("dispatch fix/x"),
        "the full run only after the round is green"
    );
    // A red round stops: no full run, nothing pushed.
    let mut f = Fake {
        ci: VecDeque::from([CiState::NoRun("new head".into())]),
        round_due: Some(red7()),
        round_green: VecDeque::from([false]),
        faults: VecDeque::from([Faults::Real {
            job: "crate (ubuntu-latest)".into(),
            error: "still failing".into(),
            url: "u".into(),
        }]),
        ..Fake::default()
    };
    let e = land(&mut f);
    assert_eq!(stopped_at(&e), Some((Step::Round, StopKind::Red)), "{e:?}");
    assert!(
        !f.calls.iter().any(|c| c.starts_with("dispatch")) && !has(&f, "push-main b"),
        "{:?}",
        f.calls
    );
    // Positive control: with no red run before it, the full run goes at once, with no round.
    let mut f = Fake {
        ci: VecDeque::from([CiState::NoRun("first run".into()), CiState::Green { run: 9 }]),
        ..Fake::default()
    };
    assert!(matches!(land(&mut f), Ended::Landed { run: 9, .. }));
    assert!(!f.calls.iter().any(|c| c.starts_with("round")), "{:?}", f.calls);
}

/// User decision 772 b (land-20261218142507-50339: fix/one-held-lock conflicted with main in two files and the six branches after it were
/// never started): a conflict with main skips only that branch, with its next step, and the queue goes on; a red still stops everything.
#[test]
fn a_conflict_with_main_skips_only_that_branch_and_the_queue_goes_on() {
    let mut f = Fake {
        mains: VecDeque::from([MAIN2.to_string()]),
        merge: Ok(Merge::Conflict("crates/paddock-env/src/lib.rs".into())),
        ..Fake::default()
    };
    // The second branch already holds main, so it needs no merge.
    f.heads = VecDeque::from([HEAD.to_string(), MERGED.to_string()]);
    let (mut ev, _) = events();
    let out = land_queue(&mut f, &mut ev, &["a".to_string(), "b".to_string()], false);
    assert_eq!(out.len(), 2, "{out:?}");
    match &out[0] {
        Ended::Skipped { branch, why, next, .. } => {
            assert_eq!(branch, "a");
            assert!(why.contains("crates/paddock-env/src/lib.rs"), "{why}");
            assert!(next.contains("merge origin/main in its own worktree"), "{next}");
        }
        e => panic!("not skipped: {e:?}"),
    }
    assert!(matches!(&out[1], Ended::Landed { branch, .. } if branch == "b"), "{out:?}");
    assert!(
        !f.calls.iter().any(|c| c == "merge-check" || c.starts_with("push-branch a")),
        "nothing more for the skipped branch: {:?}",
        f.calls
    );
    let skip_end = ev
        .lines()
        .iter()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
        .find(|v| v["Event"] == "end" && v["Step"] == "merge-main")
        .unwrap();
    assert_eq!(skip_end["Outcome"], "skipped", "{skip_end}");
    // Control: a red stops the queue (the second branch is not started).
    let mut f = Fake {
        held: Held::Refused("red".into()),
        ..Fake::default()
    };
    let out = land_queue(&mut f, &mut ev, &["a".to_string(), "b".to_string()], false);
    assert_eq!(out.len(), 1);
}

fn red7() -> Due {
    Due {
        run: 7,
        head: MAIN.to_string(),
    }
}

/// A failed-only round reruns what failed on a commit with a change of its own. When the head differs from the red run's commit only by
/// merges of main (the reading rule 54's member records use), the red run's failures are not the branch's to prove fixed again: the full
/// run goes at once. Any other head keeps ER-10's failed-first round.
#[test]
fn no_failed_only_round_when_only_a_merge_of_main_changed_the_head() {
    let mut f = Fake {
        ci: VecDeque::from([CiState::NoRun("a new head after a merge of main".into()), CiState::Green { run: 9 }]),
        round_due: Some(red7()),
        only_main: true,
        ..Fake::default()
    };
    let (mut ev, _) = events();
    let e = land_one(&mut f, &mut ev, "fix/x");
    assert!(matches!(&e, Ended::Landed { run: 9, .. }), "{e:?}");
    assert!(has(&f, "only-main a b"), "the red run's commit against the head: {:?}", f.calls);
    assert!(!f.calls.iter().any(|c| c.starts_with("round")), "{:?}", f.calls);
    assert_eq!(f.calls.iter().filter(|c| c.starts_with("dispatch")).count(), 1);
    assert!(
        ev.lines().iter().any(|l| l.contains("only by merges of main")),
        "the decision is logged"
    );
    // Control: a head with a change of its own keeps the round.
    let mut f = Fake {
        ci: VecDeque::from([CiState::NoRun("a fix".into()), CiState::Green { run: 9 }]),
        round_due: Some(red7()),
        ..Fake::default()
    };
    assert!(matches!(land(&mut f), Ended::Landed { run: 9, .. }));
    assert!(has(&f, "round fix/x since 7"), "{:?}", f.calls);
}

/// A dispatch starts nothing inside the quiet window (default 20:15 to 22:30 UTC, 04:15 to 06:30 at UTC+8, around the nightly): the
/// queue stops between branches, never in the middle of a landing, and says when to go on.
#[test]
fn inside_the_quiet_window_the_queue_stops_between_branches_never_mid_landing() {
    let inside = || Ok(Some("it is 20:20 UTC, inside the quiet window 20:15 to 22:30 UTC".to_string()));
    // Outside for the first branch, inside before the second: the first lands whole, the second is not started.
    let mut f = Fake {
        window: VecDeque::from([Ok(None), inside()]),
        ..Fake::default()
    };
    let (mut ev, _) = events();
    let out = land_queue(&mut f, &mut ev, &["a".to_string(), "b".to_string()], false);
    assert!(matches!(&out[0], Ended::Landed { branch, .. } if branch == "a"), "{out:?}");
    assert_eq!(out.len(), 2, "{out:?}");
    match &out[1] {
        Ended::Stopped {
            branch, step, kind, next, ..
        } => {
            assert_eq!((branch.as_str(), *step, *kind), ("b", Step::QuietWindow, StopKind::Held));
            assert!(next.contains("after"), "{next}");
        }
        e => panic!("{e:?}"),
    }
    assert!(!has(&f, "head b"), "nothing of b was touched: {:?}", f.calls);
    // Inside the window in the middle of a landing (before its dispatch): the landing goes on, and it is logged.
    let mut f = Fake {
        window: VecDeque::from([Ok(None), inside()]),
        ci: VecDeque::from([CiState::NoRun("none".into()), CiState::Green { run: 9 }]),
        ..Fake::default()
    };
    let (mut ev, _) = events();
    let out = land_queue(&mut f, &mut ev, &["a".to_string()], false);
    assert!(matches!(&out[0], Ended::Landed { run: 9, .. }), "{out:?}");
    assert!(ev.lines().iter().any(|l| l.contains("mid-landing")), "logged");
    // A window setting that cannot be read is not measured: nothing starts.
    let mut f = Fake {
        window: VecDeque::from([Err("paddock.landQuietWindow is \"x\"".to_string())]),
        ..Fake::default()
    };
    let out = land_queue(&mut f, &mut ev, &["a".to_string()], false);
    assert!(
        matches!(
            &out[0],
            Ended::Stopped {
                step: Step::QuietWindow,
                kind: StopKind::NotMeasured,
                ..
            }
        ),
        "{out:?}"
    );
}

#[test]
fn the_quiet_window_setting_parses_wraps_midnight_and_holds_the_nightly() {
    assert_eq!(parse_window(DEFAULT_QUIET_WINDOW_UTC), Ok((20 * 60 + 15, 22 * 60 + 30)));
    assert_eq!(parse_window(" 23:30-01:00 "), Ok((23 * 60 + 30, 60)));
    for bad in ["", "20:15", "25:00-01:00", "20:15-20:15", "a-b", "20:60-21:00"] {
        assert!(parse_window(bad).is_err(), "{bad:?}");
    }
    let w = (20 * 60 + 15, 22 * 60 + 30);
    assert!(window_refusal(w, 20 * 60 + 15).is_some_and(|t| t.contains("22:30 UTC")));
    assert!(window_refusal(w, 22 * 60 + 29).is_some());
    assert_eq!(window_refusal(w, 22 * 60 + 30), None);
    assert_eq!(window_refusal(w, 20 * 60 + 14), None);
    let wrap = (23 * 60 + 30, 60);
    assert!(window_refusal(wrap, 10).is_some() && window_refusal(wrap, 23 * 60 + 45).is_some());
    assert_eq!(window_refusal(wrap, 120), None);
    // The nightly's cron (ER-62: UTC, read from the workflow) lies inside the default window.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text = std::fs::read_to_string(root.join(".gitea/workflows/nightly.yml")).unwrap();
    let doc = paddock_ci_config::yaml::parse(&text).unwrap();
    let cron = doc
        .get("on")
        .and_then(|o| o.get("schedule"))
        .and_then(|s| s.items().first())
        .and_then(|i| i.get_text("cron"))
        .expect("the nightly has one schedule");
    let mut f = cron.split_whitespace();
    let (minute, hour): (u32, u32) = (f.next().unwrap().parse().unwrap(), f.next().unwrap().parse().unwrap());
    let default = parse_window(DEFAULT_QUIET_WINDOW_UTC).unwrap();
    assert!(window_refusal(default, hour * 60 + minute).is_some(), "cron {cron:?}");
}

/// Decision 766 a: each step's end event names the tool binaries it ran, with whose they are and their hash, so a log shows which tool
/// judged which step (land-20261218135240-79296 stopped on a register key main's tool did not know, and its log could not say so).
#[test]
fn each_step_names_the_tools_it_ran_in_its_end_event() {
    let mut f = Fake {
        mains: VecDeque::from([MAIN2.to_string()]),
        ci: VecDeque::from([CiState::NoRun("none".into()), CiState::Green { run: 9 }]),
        ..Fake::default()
    };
    let (mut ev, console) = events();
    assert!(matches!(land_one(&mut f, &mut ev, "fix/x"), Ended::Landed { .. }));
    let ends: Vec<serde_json::Value> = ev
        .lines()
        .iter()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
        .filter(|v| v["Event"] == "end")
        .collect();
    let tools_of = |step: &str| -> Vec<String> {
        ends.iter().find(|v| v["Step"] == step).unwrap_or_else(|| panic!("no {step} end"))["Tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t.as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(tools_of("push-check"), ["main's tool m1", "the merged tree's tool t1"]);
    for step in ["rule54-gates", "rule54", "landing-held"] {
        assert_eq!(tools_of(step), ["the merged tree's tool t1"], "{step}");
    }
    assert!(tools_of("merge-main").is_empty(), "a step that ran no tool names none");
    assert!(
        console.borrow().iter().any(|l| l.contains("[with main's tool m1")),
        "{:?}",
        console.borrow()
    );
}

#[test]
fn both_the_full_run_and_the_failed_only_round_dispatch_as_a_landing() {
    // Without `--landing` the run's token carries no role: it writes no test-cache records, publishes no tool, switches no app on and
    // yields to nobody (the five train-only mechanisms, ER-21). A change that drops the flag from either dispatch fails here.
    let full = dispatch_args("ci/x", "2h", None);
    let round = dispatch_args("ci/x", "2h", Some(10950));
    for (what, args) in [("the full run", &full), ("the failed-only round", &round)] {
        assert!(args.iter().any(|a| a == "--landing"), "{what}: {args:?}");
        assert_eq!(&args[..3], ["ci", "dispatch", "ci.yml"], "{what}");
        let at = args.iter().position(|a| a == "--ref").unwrap();
        assert_eq!(args[at + 1], "ci/x", "{what}");
        let at = args.iter().position(|a| a == "--max").unwrap();
        assert_eq!(args[at + 1], "2h", "{what}");
    }
    assert!(!full.iter().any(|a| a == "--input"), "{full:?}");
    let at = round.iter().position(|a| a == "--input").unwrap();
    assert_eq!(round[at + 1], "since_run=10950");
}

const NUMBERED: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";

#[test]
fn the_new_rules_of_the_merged_tree_are_numbered_before_the_push_check_and_the_numbering_commit_is_what_lands() {
    let mut f = Fake {
        mains: VecDeque::from([MAIN2.to_string()]),
        numbering: Some(Ok(Numbering {
            head: NUMBERED.into(),
            assigned: vec![("alpha".into(), 122), ("beta".into(), 123)],
        })),
        ci: VecDeque::from([CiState::NoRun("no run".into()), CiState::Green { run: 9 }]),
        ..Fake::default()
    };
    f.holds.push((NUMBERED.into(), MAIN2.into()));
    let (mut ev, _) = events();
    let e = land_one(&mut f, &mut ev, "fix/x");
    assert!(matches!(&e, Ended::Landed { sha, .. } if sha == NUMBERED), "{e:?}");
    let order: Vec<&str> = f.calls.iter().map(String::as_str).collect();
    let pos = |c: &str| {
        order
            .iter()
            .position(|x| *x == c)
            .unwrap_or_else(|| panic!("{c} missing: {order:?}"))
    };
    assert!(
        pos("merge-check") < pos("number-rules d") && pos("number-rules d") < pos("push-check"),
        "{order:?}"
    );
    assert!(order.contains(&"push-branch fix/x e"), "the new head is pushed: {order:?}");
    assert!(order.contains(&"landing-held e"), "{order:?}");
    let log = ev.lines().join("\n");
    for want in [
        "\"Number\":122",
        "\"Slug\":\"alpha\"",
        "\"Number\":123",
        "\"Slug\":\"beta\"",
        "\"Event\":\"rule-number\"",
    ] {
        assert!(log.contains(want), "events.clef lacks {want}: {log}");
    }
}

#[test]
fn a_numbering_that_fails_stops_the_landing_before_anything_is_pushed() {
    let mut f = Fake {
        mains: VecDeque::from([MAIN2.to_string()]),
        numbering: Some(Err("origin cannot be read".into())),
        ..Fake::default()
    };
    let e = land(&mut f);
    assert_eq!(stopped_at(&e), Some((Step::NumberRules, StopKind::Red)), "{e:?}");
    assert!(!f.calls.iter().any(|c| c.starts_with("push-")), "{:?}", f.calls);
}

#[test]
fn a_branch_that_holds_main_still_has_its_new_rules_numbered_checked_and_pushed() {
    let mut f = Fake {
        numbering: Some(Ok(Numbering {
            head: NUMBERED.into(),
            assigned: vec![("alpha".into(), 122)],
        })),
        ..Fake::default()
    };
    let (mut ev, _) = events();
    let e = land_one(&mut f, &mut ev, "fix/x");
    assert!(matches!(&e, Ended::Landed { sha, merged: false, .. } if sha == NUMBERED), "{e:?}");
    assert!(
        !has(&f, "merge b") && !f.calls.iter().any(|c| c.starts_with("merge ")),
        "no merge: {:?}",
        f.calls
    );
    assert!(
        has(&f, "number-rules b") && has(&f, "push-check") && has(&f, "push-branch fix/x e"),
        "{:?}",
        f.calls
    );
    assert!(ev.lines().join("\n").contains("\"Number\":122"));
}
