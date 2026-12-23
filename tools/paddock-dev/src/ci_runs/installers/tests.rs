use super::*;
use crate::job_outcome::JobOutcome::{Cancelled, Failed, Passed, Skipped, Unfinished};
use std::collections::BTreeSet;

/// A linear history c1 <- c2 <- ... (a name per commit; `f` is a side commit on c2 that main has not got).
struct History {
    parents: BTreeMap<&'static str, Vec<&'static str>>,
}

impl History {
    fn line() -> History {
        let mut parents = BTreeMap::new();
        for (c, p) in [
            ("c1", vec![]),
            ("c2", vec!["c1"]),
            ("c3", vec!["c2"]),
            ("c4", vec!["c3"]),
            ("c5", vec!["c4"]),
            ("f", vec!["c2"]),
        ] {
            parents.insert(c, p);
        }
        History { parents }
    }
    fn reach(&self, from: &str) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut todo = vec![from.to_string()];
        while let Some(c) = todo.pop() {
            if seen.insert(c.clone()) {
                for p in self.parents.get(c.as_str()).into_iter().flatten() {
                    todo.push(p.to_string());
                }
            }
        }
        seen
    }
}

impl Repo for History {
    fn contains(&mut self, b: &str, a: &str) -> Result<bool, String> {
        if !self.parents.contains_key(b) || !self.parents.contains_key(a) {
            return Err(format!("unknown commit {a} or {b}"));
        }
        Ok(self.reach(b).contains(a))
    }
    fn between(&mut self, from: &str, to: &str) -> Result<usize, String> {
        let f = self.reach(from);
        Ok(self.reach(to).difference(&f).count())
    }
}

fn job(name: &str, outcome: crate::job_outcome::JobOutcome) -> Job {
    Job {
        name: name.into(),
        outcome,
    }
}

/// A finished run of `sha` with these jobs.
fn run(id: u64, sha: &str, jobs: Vec<Job>) -> Run {
    Run {
        id,
        sha: sha.into(),
        finished: true,
        daily: false,
        jobs,
    }
}

fn settled_run(id: u64, sha: &str) -> Run {
    run(
        id,
        sha,
        vec![job("plan", Passed), job("bundle (ubuntu-latest)", Passed), job(SETTLED, Passed)],
    )
}

fn red_run(id: u64, sha: &str) -> Run {
    run(
        id,
        sha,
        vec![job("plan", Passed), job("bundle (ubuntu-latest)", Failed), job(SETTLED, Failed)],
    )
}

fn real(_: &Run, j: &Job) -> Fault {
    Fault::Real(format!("{} broke", j.name))
}

fn no_acks() -> Result<BTreeMap<String, Ack>, String> {
    Ok(BTreeMap::new())
}

fn url(id: u64) -> String {
    format!("https://ci.example/runs/{id}")
}

fn facts<'a>(runs: Vec<Run>, tip: &'a str, head: &'a str, acks: Result<BTreeMap<String, Ack>, String>) -> Facts<'a> {
    Facts {
        workflow_on_main: true,
        runs: Ok(runs),
        tip,
        head,
        acks,
        run_url: &url,
    }
}

fn ack(commit: &str) -> BTreeMap<String, Ack> {
    BTreeMap::from([(
        "bundle (ubuntu-latest)".to_string(),
        Ack {
            branch: None,
            commit: Some(commit.into()),
        },
    )])
}

// Test 1 and 2: only a passed `settled` job is proof. Positive control: counting the colour of the run, or a skipped job, makes these red.
#[test]
fn only_a_passed_settled_job_settles() {
    assert!(settled_run(1, "c1").settled());
    // a yielded run is green in the server's eyes, its jobs skipped: not settled
    assert!(
        !run(
            1,
            "c1",
            vec![job("plan", Passed), job("bundle (ubuntu-latest)", Skipped), job(SETTLED, Skipped)]
        )
        .settled()
    );
    for outcome in [Skipped, Cancelled, Failed, Unfinished] {
        assert!(!run(1, "c1", vec![job("plan", Passed), job(SETTLED, outcome)]).settled());
    }
    assert!(
        !run(1, "c1", vec![job("plan", Passed)]).settled(),
        "a missing settled job is not settled"
    );
    let mut running = settled_run(1, "c1");
    running.finished = false;
    assert!(!running.settled());
    // a passed job of another name is no proof
    assert!(!run(1, "c1", vec![job("bundle (ubuntu-latest)", Passed)]).settled());
}

// Test 4: a run of another branch or workflow does not count.
#[test]
fn only_main_runs_of_the_workflow_count() {
    let info = |path: &str| RunInfo {
        id: 1,
        path: path.into(),
        event: "push".into(),
        status: "completed".into(),
        conclusion: "success".into(),
        head_sha: "c1".into(),
        head_branch: String::new(),
        created_at: String::new(),
        run_attempt: 1,
        title: String::new(),
    };
    assert!(counts(&info("installers.yml@refs/heads/main")));
    assert!(!counts(&info("installers.yml@refs/heads/fix/x")));
    assert!(!counts(&info("ci.yml@refs/heads/main")));
    assert!(!counts(&info("installers.yml@refs/tags/v1")));
}

// Test 5 and 6: the base is the nearest settled ancestor by ancestry, not the newest run; red, cancelled and yielded runs do not move it.
#[test]
fn the_base_is_the_nearest_settled_ancestor_never_the_newest_run() {
    let mut h = History::line();
    // run 9 (newest) is a rerun of the old commit c2; run 7 settled c4: the base is c4
    let runs = vec![settled_run(9, "c2"), red_run(8, "c5"), settled_run(7, "c4"), settled_run(2, "c2")];
    assert_eq!(base(&runs, "c5", &mut h).unwrap().map(|r| r.id), Some(7));
    // a settled commit that is not an ancestor of the head is not a base
    let runs = vec![settled_run(3, "f"), settled_run(2, "c2")];
    assert_eq!(base(&runs, "c5", &mut h).unwrap().map(|r| r.id), Some(2));
    // cancelled, yielded and failed runs do not move it; none settled: no base
    let yielded = run(5, "c4", vec![job("plan", Passed), job(SETTLED, Skipped)]);
    let cancelled = run(4, "c3", vec![job("plan", Passed), job(SETTLED, Cancelled)]);
    assert!(base(&[yielded, cancelled, red_run(3, "c2")], "c5", &mut h).unwrap().is_none());
    // two runs of one commit: the newest
    assert_eq!(
        base(&[settled_run(2, "c4"), settled_run(6, "c4")], "c5", &mut h)
            .unwrap()
            .map(|r| r.id),
        Some(6)
    );
    // an unreadable history is an error, never a base
    assert!(base(&[settled_run(2, "zz")], "c5", &mut h).is_err());
}

// Test 7: a failure the classifier does not know is red; an infrastructure fault is not; red wins over owed jobs.
#[test]
fn red_is_a_real_failure_not_in_the_base_and_the_nearest_one_counts() {
    let mut h = History::line();
    let base_run = settled_run(1, "c3");
    let runs = vec![red_run(5, "c5"), red_run(4, "c4"), red_run(3, "c3")];
    let (id, sha, jobs) = red(&runs, Some(&base_run), "c5", &mut h, &mut real).unwrap().unwrap();
    assert_eq!((id, sha.as_str()), (5, "c5"));
    assert_eq!(jobs[0].job, "bundle (ubuntu-latest)");
    assert!(jobs.iter().all(|j| j.job != SETTLED), "settled only restates the others");
    // the red run inside the base is over: a revert or a later settle ends it
    assert!(
        red(&[red_run(3, "c3")], Some(&base_run), "c5", &mut h, &mut real)
            .unwrap()
            .is_none()
    );
    // an infrastructure fault is no red; a mixed run is red by its real job
    let mixed = run(
        6,
        "c4",
        vec![
            job("bundle (macos-latest)", Failed),
            job("bundle (windows-latest)", Failed),
            job(SETTLED, Failed),
        ],
    );
    let mut infra_mac = |_: &Run, j: &Job| {
        if j.name.contains("macos") {
            Fault::Infra
        } else {
            Fault::Real("x".into())
        }
    };
    let (_, _, jobs) = red(std::slice::from_ref(&mixed), None, "c5", &mut h, &mut infra_mac)
        .unwrap()
        .unwrap();
    assert_eq!(jobs.iter().map(|j| j.job.as_str()).collect::<Vec<_>>(), ["bundle (windows-latest)"]);
    assert!(red(&[mixed], None, "c5", &mut h, &mut |_, _| Fault::Infra).unwrap().is_none());
    // a red run of a commit main does not have is nothing
    assert!(red(&[red_run(2, "f")], None, "c5", &mut h, &mut real).unwrap().is_none());
    // a cancelled job is not a failure
    assert!(
        red(
            &[run(2, "c4", vec![job("bundle (ubuntu-latest)", Cancelled)])],
            None,
            "c5",
            &mut h,
            &mut real
        )
        .unwrap()
        .is_none()
    );
}

// Test 8: red without a record refuses; a record lets only a head with that commit through; a spent record holds again.
#[test]
fn a_red_installer_stops_the_line_until_its_fix_lands() {
    let runs = || vec![red_run(5, "c4"), settled_run(2, "c2")];
    let mut h = History::line();
    let held = hold(facts(runs(), "c5", "c5", no_acks()), &mut h, &mut real);
    let Hold::Refused(text) = held else {
        panic!("a red without a fix must refuse, got {held:?}")
    };
    for needle in [
        "run 5",
        "https://ci.example/runs/5",
        "bundle (ubuntu-latest) (bundle (ubuntu-latest) broke)",
        "rule 63",
        "nightly-ack --installers",
        "2 landing",
    ] {
        assert!(text.contains(needle), "{needle:?} missing from {text}");
    }
    // a recorded fix commit "f" (a side branch): only a head that contains it lands
    let mut h = History::line();
    h.parents.insert("fix", vec!["c5"]);
    let other = hold(facts(runs(), "c5", "c5", Ok(ack("fix"))), &mut h, &mut real);
    assert!(matches!(other, Hold::Refused(_)), "another landing must not pass: {other:?}");
    let fixing = hold(facts(runs(), "c5", "fix", Ok(ack("fix"))), &mut h, &mut real);
    assert!(matches!(fixing, Hold::Clear(_)), "the fix itself must land: {fixing:?}");
    // the fix is in the red run's tree and the job is still red: the record is spent, the line stops again
    let spent = hold(facts(vec![red_run(9, "c5")], "c5", "c5", Ok(ack("c4"))), &mut h, &mut real);
    assert!(matches!(spent, Hold::Refused(_)), "a fix that did not work holds again: {spent:?}");
    // a new red run on the same base keeps the record (it is keyed by job, not by run)
    let again = hold(
        facts(
            vec![red_run(11, "c4"), red_run(5, "c4"), settled_run(2, "c2")],
            "c5",
            "fix",
            Ok(ack("fix")),
        ),
        &mut h,
        &mut real,
    );
    assert!(matches!(again, Hold::Clear(_)), "{again:?}");
    // the records cannot be read: not held, never a pass
    let unread = hold(facts(runs(), "c5", "fix", Err("disk".into())), &mut h, &mut real);
    assert!(matches!(unread, Hold::NotHeld(_)), "{unread:?}");
}

// Test 10, 11, 12, 13.
#[test]
fn the_other_answers_of_the_hold() {
    let mut h = History::line();
    // 12: main without the file is clear, whatever the runs say
    let mut f = facts(vec![red_run(5, "c4")], "c5", "c5", no_acks());
    f.workflow_on_main = false;
    assert!(matches!(hold(f, &mut h, &mut real), Hold::Clear(_)));
    // 11: unreadable runs are not held
    let mut f = facts(vec![], "c5", "c5", no_acks());
    f.runs = Err("503".into());
    assert!(matches!(hold(f, &mut h, &mut real), Hold::NotHeld(_)));
    // an unknown commit in the ancestry questions is not a pass either
    let unknown = hold(facts(vec![settled_run(1, "zz")], "c5", "c5", no_acks()), &mut h, &mut real);
    assert!(matches!(unknown, Hold::NotHeld(_)), "{unknown:?}");
    // 10: the daily run finished and the base does not contain its commit: not held; settled: clear
    let mut daily_infra = run(
        7,
        "c5",
        vec![job("plan", Passed), job("bundle (macos-latest)", Failed), job(SETTLED, Failed)],
    );
    daily_infra.daily = true;
    let owed = hold(
        facts(vec![daily_infra, settled_run(2, "c3")], "c5", "c5", no_acks()),
        &mut h,
        &mut |_, _| Fault::Infra,
    );
    let Hold::NotHeld(text) = owed else {
        panic!("owed after the daily run must not be held: {owed:?}")
    };
    assert!(text.contains("dispatch installers.yml"), "{text}");
    let mut daily_ok = settled_run(8, "c5");
    daily_ok.daily = true;
    let clear = hold(
        facts(vec![daily_ok, settled_run(2, "c3")], "c5", "c5", no_acks()),
        &mut h,
        &mut real,
    );
    assert_eq!(clear, Hold::Clear("the installers are built at c5".into()));
    // owed but before any daily run: clear, with the state printed
    let owing = hold(facts(vec![settled_run(2, "c3")], "c5", "c5", no_acks()), &mut h, &mut real);
    assert_eq!(owing, Hold::Clear("the installers are owed since c3, 2 landing(s)".into()));
    // no run at all: everything is owed, clear
    assert!(matches!(hold(facts(vec![], "c5", "c5", no_acks()), &mut h, &mut real), Hold::Clear(t) if t.contains("owed")));
    // 13: a revert after a red run: the settled run of the reverting commit contains the red commit, so nothing counts
    let mut h = History::line();
    h.parents.insert("rev", vec!["c5"]);
    let reverted = hold(
        facts(vec![settled_run(9, "rev"), red_run(5, "c4")], "rev", "rev", no_acks()),
        &mut h,
        &mut real,
    );
    assert!(matches!(reverted, Hold::Clear(_)), "{reverted:?}");
}
