//! Each decision of `./dev land` from fakes (user decision 758): main moved or not, a verdict reused or not, rule 54's gates decided up
//! front, a red that stops, an infrastructure fault rerun once, the queue's order, and the refusals.

use super::events::Events;
use super::*;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

const MAIN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MAIN2: &str = "cccccccccccccccccccccccccccccccccccccccc";
const HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const MERGED: &str = "dddddddddddddddddddddddddddddddddddddddd";

/// A scripted world. Each list is answered in order and its last answer repeats; `calls` records every step with its arguments, and
/// `trace` (shared with the world a fork makes) records them in the order they happened across both worlds.
#[derive(Clone)]
struct Fake {
    /// `main` for the queue's own world, `prep` for the one [`Ports::fork`] made.
    world: &'static str,
    trace: Arc<Trace>,
    /// Whether the queue's `wait` holds until the forked world's push check has run (so a test proves the overlap, never a race).
    await_prep: bool,
    /// The call of the forked world the queue's `wait` holds for.
    await_call: &'static str,
    /// What the forked world differs in: the heads it reads, its merge, its push check, and whether it panics at its merge.
    prep_heads: Vec<(String, String)>,
    prep_merge: Option<Result<Merge, String>>,
    prep_push_check: Option<Result<(), String>>,
    prep_panics: bool,
    /// The tool hash at a rev (default `t1`).
    tool_by_rev: Vec<(String, String)>,
    /// The head of each branch named here, before the `heads` queue.
    head_of: Vec<(String, String)>,
    /// Heads that are only a clean merge of their cleared commit with a commit main holds (what `Ports::merges_cleared` answers true for).
    pure_merges: Vec<String>,
    /// The merge made for a given main (its sha), before `merge`.
    merge_by_main: Vec<(String, Result<Merge, String>)>,
    /// What the push check says it ran and skipped.
    push_detail: String,
    /// Whether [`Ports::fork`] gives a second world.
    can_fork: bool,
    mains: VecDeque<String>,
    heads: VecDeque<String>,
    /// The (head, main) pairs where the head holds main.
    holds: Vec<(String, String)>,
    merge: Result<Merge, String>,
    /// The one merge that the merge check refuses in the landing's own world (`None`: `merge_check` is the answer everywhere).
    red_merge: Option<String>,
    /// The answer of the merge check.
    merge_check: Result<(), String>,
    /// The merge commit `merge_main` made last.
    made: Option<String>,
    /// The merges the head adds that main lacks, beside the one made here (empty: there is none).
    main_merges: Vec<String>,
    /// The merges the merge check was asked about, in the order of its calls.
    checked: Vec<Vec<String>>,
    /// The recorded green pre-push of the head (`None`: no record).
    record: Option<String>,
    tree_tool: Result<(), String>,
    prerequisites: Result<(), String>,
    push_check: Result<(), String>,
    /// What numbering the NEW- rules answers (`None`: nothing to number, the head stays).
    numbering: Option<Result<Numbering, String>>,
    /// What filing the fix items answers instead of success.
    fix_items_err: Option<String>,
    front: Result<Front, String>,
    /// The rule numbers taken on origin when asked.
    taken: Result<std::collections::BTreeSet<u32>, String>,
    /// What numbering answers for a given head, before `numbering`.
    numbering_by_head: Vec<(String, Numbering)>,
    /// What releasing the used-up growth approvals answers (`None`: none was used up, the head stays).
    released: Option<Result<Released, String>>,
    ci: VecDeque<CiState>,
    /// What the next waits fail with, one per call (an empty queue: the wait succeeds).
    wait_errors: VecDeque<String>,
    /// The first real red each wait is told of (`None` or an empty queue: the run ends).
    first_red: VecDeque<Option<crate::ci_runs::first_red::Red>>,
    /// Whether a cancelled run is seen to end.
    end_after_cancel: Result<(), String>,
    /// What the server answers to the first cancels, before `cancel`.
    cancels: VecDeque<Result<String, String>>,
    /// The whole waiting time the landing may spend on a run ([`Ports::wait_budget`]) and how long each fake wait takes.
    wait_total: Duration,
    wait_takes: Duration,
    /// The fake time in milliseconds: the waits move it, nothing else does.
    clock: std::cell::Cell<u64>,
    /// The budget each wait was given, in order.
    budgets: Vec<Duration>,
    faults: VecDeque<Faults>,
    dispatch: Result<u64, NoRun>,
    /// What the server answers to a cancel.
    cancel: Result<String, String>,
    /// The red run a failed-only round would rerun (decision 759), when one is due.
    round_due: Option<Due>,
    round: Result<u64, NoRun>,
    /// Whether the head differs from the red run's commit only by merges of main.
    only_main: bool,
    /// Git can't say which commit holds which.
    git_is_silent: bool,
    /// The tools the steps ran since the last look (as the real ports name them).
    tools: Vec<String>,
    /// Whether each failed-only round ended green.
    round_green: VecDeque<bool>,
    gates: Gates,
    rule54: Rule54,
    held: Held,
    /// What the red-nightly hold says before CI is dispatched.
    nightly: Held,
    remote: Option<String>,
    pushed: Option<String>,
    calls: Vec<String>,
    /// What the preflight answers (`None`: the default, no lines) and the queues it was asked about.
    preflight_answer: Option<Result<Vec<preflight::Line>, String>>,
    preflight_asked: Vec<Vec<String>>,
    /// What the landing record reads before a landing.
    start: RecordStart,
}

impl Default for Fake {
    fn default() -> Fake {
        Fake {
            world: "main",
            trace: Arc::new(Trace::default()),
            await_prep: false,
            await_call: "prep: push-check",
            prep_heads: Vec::new(),
            prep_merge: None,
            prep_push_check: None,
            prep_panics: false,
            tool_by_rev: Vec::new(),
            head_of: Vec::new(),
            pure_merges: Vec::new(),
            merge_by_main: Vec::new(),
            push_detail: "passed".into(),
            can_fork: false,
            mains: VecDeque::from([MAIN.to_string()]),
            heads: VecDeque::from([HEAD.to_string()]),
            holds: vec![
                (HEAD.into(), MAIN.into()),
                (MERGED.into(), MAIN.into()),
                (MERGED.into(), MAIN2.into()),
            ],
            merge: Ok(Merge::Made(MERGED.into())),
            red_merge: None,
            merge_check: Ok(()),
            made: None,
            main_merges: Vec::new(),
            checked: Vec::new(),
            record: Some("records/head.json".into()),
            tree_tool: Ok(()),
            prerequisites: Ok(()),
            push_check: Ok(()),
            numbering: None,
            fix_items_err: None,
            front: Ok(Front::Same),
            taken: Ok(std::collections::BTreeSet::new()),
            numbering_by_head: Vec::new(),
            released: None,
            ci: VecDeque::from([CiState::Green { run: 7 }]),
            wait_errors: VecDeque::new(),
            first_red: VecDeque::new(),
            end_after_cancel: Ok(()),
            cancels: VecDeque::new(),
            wait_total: Duration::from_secs(3 * 3600),
            wait_takes: Duration::ZERO,
            clock: std::cell::Cell::new(0),
            budgets: Vec::new(),
            faults: VecDeque::new(),
            dispatch: Ok(9),
            cancel: Ok("run 9: cancel sent".into()),
            round_due: None,
            round: Ok(11),
            only_main: false,
            git_is_silent: false,
            tools: Vec::new(),
            round_green: VecDeque::from([true]),
            gates: Gates::On,
            rule54: Rule54::Held("shell-demo: green".into()),
            held: Held::Landable,
            nightly: Held::Landable,
            remote: None,
            pushed: None,
            calls: Vec::new(),
            preflight_answer: None,
            preflight_asked: Vec::new(),
            start: RecordStart::default(),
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

/// What happened in both worlds, in order.
#[derive(Default)]
struct Trace {
    lines: Mutex<Vec<String>>,
}

impl Fake {
    fn log(&mut self, call: impl Into<String>) {
        let call = call.into();
        self.trace.lines.lock().unwrap().push(format!("{}: {call}", self.world));
        self.calls.push(call);
    }

    fn trace(&self) -> Vec<String> {
        self.trace.lines.lock().unwrap().clone()
    }
}

impl Ports for Fake {
    fn preflight(&mut self, branches: &[String]) -> Result<Vec<preflight::Line>, String> {
        self.preflight_asked.push(branches.to_vec());
        self.preflight_answer.clone().unwrap_or_else(|| Ok(Vec::new()))
    }
    fn record_start(&mut self, _branch: &str) -> Result<RecordStart, String> {
        Ok(self.start.clone())
    }
    fn fetch(&mut self) -> Result<String, String> {
        self.log("fetch");
        Ok(next(&mut self.mains))
    }
    fn head(&mut self, branch: &str) -> Result<String, String> {
        self.log(format!("head {branch}"));
        if let Some((_, h)) = self.head_of.iter().find(|(b, _)| b == branch) {
            return Ok(h.clone());
        }
        Ok(next(&mut self.heads))
    }
    fn holds(&mut self, head: &str, main: &str) -> Result<bool, String> {
        if self.git_is_silent && main != MAIN {
            return Err("git is silent".into());
        }
        Ok(self.holds.iter().any(|(h, m)| h == head && m == main))
    }
    fn merges_cleared(&mut self, head: &str, cleared: &str, _main: &str, _branch: &str) -> Result<bool, String> {
        self.log(format!("pure-check {} {}", &head[..1], &cleared[..1]));
        Ok(self.pure_merges.iter().any(|h| h == head))
    }
    fn prepare(&mut self, branch: &str, head: &str) -> Result<(), String> {
        self.log(format!("prepare {branch} {}", &head[..1]));
        Ok(())
    }
    fn merge_main(&mut self, _: &str, main: &str) -> Result<Merge, String> {
        self.log(format!("merge {}", &main[..1]));
        if self.world == "prep" && self.prep_panics {
            panic!("the preparation's merge panicked (a test)");
        }
        let merged = match self.merge_by_main.iter().find(|(m, _)| m == main) {
            Some((_, r)) => r.clone(),
            None => self.merge.clone(),
        };
        if let Ok(Merge::Made(head)) = &merged {
            self.made = Some(head.clone());
        }
        merged
    }
    fn tree_tool_ready(&mut self, _: &str) -> Result<String, String> {
        self.log("tree-tool");
        self.tree_tool.clone().map(|()| "tool t1".into())
    }
    fn prerequisites_ready(&mut self, _: &str, _: &str) -> Result<String, String> {
        self.log("prerequisites");
        self.prerequisites.clone().map(|()| "worktree ready (eager)".into())
    }
    fn merges_to_check(&mut self, head: &str, _: &str) -> Result<Vec<String>, String> {
        self.log("main-merge");
        let new = self.made.iter().filter(|m| *m == head && !self.main_merges.contains(m));
        Ok(self.main_merges.iter().chain(new).cloned().collect())
    }
    fn merge_check(&mut self, merges: &[String]) -> Result<(), String> {
        self.log("merge-check");
        self.checked.push(merges.to_vec());
        match &self.red_merge {
            Some(red) if self.world == "main" && merges.contains(red) => Err("rule N: a hunk dropped".into()),
            _ => self.merge_check.clone(),
        }
    }
    fn pass_record(&mut self, _: &str, _: &str) -> Result<Option<String>, String> {
        self.log("pass-record");
        Ok(self.record.clone())
    }
    fn number_rules(&mut self, _: &str, head: &str) -> Result<Numbering, String> {
        self.log(format!("number-rules {}", &head[..1]));
        if let Some((_, n)) = self.numbering_by_head.iter().find(|(h, _)| h == head) {
            return Ok(n.clone());
        }
        self.numbering.clone().unwrap_or_else(|| {
            Ok(Numbering {
                head: head.to_string(),
                assigned: Vec::new(),
            })
        })
    }
    fn taken_rule_numbers(&mut self) -> Result<std::collections::BTreeSet<u32>, String> {
        self.log("taken-numbers");
        self.taken.clone()
    }
    fn release_growth(&mut self, _: &str, main: &str, head: &str) -> Result<Released, String> {
        self.log(format!("release-growth {} {}", &main[..1], &head[..1]));
        self.released.clone().unwrap_or_else(|| {
            Ok(Released {
                head: head.to_string(),
                removed: Vec::new(),
            })
        })
    }
    fn push_check(&mut self, _: &str) -> Result<String, String> {
        self.log("push-check");
        self.tools.push("main's tool m1".into());
        self.tools.push("the merged tree's tool t1".into());
        self.push_check.clone().map(|()| self.push_detail.clone())
    }
    fn push_branch(&mut self, branch: &str, head: &str) -> Result<(), String> {
        self.log(format!("push-branch {branch} {}", &head[..1]));
        Ok(())
    }
    fn ci_state(&mut self, _: &str) -> CiState {
        self.log("verdict");
        next(&mut self.ci)
    }
    fn dispatch(&mut self, branch: &str, _: &str) -> Result<u64, NoRun> {
        self.log(format!("dispatch {branch}"));
        self.dispatch.clone()
    }
    fn cancel(&mut self, run: u64) -> Result<String, String> {
        self.log(format!("cancel {run}"));
        self.cancels.pop_front().unwrap_or_else(|| self.cancel.clone())
    }
    fn wait_budget(&self) -> Duration {
        self.wait_total
    }
    fn now(&self) -> Duration {
        Duration::from_millis(self.clock.get())
    }
    fn wait(&mut self, run: u64, until: Until, budget: Duration) -> Result<RunWait, String> {
        if until == Until::End {
            self.log(format!("wait-end {run}"));
            return self.end_after_cancel.clone().map(|()| RunWait::Ended);
        }
        self.log(format!("wait {run}"));
        self.budgets.push(budget);
        self.clock.set(self.clock.get() + self.wait_takes.as_millis() as u64);
        if let Some(e) = self.wait_errors.pop_front() {
            return Err(e);
        }
        if self.await_prep {
            // The shared hang detector (no clock of its own, ER-12): it ends at once when the other world has run its push check.
            paddock_testkit::wait::wait_until("the preparation's push check", || self.trace().iter().any(|c| c == self.await_call));
        }
        if let Some(red) = self.first_red.pop_front().flatten() {
            return Ok(RunWait::FirstRed(red));
        }
        self.log(format!("waited {run}"));
        Ok(RunWait::Ended)
    }
    fn failed_first(&mut self, branch: &str, _: &str) -> Result<Option<Due>, String> {
        self.log(format!("failed-first {branch}"));
        Ok(self.round_due.clone())
    }
    fn only_main_merges(&mut self, from: &str, to: &str) -> Result<bool, String> {
        self.log(format!("only-main {} {}", &from[..1], &to[..1]));
        if self.git_is_silent {
            return Err("git is silent".into());
        }
        Ok(self.only_main)
    }
    fn dispatch_round(&mut self, branch: &str, _: &str, since: u64) -> Result<u64, NoRun> {
        self.log(format!("round {branch} since {since}"));
        self.round.clone()
    }
    fn run_green(&mut self, run: u64) -> Result<bool, String> {
        self.log(format!("green? {run}"));
        Ok(next(&mut self.round_green))
    }
    fn faults(&mut self, run: u64) -> Faults {
        self.log(format!("faults {run}"));
        next(&mut self.faults)
    }
    fn rerun(&mut self, run: u64) -> Result<(), String> {
        self.log(format!("rerun {run}"));
        Ok(())
    }
    fn rule54_gates(&mut self, _: &str, _: &str, run: u64) -> Result<Gates, String> {
        self.log(format!("gates {run}"));
        self.tools.push("the merged tree's tool t1".into());
        Ok(self.gates)
    }
    fn rule54(&mut self, _: &str, _: &str, gates: Gates) -> Rule54 {
        self.log(format!("rule54 {gates:?}"));
        self.tools.push("the merged tree's tool t1".into());
        self.rule54.clone()
    }
    fn landing_held(&mut self, head: &str) -> Held {
        self.log(format!("landing-held {}", &head[..1]));
        self.tools.push("the merged tree's tool t1".into());
        self.held.clone()
    }
    fn nightly_hold(&mut self) -> Held {
        self.log("nightly-hold".to_string());
        self.nightly.clone()
    }
    fn push_main(&mut self, head: &str, _: &str) -> Result<(), String> {
        self.log(format!("push-main {}", &head[..1]));
        self.pushed = Some(head.to_string());
        Ok(())
    }
    fn remote_main(&mut self) -> Result<String, String> {
        self.log("ls-remote");
        Ok(self.remote.clone().or_else(|| self.pushed.clone()).unwrap_or_else(|| MAIN.into()))
    }
    fn fix_items(&mut self, _: &str, run: u64) -> Result<String, String> {
        self.log(format!("fix-items {run}"));
        if let Some(e) = &self.fix_items_err {
            return Err(e.clone());
        }
        Ok(format!("run {run} is plain green: no fix items"))
    }
    fn renew_front(&mut self, old: &str, new: &str) -> Result<Front, String> {
        // From main as it was to the head that landed.
        assert!(self.front == Ok(Front::Same) || (old, new) == (MAIN, HEAD));
        self.front.clone()
    }
    fn clean(&mut self, branch: &str) -> Result<String, String> {
        self.log(format!("clean {branch}"));
        Ok("dropped 1".into())
    }
    fn leftovers(&mut self, branch: &str) -> Result<Vec<String>, String> {
        Ok(vec![format!("refs/heads/{branch}")])
    }
    fn take_tools(&mut self) -> Vec<String> {
        std::mem::take(&mut self.tools)
    }
    fn tool_hash_at(&mut self, rev: &str) -> Result<String, String> {
        Ok(self
            .tool_by_rev
            .iter()
            .find(|(r, _)| r == rev)
            .map_or("t1".to_string(), |(_, h)| h.clone()))
    }
    fn fork(&mut self, label: &str) -> Result<Box<dyn Ports + Send>, String> {
        if !self.can_fork {
            return Err("the fake cannot fork".into());
        }
        self.log(format!("fork {label}"));
        let mut world = Fake {
            world: "prep",
            calls: Vec::new(),
            tools: Vec::new(),
            ..self.clone()
        };
        if !self.prep_heads.is_empty() {
            world.head_of = self.prep_heads.clone();
        }
        if let Some(m) = self.prep_merge.clone() {
            world.merge_by_main.clear();
            world.merge = m;
        }
        if let Some(c) = self.prep_push_check.clone() {
            world.push_check = c;
        }
        Ok(Box::new(world))
    }
}

/// An event writer with a clock that moves one second a call, and its console lines.
fn events() -> (Events, Arc<Mutex<Vec<String>>>) {
    let t = Arc::new(Mutex::new(1_797_000_000_000_000u64));
    let console = Arc::new(Mutex::new(Vec::new()));
    let c = console.clone();
    let ev = Events::new(
        "land-test".into(),
        Box::new(move || {
            let mut v = t.lock().unwrap();
            *v += 1_000_000;
            *v
        }),
        None,
        Box::new(move |l: &str| c.lock().unwrap().push(l.to_string())),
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
            "nightly-hold",
            "prepare fix/x b",
            "tree-tool",
            "prerequisites",
            "main-merge",
            "number-rules b",
            "release-growth a b",
            "pass-record",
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

/// What is installed of `run` is a copy: a landing renews it and the command rules and says so; where nothing is installed, it is said only
/// when the landing changed them. A renewal that fails takes nothing back of the landing.
#[test]
fn a_landing_that_changed_run_renews_the_installed_one_and_says_so() {
    let said = |front: Result<Front, String>| {
        let e = land(&mut Fake { front, ..Fake::default() });
        let Ended::Landed { notes, .. } = e else { panic!("{e:?}") };
        let about = notes.into_iter().filter(|n| n.contains("`run`"));
        about.collect::<Vec<String>>()
    };
    assert_eq!(said(Ok(Front::Same)), Vec::<String>::new());
    let renewed = said(Ok(Front::Renewed("/h/front; 20 command rules in force".into())));
    assert!(matches!(&renewed[..], [one] if one.contains("20 command rules")), "{renewed:?}");
    let elsewhere = said(Ok(Front::NotThere("/h/front".into())));
    assert!(
        matches!(&elsewhere[..], [one] if one.contains("`./dev run front install <folder> --rules .`")),
        "{elsewhere:?}"
    );
    let failed = said(Err("no room".into()));
    assert!(
        matches!(&failed[..], [one] if one.starts_with("::warning::") && one.contains("no room") && one.contains("did NOT end well") && !one.contains("go on holding")),
        "{failed:?}"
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

/// Decision 846 of 2026-12-21: a branch cleared at a head is landed only while origin still has it there. Moved after its review, it
/// is refused before anything of it starts, the queue stops and the branch after it is not touched (ER-33); at its head it lands as ever.
#[test]
fn a_branch_that_moved_after_its_review_is_refused_before_it_starts_and_the_queue_stops() {
    let (mut ev, _) = events();
    let mut f = Fake {
        head_of: vec![("a".into(), HEAD_B.into()), ("b".into(), HEAD.into())],
        ..Fake::default()
    };
    let cleared = [("a".to_string(), HEAD[..10].to_string()), ("b".to_string(), HEAD[..10].to_string())];
    let out = land_queue_cleared(&mut f, &mut ev, &["a".to_string(), "b".to_string()], &cleared, false);
    assert_eq!(out.len(), 1, "the queue stops at the first branch: {out:?}");
    assert!(
        matches!(&out[0], Ended::Stopped { branch, step: Step::Head, kind: StopKind::Refused, why, .. }
            if branch == "a" && why.contains("not at its cleared head")),
        "{out:?}"
    );
    for c in ["prepare a", "merge", "push-check", "dispatch a", "dispatch b"] {
        assert!(!f.calls.iter().any(|x| x.starts_with(c)), "{c} must not start: {:?}", f.calls);
    }
}

#[test]
fn a_branch_at_its_cleared_head_lands_and_a_branch_with_no_head_named_starts_as_before() {
    let (mut ev, _) = events();
    let mut f = Fake::default();
    let cleared = [("fix/x".to_string(), HEAD[..7].to_string())];
    let out = land_queue_cleared(&mut f, &mut ev, &["fix/x".to_string()], &cleared, false);
    assert!(matches!(&out[0], Ended::Landed { branch, .. } if branch == "fix/x"), "{out:?}");
    let (mut ev, _) = events();
    let mut g = Fake::default();
    let out = land_queue_cleared(&mut g, &mut ev, &["fix/x".to_string()], &[], false);
    assert!(matches!(&out[0], Ended::Landed { .. }), "{out:?}");
}

/// An earlier `land` run of the branch pushed a merge of main into it and stopped: the branch is now at that merge, not at its cleared
/// head. When the head is only that merge (checked by content, `Ports::merges_cleared`) it is the cleared head plus main, and it lands; any
/// other head (the control: the existing refusal test) is still refused. The same holds in a round of the landing, not only at the queue's check.
#[test]
fn a_head_that_is_only_a_merge_of_main_into_the_cleared_head_is_accepted_at_the_check_and_in_every_round() {
    let (mut ev, _) = events();
    let mut f = Fake {
        head_of: vec![("a".into(), HEAD_B.into())],
        pure_merges: vec![HEAD_B.to_string()],
        ..Fake::default()
    };
    let cleared = [("a".to_string(), HEAD[..10].to_string())];
    let out = land_queue_cleared(&mut f, &mut ev, &["a".to_string()], &cleared, false);
    assert!(matches!(&out[0], Ended::Landed { branch, .. } if branch == "a"), "{out:?}");
    assert!(
        f.calls.iter().filter(|c| c.starts_with("pure-check")).count() >= 2,
        "asked at the queue's check and in round 1: {:?}",
        f.calls
    );
    // A dry run accepts it too.
    let (mut ev, _) = events();
    let mut g = Fake {
        head_of: vec![("a".into(), HEAD_B.into())],
        pure_merges: vec![HEAD_B.to_string()],
        ..Fake::default()
    };
    let out = land_queue_cleared(&mut g, &mut ev, &["a".to_string()], &cleared, true);
    assert!(
        !matches!(
            &out[0],
            Ended::Stopped {
                kind: StopKind::Refused,
                ..
            }
        ),
        "{out:?}"
    );
}

/// Rule 53: the head read at the queue's check is not the head that lands. A push in the gap before the first round is read stops it.
#[test]
fn a_branch_pushed_between_the_cleared_check_and_its_first_round_is_refused() {
    let (mut ev, _) = events();
    // 1st read: the queue's check (at its head); 2nd read: round 1, after somebody pushed.
    let mut f = Fake {
        heads: VecDeque::from([HEAD.to_string(), HEAD_B.to_string()]),
        ..Fake::default()
    };
    let cleared = [("fix/x".to_string(), HEAD[..10].to_string())];
    let out = land_queue_cleared(&mut f, &mut ev, &["fix/x".to_string()], &cleared, false);
    assert!(
        matches!(&out[0], Ended::Stopped { step: Step::Head, kind: StopKind::Refused, why, .. } if why.contains("round 1")),
        "{out:?}"
    );
    for c in ["prepare", "merge", "push-branch", "push-main", "dispatch"] {
        assert!(!f.calls.iter().any(|x| x.starts_with(c)), "{c} must not start: {:?}", f.calls);
    }
}

/// Main moves while the branch is tested, so round 2 reads the head again: a head that is neither the cleared one nor the merge this run
/// pushed is somebody else's push and is not landed.
#[test]
fn a_branch_pushed_after_round_one_is_refused_in_round_two_and_never_reaches_main() {
    let (mut ev, _) = events();
    let mut f = Fake {
        // fetches: the cleared check, round 1, right before the push (main moved), round 2.
        mains: VecDeque::from([MAIN.to_string(), MAIN.to_string(), MAIN2.to_string()]),
        // check, round 1 (at its cleared head), round 2 (neither the cleared head nor the merge this run pushed).
        heads: VecDeque::from([HEAD.to_string(), HEAD.to_string(), HEAD_B.to_string()]),
        ci: VecDeque::from([CiState::NoRun("none".into()), CiState::Green { run: 7 }]),
        ..Fake::default()
    };
    let cleared = [("fix/x".to_string(), HEAD[..10].to_string())];
    let out = land_queue_cleared(&mut f, &mut ev, &["fix/x".to_string()], &cleared, false);
    assert!(
        matches!(&out[0], Ended::Stopped { step: Step::Head, kind: StopKind::Refused, why, .. } if why.contains("round 2")),
        "{out:?}"
    );
    assert!(!f.calls.iter().any(|x| x.starts_with("push-main")), "{:?}", f.calls);
}

/// The merge this run pushed in round 1 is what round 2 finds on origin: it is not a refusal.
#[test]
fn the_merge_this_run_pushed_is_accepted_in_the_next_round() {
    let (mut ev, _) = events();
    let mut f = Fake {
        mains: VecDeque::from([MAIN2.to_string(), MAIN2.to_string(), MAIN3.to_string()]),
        heads: VecDeque::from([HEAD.to_string(), HEAD.to_string(), MERGED.to_string()]),
        ci: VecDeque::from([
            CiState::NoRun("none".into()),
            CiState::Green { run: 7 },
            CiState::NoRun("n".into()),
            CiState::Green { run: 9 },
        ]),
        ..Fake::default()
    };
    let cleared = [("fix/x".to_string(), HEAD[..10].to_string())];
    let out = land_queue_cleared(&mut f, &mut ev, &["fix/x".to_string()], &cleared, false);
    assert!(matches!(&out[0], Ended::Landed { sha, .. } if sha == MERGED), "{out:?}");
}

#[test]
fn a_dry_run_checks_the_cleared_heads_too_and_a_branch_listed_twice_is_refused() {
    let (mut ev, _) = events();
    let mut f = Fake {
        head_of: vec![("a".into(), HEAD_B.into())],
        ..Fake::default()
    };
    let cleared = [("a".to_string(), HEAD[..10].to_string())];
    let out = land_queue_cleared(&mut f, &mut ev, &["a".to_string()], &cleared, true);
    assert!(
        matches!(
            &out[0],
            Ended::Stopped {
                step: Step::Head,
                kind: StopKind::Refused,
                ..
            }
        ),
        "{out:?}"
    );
    let (mut ev, _) = events();
    let mut g = Fake::default();
    let out = land_queue(&mut g, &mut ev, &["a".to_string(), "b".to_string(), "a".to_string()], true);
    assert!(
        matches!(&out[..], [Ended::Stopped { branch, kind: StopKind::Refused, why, .. }] if branch == "a" && why.contains("twice")),
        "{out:?}"
    );
    assert!(g.calls.is_empty(), "{:?}", g.calls);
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
    let over = crate::runs::landing_events::parse(&ev.lines().join("\n")).over;
    let want = [("old", "already landed"), ("new", "landed")].map(|(b, how)| (b.to_string(), how.to_string()));
    assert_eq!(over, want, "each branch has an end");
    assert!(!has(&f, "prepare old a"), "nothing is made for a landed branch: {:?}", f.calls);
}

/// The page of a run finds its landing by the event that names the run.
#[test]
fn the_run_that_counts_is_named_once_reused_or_waited_for() {
    let running = [CiState::Running { run: 7 }, CiState::Green { run: 7 }];
    for ci in [vec![CiState::Green { run: 7 }], running.into()] {
        let mut f = Fake {
            ci: ci.into(),
            ..Fake::default()
        };
        let (mut ev, _) = events();
        let out = land_queue(&mut f, &mut ev, &["fix/x".to_string()], false);
        assert!(matches!(&out[..], [Ended::Landed { run: 7, .. }]), "{out:?}");
        let text = ev.lines().join("\n");
        assert_eq!(text.matches("\"Event\":\"run\"").count(), 1, "{text}");
        assert_eq!(crate::runs::landing_events::branch_of_run(&text, 7).as_deref(), Some("fix/x"));
        let steps = crate::runs::landing_events::for_run(&text, 7);
        assert!(
            crate::runs::landing_events::moved(&steps.spans).is_some(),
            "the landing's end is found by it"
        );
    }
}

/// `runs why` reads the events of landings that reused a run, written here by the landing itself.
#[test]
fn a_reused_run_is_one_run_of_its_landing_and_no_wait_is_given_to_it() {
    use crate::runs::why::{landings, pieces};
    let events_of = |f: &mut Fake| {
        let (mut ev, _) = events();
        let out = land_queue(f, &mut ev, &["fix/x".to_string()], false);
        (format!("{out:?}"), ev.lines().join("\n"))
    };
    // It waits for run 7 and gives up; started again, it finds the run green.
    let (stopped, first) = events_of(&mut Fake {
        ci: VecDeque::from([CiState::Running { run: 7 }]),
        wait_errors: VecDeque::from(["gave up after 3h (--max)".to_string()]),
        ..Fake::default()
    });
    let (landed, second) = events_of(&mut Fake::default());
    assert!(stopped.contains("Stopped") && landed.contains("Landed"), "{stopped} {landed}");
    let (moved, open) = landings(&[first.clone(), second]);
    let runs = |l: &crate::runs::why::Landing| l.all_runs().map(|(r, _)| *r).collect::<Vec<_>>();
    assert_eq!((moved.len(), open.len(), runs(&moved[0])), (1, 0, vec![7]));
    assert_eq!(pieces(&moved[0])[0].name, "after the run", "it waited for nothing");
    let waited = &landings(&[first]).1[0];
    assert_eq!(pieces(waited)[1].name, "run 7");

    // It reuses run 7, main moves, and it waits for run 9.
    let (landed, text) = events_of(&mut Fake {
        mains: VecDeque::from([MAIN.to_string(), MAIN2.to_string()]),
        ci: VecDeque::from([CiState::Green { run: 7 }, CiState::NoRun("none".into()), CiState::Green { run: 9 }]),
        ..Fake::default()
    });
    assert!(landed.contains("Landed"), "{landed}");
    let (moved, _) = landings(&[text]);
    assert_eq!(runs(&moved[0]), [7, 9]);
    let names: Vec<String> = pieces(&moved[0]).into_iter().map(|p| p.name).collect();
    assert_eq!(names[..2], ["local checks", "run 9"], "{names:?}");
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
fn a_wait_has_the_landings_whole_max_is_not_repeated_and_names_the_exact_next_command() {
    let mut f = Fake {
        ci: VecDeque::from([CiState::Running { run: 5 }]),
        wait_errors: VecDeque::from(["wait --ci-run ended exit 1: ::error::wait: gave up after 3h (--max)".to_string()]),
        ..Fake::default()
    };
    let e = land(&mut f);
    assert_eq!(stopped_at(&e), Some((Step::Wait, StopKind::NotMeasured)), "{e:?}");
    let Ended::Stopped { next, .. } = &e else { unreachable!() };
    assert!(next.contains("./dev land fix/x"), "{next}");
    assert_eq!(f.calls.iter().filter(|c| *c == "wait 5").count(), 1, "{:?}", f.calls);
    assert_eq!(f.budgets, [f.wait_total], "the whole of it");
}

/// A run that is there, or may be, and that nobody saw: the next step never says that sending again is safe.
#[test]
fn a_dispatch_whose_run_is_not_known_says_to_look_for_it_first() {
    for (perhaps_sent, step) in [
        (true, Step::Dispatch),
        (false, Step::Dispatch),
        (true, Step::Round),
        (false, Step::Round),
    ] {
        let lost = Err(NoRun {
            why: "ci dispatch ended exit 6: the run with dispatch id 0123456789abcdef.full.landing was not found".into(),
            perhaps_sent,
        });
        let round = step == Step::Round;
        let mut f = Fake {
            ci: VecDeque::from([CiState::NoRun("no run of this head".into())]),
            round_due: round.then(red7),
            round: if round { lost.clone() } else { Ok(11) },
            dispatch: lost,
            ..Fake::default()
        };
        let e = land(&mut f);
        assert_eq!(stopped_at(&e), Some((step, StopKind::NotMeasured)), "{e:?}");
        let Ended::Stopped { next, why, .. } = &e else { unreachable!() };
        assert!(why.contains("0123456789abcdef.full.landing"), "{why}");
        assert_eq!(next.contains("don't dispatch or land again yet"), perhaps_sent, "{next}");
        assert_eq!(next.contains("safe to repeat"), !perhaps_sent, "{next}");
        assert!(next.contains("./dev land"), "{next}");
    }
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
        (Rule54::PerhapsSent("no run shows it".into()), StopKind::NotMeasured),
    ] {
        let again = rule54 != Rule54::PerhapsSent("no run shows it".into());
        let mut f = Fake { rule54, ..Fake::default() };
        let ended = land(&mut f);
        assert_eq!(stopped_at(&ended), Some((Step::Rule54, kind)));
        assert_eq!(
            !format!("{ended:?}").contains("don't dispatch or land again yet"),
            again,
            "{ended:?}"
        );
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

/// The commits that a landing brought begin where main was right before the push. Main may have moved to a commit that the head holds
/// already (one branch lay under the other): then its commits are that landing's, not this one's.
#[test]
fn a_landing_says_where_main_was_right_before_it() {
    let onto = |mains: &[&str]| {
        let mut f = Fake {
            mains: mains.iter().map(|m| m.to_string()).collect(),
            ..Fake::default()
        };
        f.holds.push((HEAD.into(), MAIN2.into()));
        match land(&mut f) {
            Ended::Landed { onto, sha, .. } => (onto, sha),
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(onto(&[MAIN]), (MAIN.into(), HEAD.into()));
    assert_eq!(onto(&[MAIN, MAIN2]), (MAIN2.into(), HEAD.into()));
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

/// What a dry run could not find out is said as that, not as "no".
#[test]
fn a_dry_run_says_what_it_could_not_find_out() {
    let plan = |git_is_silent| {
        let mut f = Fake {
            ci: VecDeque::from([CiState::NoRun("none".into())]),
            round_due: Some(red7()),
            git_is_silent,
            ..Fake::default()
        };
        let (mut ev, _) = events();
        let out = land_queue(&mut f, &mut ev, &["a".to_string()], true);
        let Ended::Planned { lines, .. } = &out[0] else { panic!("{out:?}") };
        lines.join("\n")
    };
    let said = plan(false);
    assert!(
        said.contains("a failed-only round (since_run=7) first") && !said.contains("silent"),
        "control: {said}"
    );
    let said = plan(true);
    assert!(
        said.contains("whether it is in main already: not measured: git is silent"),
        "{said}"
    );
    assert!(
        said.contains("whether a failed-only round comes first is not known: git is silent"),
        "{said}"
    );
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
        .map(|v| v["SpanId"].as_str().unwrap())
        .collect();
    let ends: Vec<&str> = parsed
        .iter()
        .filter(|v| v["Event"] == "end")
        .map(|v| v["SpanId"].as_str().unwrap())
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
        console.lock().unwrap().iter().any(|l| l.contains("dispatch start")),
        "{:?}",
        console.lock().unwrap()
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

/// Decision 932 of 2026-12-23: the red-nightly hold is read before CI is dispatched, so a branch that cannot land costs no run. A refusal
/// stops the branch with the hold's own line and starts nothing; an unreadable hold stops it as not measured; a clear one goes on to
/// the dispatch. Positive control: the clear hold is asked once and the dispatch follows it.
#[test]
fn the_red_nightly_hold_is_read_before_ci_is_dispatched_and_a_refusal_starts_nothing() {
    let run = |nightly: Held| {
        let mut f = Fake {
            nightly,
            ci: VecDeque::from([CiState::NoRun("none".into()), CiState::Green { run: 9 }]),
            ..Fake::default()
        };
        let (mut ev, _) = events();
        let out = land_queue(&mut f, &mut ev, &["a".to_string()], false);
        (out, f.calls)
    };
    let (out, calls) = run(Held::Landable);
    assert!(matches!(&out[0], Ended::Landed { run: 9, .. }), "{out:?}");
    let pos = |what: &str, calls: &[String]| calls.iter().position(|c| c.starts_with(what));
    assert!(pos("nightly-hold", &calls) < pos("dispatch", &calls), "{calls:?}");
    for (held, kind) in [
        (Held::Refused("a red job has no fix".into()), StopKind::Refused),
        (Held::NotHeld("no token".into()), StopKind::NotMeasured),
    ] {
        let (out, calls) = run(held);
        assert_eq!(stopped_at(&out[0]), Some((Step::NightlyHold, kind)), "{out:?}");
        assert!(pos("dispatch", &calls).is_none() && pos("prepare", &calls).is_none(), "{calls:?}");
    }
}

/// Decision 926 of 2026-12-23: a landing never waits for the nightly. No port reads a clock or a setting before its CI dispatch (the
/// fake has none), so with no run of the head it dispatches one and lands whatever the hour.
#[test]
fn a_landing_with_no_run_of_its_head_dispatches_one_and_lands_with_no_clock_or_setting_asked() {
    let mut f = Fake {
        ci: VecDeque::from([CiState::NoRun("none".into()), CiState::Green { run: 9 }]),
        ..Fake::default()
    };
    let (mut ev, _) = events();
    let out = land_queue(&mut f, &mut ev, &["a".to_string()], false);
    assert!(matches!(&out[0], Ended::Landed { run: 9, .. }), "{out:?}");
    assert!(has(&f, "dispatch a"), "{:?}", f.calls);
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
        console.lock().unwrap().iter().any(|l| l.contains("[with main's tool m1")),
        "{:?}",
        console.lock().unwrap()
    );
}

#[test]
fn both_the_full_run_and_the_failed_only_round_dispatch_as_a_landing() {
    // Without `--landing` the run's token carries no role: it writes no test-cache records, publishes no tool, switches no app on and
    // yields to nobody (the five train-only mechanisms, ER-21). A change that drops the flag from either dispatch fails here.
    let full = dispatch_args("ci/x", Some(MAIN), None);
    let round = dispatch_args("ci/x", Some(MAIN), Some(10950));
    for (what, args) in [("the full run", &full), ("the failed-only round", &round)] {
        assert!(args.iter().any(|a| a == "--landing"), "{what}: {args:?}");
        assert_eq!(&args[..3], ["ci", "dispatch", "ci.yml"], "{what}");
        let at = args.iter().position(|a| a == "--ref").unwrap();
        assert_eq!(args[at + 1], "ci/x", "{what}");
        let at = args.iter().position(|a| a == "--main").unwrap();
        assert_eq!(args[at + 1], MAIN, "{what}");
    }
    assert!(!full.iter().any(|a| a == "--input"), "{full:?}");
    let at = round.iter().position(|a| a == "--input").unwrap();
    assert_eq!(round[at + 1], "since_run=10950");
}

// ---- The run beside the push check (roadmap 1881) ----

/// A branch that holds main, whose head has no pass record; `ci` is what each look at its runs finds.
fn unchecked(ci: &[CiState]) -> Fake {
    Fake {
        record: None,
        ci: ci.iter().cloned().collect(),
        ..Fake::default()
    }
}

fn no_run() -> CiState {
    CiState::NoRun("no run".into())
}

fn place(f: &Fake, call: &str) -> usize {
    let at = f.calls.iter().position(|c| c == call);
    at.unwrap_or_else(|| panic!("{call} is missing: {:?}", f.calls))
}

#[test]
fn the_run_of_a_head_that_origin_has_starts_before_its_push_check_and_both_must_be_green() {
    let mut f = unchecked(&[no_run(), CiState::Running { run: 9 }, CiState::Green { run: 9 }]);
    let e = land(&mut f);
    assert!(matches!(&e, Ended::Landed { run: 9, .. }), "{e:?}");
    assert!(
        place(&f, "release-growth a b") < place(&f, "dispatch fix/x"),
        "land's commits come first"
    );
    assert!(place(&f, "dispatch fix/x") < place(&f, "push-check") && place(&f, "push-check") < place(&f, "wait 9"));
    assert!(place(&f, "waited 9") < place(&f, "push-main b"));
    assert_eq!(f.calls.iter().filter(|c| c.starts_with("dispatch")).count(), 1);
    assert!(
        !f.calls.iter().any(|c| c.starts_with("push-branch") || c.starts_with("cancel")),
        "{:?}",
        f.calls
    );

    // The run is red: main stays.
    let mut f = unchecked(&[
        no_run(),
        CiState::Red {
            run: 9,
            reason: "a job".into(),
        },
    ]);
    f.faults = VecDeque::from([Faults::Real {
        job: "crates".into(),
        error: "a test".into(),
        url: "u".into(),
    }]);
    let e = land(&mut f);
    assert_eq!(stopped_at(&e), Some((Step::Verdict, StopKind::Red)), "{e:?}");
    assert!(has(&f, "push-check") && f.pushed.is_none());
}

#[test]
fn a_red_push_check_cancels_the_run_that_the_landing_started_and_main_stays() {
    let mut f = unchecked(&[no_run()]);
    f.push_check = Err("fmt".into());
    let e = land(&mut f);
    let Ended::Stopped {
        step: Step::PushCheck,
        kind: StopKind::Red,
        why,
        ..
    } = &e
    else {
        panic!("{e:?}")
    };
    assert!(why.contains("fmt") && why.contains("run 9: cancel sent"), "{why}");
    assert!(place(&f, "push-check") < place(&f, "cancel 9") && f.pushed.is_none());
    assert!(!has(&f, "wait 9"));

    // The cancel can't be sent: the stop is still the push check's, and says that the run may go on and how to end it.
    let mut f = unchecked(&[no_run()]);
    (f.push_check, f.cancel) = (Err("fmt".into()), Err("the server does not answer".into()));
    let e = land(&mut f);
    let Ended::Stopped {
        step: Step::PushCheck,
        kind: StopKind::Red,
        why,
        next,
        ..
    } = &e
    else {
        panic!("{e:?}")
    };
    assert!(why.contains("may still go on") && why.contains("does not answer"), "{why}");
    assert!(next.contains("./dev ci cancel 9"), "{next}");
}

#[test]
fn a_run_that_somebody_started_is_used_and_never_cancelled() {
    let by_hand = [CiState::Running { run: 5 }, CiState::Running { run: 5 }, CiState::Green { run: 5 }];
    let mut f = unchecked(&by_hand);
    let e = land(&mut f);
    assert!(matches!(&e, Ended::Landed { run: 5, .. }), "{e:?}");
    assert!(place(&f, "push-check") < place(&f, "wait 5"));

    let mut red = unchecked(&by_hand);
    red.push_check = Err("fmt".into());
    let e = land(&mut red);
    assert_eq!(stopped_at(&e), Some((Step::PushCheck, StopKind::Red)));
    let Ended::Stopped { why, .. } = &e else { panic!("{e:?}") };
    assert!(why.contains("fmt") && why.contains("`./dev ci cancel 5`"), "{why}");
    for f in [&f, &red] {
        assert!(
            !f.calls.iter().any(|c| c.starts_with("dispatch") || c.starts_with("cancel")),
            "{:?}",
            f.calls
        );
    }
}

fn a_red(run: u64) -> crate::ci_runs::first_red::Red {
    crate::ci_runs::first_red::Red {
        run,
        job: "crate".into(),
        job_id: 77,
        url: "https://ci.example/77".into(),
        what: "failed both tries: bin a::t; first error: panicked".into(),
        stops: true,
    }
}

/// Decision 933: the landing stops the run that it started at the first real red, waits until it has ended, and says job, test and error.
#[test]
fn the_first_real_red_stops_the_run_that_the_landing_started() {
    let mut f = unchecked(&[no_run(), CiState::Running { run: 9 }]);
    f.first_red = VecDeque::from([Some(a_red(9))]);
    let e = land(&mut f);
    let Ended::Stopped {
        step: Step::Wait,
        kind: StopKind::Red,
        why,
        ..
    } = &e
    else {
        panic!("{e:?}")
    };
    assert!(
        why.contains("bin a::t") && why.contains("\"crate\"") && why.contains("run 9: cancel sent"),
        "{why}"
    );
    assert!(place(&f, "wait 9") < place(&f, "cancel 9") && place(&f, "cancel 9") < place(&f, "wait-end 9"));
    assert_eq!(f.calls.iter().filter(|c| c.starts_with("cancel")).count(), 1);
    assert!(f.pushed.is_none());

    // The run is dispatched after the push check: the same.
    let mut f = Fake {
        ci: VecDeque::from([no_run()]),
        first_red: VecDeque::from([Some(a_red(9))]),
        ..Fake::default()
    };
    let e = land(&mut f);
    assert_eq!(stopped_at(&e), Some((Step::Wait, StopKind::Red)), "{e:?}");
    assert!(has(&f, "cancel 9") && f.pushed.is_none());
}

#[test]
fn a_red_run_that_somebody_else_started_is_named_and_goes_on() {
    let mut f = unchecked(&[CiState::Running { run: 5 }, CiState::Running { run: 5 }]);
    f.first_red = VecDeque::from([Some(a_red(5))]);
    let e = land(&mut f);
    let Ended::Stopped {
        kind: StopKind::Red, why, ..
    } = &e
    else {
        panic!("{e:?}")
    };
    assert!(why.contains("run 5 goes on: this landing did not start it"), "{why}");
    assert!(!f.calls.iter().any(|c| c.starts_with("cancel")), "{:?}", f.calls);
    assert!(f.pushed.is_none());
}

/// The answer to the cancel got lost: it is asked for once more. When that is lost too, or the run is not seen to end, that is said.
#[test]
fn a_stop_that_is_not_known_to_have_worked_is_never_called_done() {
    let start = || {
        let mut f = unchecked(&[no_run(), CiState::Running { run: 9 }]);
        f.first_red = VecDeque::from([Some(a_red(9))]);
        f
    };
    let why_of = |f: &mut Fake| match land(f) {
        Ended::Stopped {
            kind: StopKind::Red, why, ..
        } => why,
        e => panic!("{e:?}"),
    };
    let mut f = start();
    f.cancels = VecDeque::from([Err("timed out".into())]);
    let why = why_of(&mut f);
    assert!(why.contains("run 9: cancel sent") && !why.contains("may still go on"), "{why}");
    assert_eq!(f.calls.iter().filter(|c| *c == "cancel 9").count(), 2);

    let mut f = start();
    f.cancel = Err("timed out".into());
    f.end_after_cancel = Err("no answer".into());
    let why = why_of(&mut f);
    assert!(
        why.contains("may still go on") && why.contains("whether run 9 has ended is not known"),
        "{why}"
    );
    assert_eq!(f.calls.iter().filter(|c| *c == "cancel 9").count(), 2, "asked twice, not for ever");
}

/// The run that was started beside the push check is the only one, also when the reader doesn't find it afterwards.
#[test]
fn a_run_that_the_reader_does_not_find_is_not_started_again() {
    let mut f = unchecked(&[no_run(), no_run()]);
    let e = land(&mut f);
    assert_eq!(stopped_at(&e), Some((Step::Verdict, StopKind::NotMeasured)), "{e:?}");
    let Ended::Stopped { why, .. } = &e else { panic!("{e:?}") };
    assert!(why.contains("has started run 9"), "{why}");
    assert_eq!(f.calls.iter().filter(|c| c.starts_with("dispatch")).count(), 1, "{:?}", f.calls);
}

/// Main moves while the run and the push check go: the branch gets the new main, a check and a run of its own.
#[test]
fn a_main_that_moved_meanwhile_is_merged_and_the_run_beside_the_check_does_not_count() {
    let mut f = unchecked(&[no_run(), CiState::Green { run: 9 }, no_run(), CiState::Green { run: 9 }]);
    f.mains = VecDeque::from([MAIN.to_string(), MAIN2.to_string()]);
    let e = land(&mut f);
    assert!(matches!(&e, Ended::Landed { sha, merged: true, .. } if sha == MERGED), "{e:?}");
    assert_eq!(f.calls.iter().filter(|c| c.starts_with("dispatch")).count(), 2, "{:?}", f.calls);
    assert_eq!(f.pushed.as_deref(), Some(MERGED));
}

#[test]
fn a_failed_only_round_that_is_due_waits_for_the_push_check() {
    let mut f = unchecked(&[no_run(), no_run(), CiState::Green { run: 9 }]);
    f.round_due = Some(Due {
        run: 3,
        head: MAIN2.into(),
    });
    let e = land(&mut f);
    assert!(matches!(&e, Ended::Landed { run: 9, .. }), "{e:?}");
    assert!(place(&f, "push-check") < place(&f, "round fix/x since 3"));
    assert!(place(&f, "round fix/x since 3") < place(&f, "dispatch fix/x"));
}

// ---- Overlap (decision 788 a) and the slim push check (decision 788 b) ----

const HEAD_B: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
const MERGED_B: &str = "ffffffffffffffffffffffffffffffffffffffff";
const MAIN3: &str = "9999999999999999999999999999999999999999";

/// Two branches, `a` and `b`, both behind main. `a` merges to MERGED and is tested by run 9; `b` is prepared on MERGED (it merges to
/// MERGED_B there) and is tested by run 10. Main is MAIN2 while `a` is tested and MERGED after it landed; the queue's wait holds until the
/// forked world has run its push check, so the overlap is proved, not raced.
fn two_branches() -> Fake {
    Fake {
        can_fork: true,
        await_prep: true,
        mains: VecDeque::from([MAIN2.to_string(), MAIN2.to_string(), MERGED.to_string()]),
        head_of: vec![("a".into(), HEAD.into()), ("b".into(), HEAD_B.into())],
        merge_by_main: vec![(MERGED.into(), Ok(Merge::Made(MERGED_B.into())))],
        ci: VecDeque::from([
            CiState::NoRun("none".into()),
            CiState::Green { run: 9 },
            CiState::NoRun("none".into()),
            CiState::Green { run: 10 },
        ]),
        push_detail: "27 passed; SKIPPED here, left to the landing CI run (ER-8, not passed): tests crates".into(),
        ..Fake::default()
    }
}

fn queue(f: &mut Fake) -> (Vec<Ended>, Events) {
    let (mut ev, _) = events();
    let out = land_queue(f, &mut ev, &["a".to_string(), "b".to_string()], false);
    (out, ev)
}

fn at(trace: &[String], call: &str) -> usize {
    trace
        .iter()
        .position(|c| c == call)
        .unwrap_or_else(|| panic!("{call} is missing: {trace:#?}"))
}

#[test]
fn the_next_branch_is_prepared_while_the_one_before_it_is_in_ci_and_its_prepared_merge_is_used_when_that_one_lands() {
    let mut f = two_branches();
    let (out, ev) = queue(&mut f);
    assert!(
        matches!(&out[0], Ended::Landed { branch, sha, .. } if branch == "a" && sha == MERGED),
        "{out:?}"
    );
    assert!(
        matches!(&out[1], Ended::Landed { branch, sha, run: 10, merged: true, .. } if branch == "b" && sha == MERGED_B),
        "b lands on the merge that was prepared: {out:?}"
    );
    let t = f.trace();
    // The preparation merges A's head (the tip main will have), checks it, and pushes and dispatches nothing.
    assert!(t.contains(&"prep: merge d".to_string()), "{t:#?}");
    assert!(at(&t, "prep: merge d") < at(&t, "prep: merge-check") && at(&t, "prep: merge-check") < at(&t, "prep: push-check"));
    assert!(
        !t.iter().any(|c| c.starts_with("prep: push") && c != "prep: push-check"),
        "the preparation pushes nothing: {t:#?}"
    );
    assert!(
        !t.iter().any(|c| c.starts_with("prep: dispatch") || c.starts_with("prep: wait")),
        "{t:#?}"
    );
    // It ran while A's counting run was being waited on: before that wait ended, before A landed.
    assert!(at(&t, "prep: push-check") < at(&t, "main: waited 9"), "{t:#?}");
    assert!(at(&t, "prep: push-check") < at(&t, "main: push-main d"), "{t:#?}");
    // B is not merged or checked again on the queue's own world: the prepared merge is pushed and tested.
    assert!(!t.contains(&"main: merge d".to_string()), "{t:#?}");
    assert_eq!(
        t.iter().filter(|c| c.ends_with("push-check")).count(),
        2,
        "one push check each for a and b, none repeated: {t:#?}"
    );
    assert!(at(&t, "main: push-main d") < at(&t, "main: push-branch b f"), "{t:#?}");
    let log = ev.lines().join("\n");
    assert!(
        log.contains("using the merge prepared while the branch before it was tested"),
        "{log}"
    );
}

/// The branch before it changed the tool, so main's tool is now another one than the preparation's push check ran with. The prepared merge
/// is still main plus the branch: it is pushed as it is (no second merge, merge check or numbering; before this a second merge of the same
/// tree was made, c1fff2e47f on 9b2be3ec48's tree in land 20261221101827), and only the push check, an input that changed, runs again.
#[test]
fn a_changed_tool_keeps_the_prepared_merge_and_runs_only_its_push_check_again() {
    let mut f = two_branches();
    f.tool_by_rev = vec![(MERGED.into(), "t2".into())];
    let (out, ev) = queue(&mut f);
    assert!(
        matches!(&out[1], Ended::Landed { branch, sha, .. } if branch == "b" && sha == MERGED_B),
        "{out:?}"
    );
    let t = f.trace();
    assert!(!t.contains(&"main: merge d".to_string()), "no second merge: {t:#?}");
    assert_eq!(
        t.iter().filter(|c| c.ends_with("push-check")).count(),
        3,
        "a, b prepared, and b again with the new tool: {t:#?}"
    );
    assert!(at(&t, "main: push-main d") < at(&t, "main: push-branch b f"), "{t:#?}");
    let log = ev.lines().join("\n");
    assert!(log.contains("only its push check runs again"), "{log}");
    // Control: the same queue with an unchanged tool checks b once.
    let mut g = two_branches();
    let (_, _) = queue(&mut g);
    assert_eq!(g.trace().iter().filter(|c| c.ends_with("push-check")).count(), 2);
    // A merge-check rule the branch before it just landed binds this merge too: with the new tool the prepared merge is checked again.
    assert!(
        f.checked.iter().any(|m| m == &["f".repeat(40)]),
        "b's prepared merge is checked with the new tool: {:?}",
        f.checked
    );
    assert!(
        !g.checked.iter().any(|m| m == &["f".repeat(40)]),
        "control: an unchanged tool checks it once, when it was made: {:?}",
        g.checked
    );
}

/// A merge check that is red with the new tool stops the branch before its push check and before anything is pushed.
#[test]
fn a_changed_tool_that_turns_the_merge_check_red_stops_the_branch_before_its_push_check() {
    let mut f = two_branches();
    f.tool_by_rev = vec![(MERGED.into(), "t2".into())];
    f.red_merge = Some("f".repeat(40));
    let (out, _) = queue(&mut f);
    assert!(!matches!(&out[1], Ended::Landed { .. }), "{out:?}");
    let t = f.trace();
    assert!(!t.contains(&"main: push-branch b f".to_string()), "{t:#?}");
}

#[test]
fn the_next_branch_is_dispatched_only_after_the_one_before_it_has_landed_and_only_one_branch_is_pushed_to_main_at_a_time() {
    let mut f = two_branches();
    let (_, _) = queue(&mut f);
    let t = f.trace();
    let landed_a = at(&t, "main: push-main d");
    let dispatch_b = at(&t, "main: dispatch b");
    assert!(
        landed_a < dispatch_b,
        "B's counting run is on its exact final merged commit, after A landed: {t:#?}"
    );
    assert!(at(&t, "main: ls-remote") < dispatch_b);
    let mains: Vec<&String> = t.iter().filter(|c| c.starts_with("main: push-main")).collect();
    assert_eq!(mains, ["main: push-main d", "main: push-main f"], "A then B, one at a time: {t:#?}");
    assert!(
        !t.iter().any(|c| c.starts_with("prep: push-main")),
        "the preparation never pushes main"
    );
    assert!(dispatch_b < at(&t, "main: push-main f"));
}

#[test]
fn a_red_branch_drops_the_preparation_of_the_next_and_the_queue_stops_there() {
    let mut f = two_branches();
    f.held = Held::Refused("red".into());
    let (out, ev) = queue(&mut f);
    assert_eq!(out.len(), 1, "{out:?}");
    assert!(matches!(&out[0], Ended::Stopped { branch, .. } if branch == "a"));
    let t = f.trace();
    assert!(t.contains(&"prep: push-check".to_string()), "it was prepared meanwhile: {t:#?}");
    assert!(
        !t.contains(&"main: head b".to_string()) && !t.iter().any(|c| c.starts_with("main: push-branch b")),
        "{t:#?}"
    );
    let log = ev.lines().join("\n");
    assert!(log.contains("dropped: the branch before it was stopped (refused)"), "{log}");
}

#[test]
fn a_main_that_moved_some_other_way_sends_the_next_branch_back_to_a_merge_of_the_real_main() {
    let mut f = two_branches();
    // After A landed, main is MAIN3, not the MERGED the preparation merged.
    f.mains = VecDeque::from([MAIN2.to_string(), MAIN2.to_string(), MAIN3.to_string()]);
    f.merge_by_main.push((MAIN3.into(), Ok(Merge::Made(MERGED_B.into()))));
    let (out, ev) = queue(&mut f);
    assert!(matches!(&out[1], Ended::Landed { branch, .. } if branch == "b"), "{out:?}");
    let t = f.trace();
    assert!(t.contains(&"main: merge 9".to_string()), "B merged the real main again: {t:#?}");
    assert!(at(&t, "main: merge 9") < at(&t, "main: push-branch b f"), "{t:#?}");
    let log = ev.lines().join("\n");
    assert!(log.contains("the preparation of b is not used (main is 9999999999"), "{log}");
}

#[test]
fn a_preparation_is_usable_only_for_its_branch_on_exactly_the_main_it_merged_and_the_head_it_started_from() {
    let p = Prepared {
        branch: "b".into(),
        from: HEAD_B.into(),
        main: MERGED.into(),
        head: MERGED_B.into(),
        tool_main: "t1".into(),
        tool_head: "t1".into(),
        assigned: Vec::new(),
    };
    let none = std::collections::BTreeSet::new();
    assert_eq!(usable(&p, "b", MERGED, HEAD_B, &none), Ok(()));
    assert!(usable(&p, "c", MERGED, HEAD_B, &none).unwrap_err().contains("made for b"));
    let moved = usable(&p, "b", MAIN3, HEAD_B, &none).unwrap_err();
    assert!(
        moved.contains("main is 9999999999") && moved.contains("main moved another way"),
        "{moved}"
    );
    let retooled = Prepared {
        tool_head: "t2".into(),
        ..p.clone()
    };
    assert_eq!(
        usable(&retooled, "b", MERGED, HEAD_B, &none),
        Ok(()),
        "a changed tool re-runs the check, not the merge"
    );
    assert!(tool_changed(&retooled) && !tool_changed(&p));
    let pushed = usable(&p, "b", MERGED, MAIN3, &none).unwrap_err();
    assert!(pushed.contains("pushed again"), "{pushed}");
    // A number it assigned that another branch took meanwhile makes it unusable; one nobody took does not.
    let numbered = Prepared {
        assigned: vec![("alpha".into(), 130), ("beta".into(), 131)],
        ..p.clone()
    };
    assert_eq!(usable(&numbered, "b", MERGED, HEAD_B, &[7, 132].into()), Ok(()));
    let clash = usable(&numbered, "b", MERGED, HEAD_B, &[131].into()).unwrap_err();
    assert!(
        clash.contains("NEW-beta was numbered 131") && clash.contains("taken on origin"),
        "{clash}"
    );
}

#[test]
fn a_branch_that_conflicts_is_skipped_and_the_next_is_merged_in_its_turn_with_nothing_prepared() {
    let mut f = two_branches();
    f.merge = Ok(Merge::Conflict("x.rs".into()));
    f.merge_by_main.clear();
    let (out, _) = queue(&mut f);
    assert!(matches!(&out[0], Ended::Skipped { branch, .. } if branch == "a"), "{out:?}");
    let t = f.trace();
    assert!(
        !t.iter().any(|c| c.starts_with("fork")),
        "nothing was made ready: a never reached a final head: {t:#?}"
    );
    assert!(
        t.contains(&"main: merge c".to_string()) && t.iter().filter(|c| c.starts_with("main: merge")).count() == 2,
        "{t:#?}"
    );
}

#[test]
fn a_world_that_cannot_be_forked_lands_the_queue_one_branch_after_another_as_before() {
    let mut f = two_branches();
    f.can_fork = false;
    f.await_prep = false;
    let (out, ev) = queue(&mut f);
    assert!(out.iter().all(|e| matches!(e, Ended::Landed { .. })), "{out:?}");
    assert!(!f.trace().iter().any(|c| c.starts_with("prep:")));
    assert!(ev.lines().join("\n").contains("is not prepared in the background"));
}

#[test]
fn the_overlap_is_logged_with_a_start_and_an_end_that_say_what_was_decided() {
    let mut f = two_branches();
    let (_, ev) = queue(&mut f);
    let parsed: Vec<serde_json::Value> = ev.lines().iter().map(|l| serde_json::from_str(l).unwrap()).collect();
    let ov: Vec<&serde_json::Value> = parsed.iter().filter(|v| v["Step"] == "overlap").collect();
    assert_eq!(ov.len(), 2, "one start and one end: {ov:?}");
    assert_eq!(ov[0]["Event"], "start");
    assert_eq!(ov[1]["Event"], "end");
    assert_eq!(ov[0]["SpanId"], ov[1]["SpanId"]);
    assert!(ov[1]["Detail"].as_str().unwrap().starts_with("ready: "), "{:?}", ov[1]);
    // Every event of the preparation names its branch.
    assert!(parsed.iter().any(|v| v["Step"] == "push-check" && v["Branch"] == "b"));
    let mut ids: Vec<&str> = parsed.iter().filter_map(|v| v["SpanId"].as_str()).collect();
    let n = ids.len();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(
        ids.len() * 2,
        n,
        "each id is used by one start and one end, so two threads never shared one"
    );
}

/// Decision 788 b: the push check's detail reaches the step's end event as the port gave it: the skipped rows are named as skipped.
#[test]
fn the_push_check_step_says_which_rows_were_skipped_and_never_that_they_passed() {
    let mut f = two_branches();
    f.can_fork = false;
    f.await_prep = false;
    let (_, ev) = queue(&mut f);
    let ends: Vec<serde_json::Value> = ev
        .lines()
        .iter()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
        .filter(|v| v["Step"] == "push-check" && v["Event"] == "end")
        .collect();
    assert_eq!(ends.len(), 2);
    for e in &ends {
        let d = e["Detail"].as_str().unwrap();
        assert!(
            d.contains("SKIPPED here") && d.contains("not passed") && d.contains("tests crates"),
            "{d}"
        );
    }
}

fn log_of(ev: &Events) -> String {
    ev.lines().join("\n")
}

fn landed(out: &[Ended], branch: &str) -> bool {
    out.iter().any(|e| matches!(e, Ended::Landed { branch: b, .. } if b == branch))
}

#[test]
fn a_branch_pushed_again_during_the_overlap_is_merged_again_onto_the_real_main() {
    let mut f = two_branches();
    // The preparation read HEAD_B; when b's turn comes origin/b is another commit.
    f.prep_heads = vec![("a".into(), HEAD.into()), ("b".into(), HEAD_B.into())];
    f.head_of = vec![("a".into(), HEAD.into()), ("b".into(), MAIN3.into())];
    f.merge_by_main.push((MERGED.into(), Ok(Merge::Made(MERGED_B.into()))));
    let (out, ev) = queue(&mut f);
    assert!(landed(&out, "b"), "{out:?}");
    assert!(
        f.trace().contains(&"main: merge d".to_string()),
        "b was merged on the queue's world: {:#?}",
        f.trace()
    );
    assert!(log_of(&ev).contains("was pushed again"), "{}", log_of(&ev));
}

#[test]
fn a_branch_that_landed_at_another_commit_after_a_second_round_drops_the_preparation() {
    let mut f = two_branches();
    // Main moves while a is tested: a merges MAIN2 first, then MAIN3, and lands the second merge.
    f.mains = VecDeque::from([MAIN2.to_string(), MAIN3.to_string(), MAIN3.to_string()]);
    f.merge_by_main
        .push((MAIN3.into(), Ok(Merge::Made("7777777777777777777777777777777777777777".into()))));
    f.ci = VecDeque::from([
        CiState::NoRun("n".into()),
        CiState::Green { run: 9 },
        CiState::NoRun("n".into()),
        CiState::Green { run: 10 },
        CiState::NoRun("n".into()),
        CiState::Green { run: 11 },
    ]);
    let (out, ev) = queue(&mut f);
    assert!(
        matches!(&out[0], Ended::Landed { branch, sha, .. } if branch == "a" && sha.starts_with("7777")),
        "{out:?}"
    );
    assert!(
        log_of(&ev).contains("dropped: the branch before landed 7777777777, not the dddddddddd it merged"),
        "{}",
        log_of(&ev)
    );
    assert!(
        f.trace()
            .iter()
            .any(|c| c.starts_with("main: merge") && c != "main: merge c" && c != "main: merge 9"),
        "{:#?}",
        f.trace()
    );
}

#[test]
fn the_forks_own_merge_failing_is_dropped_and_the_branch_is_merged_in_its_turn() {
    let mut f = two_branches();
    f.await_call = "prep: merge d";
    f.prep_merge = Some(Err("the fork's merge broke".into()));
    let (out, ev) = queue(&mut f);
    assert!(landed(&out, "b"), "{out:?}");
    let log = log_of(&ev);
    assert!(
        log.contains("the fork's merge broke") && log.contains("dropped, the branch is merged and checked again"),
        "{log}"
    );
    assert!(f.trace().contains(&"main: merge d".to_string()));
}

#[test]
fn the_forks_own_push_check_failing_is_dropped_and_the_branch_is_checked_in_its_turn() {
    let mut f = two_branches();
    f.prep_push_check = Some(Err("clippy red in the fork".into()));
    let (out, ev) = queue(&mut f);
    assert!(landed(&out, "b"), "{out:?}");
    assert!(log_of(&ev).contains("clippy red in the fork"), "{}", log_of(&ev));
    assert_eq!(
        f.trace().iter().filter(|c| c.ends_with("push-check")).count(),
        3,
        "a, the fork's, and b again in its turn"
    );
}

#[test]
fn a_panic_in_the_preparation_thread_is_logged_and_the_branch_is_merged_in_its_turn() {
    let mut f = two_branches();
    f.await_call = "prep: merge d";
    f.prep_panics = true;
    let (out, ev) = queue(&mut f);
    assert!(landed(&out, "b"), "{out:?}");
    assert!(log_of(&ev).contains("the preparation thread panicked"), "{}", log_of(&ev));
}

#[test]
fn a_next_branch_that_already_holds_main_has_nothing_to_prepare_and_nothing_to_merge_or_push() {
    let mut f = two_branches();
    f.await_call = "prep: head b";
    f.holds.push((HEAD_B.into(), MERGED.into()));
    let (out, ev) = queue(&mut f);
    assert!(landed(&out, "b"), "{out:?}");
    assert!(log_of(&ev).contains("nothing to prepare"), "{}", log_of(&ev));
    let t = f.trace();
    assert!(
        !t.iter()
            .any(|c| c.starts_with("prep: merge") || c.starts_with("main: push-branch b")),
        "{t:#?}"
    );
}

#[test]
fn a_queue_that_ends_early_never_leaves_the_preparation_running() {
    let mut f = two_branches();
    let (mut ev, _) = events();
    let mut ov = Overlap::for_next(Some("b"));
    ov.start(&mut f, &mut ev, MERGED);
    drop(ov);
    assert!(
        f.trace().iter().any(|c| c == "prep: push-check"),
        "the thread was joined, so its work is all there: {:#?}",
        f.trace()
    );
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

/// A landing's merge check once built the merged tree's tool itself under its generator's 300 s limit (the push-names landing: 239 s and
/// 214 s in the two before). The tool and the prerequisites are made first, each as its own step, and the merge check starts after both.
#[test]
fn the_trees_tool_and_prerequisites_are_made_before_the_merge_check_each_as_its_own_phase() {
    let mut f = Fake {
        mains: VecDeque::from([MAIN2.to_string()]),
        ci: VecDeque::from([CiState::NoRun("no run".into()), CiState::Green { run: 9 }]),
        ..Fake::default()
    };
    let e = land(&mut f);
    assert!(matches!(&e, Ended::Landed { .. }), "{e:?}");
    let pos = |c: &str| {
        f.calls
            .iter()
            .position(|x| x == c)
            .unwrap_or_else(|| panic!("{c} missing: {:?}", f.calls))
    };
    assert!(
        pos("merge c") < pos("tree-tool") && pos("tree-tool") < pos("prerequisites") && pos("prerequisites") < pos("merge-check"),
        "{:?}",
        f.calls
    );
    // the slot is switched (prepare) before the prerequisites are looked at, so a kept `node_modules` is judged by its content key on the new tree
    let prepared = f.calls.iter().position(|c| c.starts_with("prepare ")).expect("prepare ran");
    assert!(prepared < pos("prerequisites"), "{:?}", f.calls);
    assert_eq!(
        f.calls.iter().filter(|c| *c == "tree-tool").count(),
        1,
        "made once, not again: {:?}",
        f.calls
    );
    assert_eq!(Step::TreeTool.name(), "tree-tool");
    assert_eq!(Step::Prerequisites.name(), "prerequisites");
}

/// The path of a branch that already holds main has no merge check, but its numbering and push check start the tree's tool all the same: the
/// tool and the prerequisites are made first there too, before anything that could build them inside a limit.
#[test]
fn a_branch_that_holds_main_has_the_tool_and_prerequisites_made_before_its_rules_are_numbered() {
    let mut f = Fake::default();
    let e = land(&mut f);
    assert!(matches!(&e, Ended::Landed { merged: false, .. }), "{e:?}");
    let pos = |c: &str| {
        f.calls
            .iter()
            .position(|x| x == c)
            .unwrap_or_else(|| panic!("{c} missing: {:?}", f.calls))
    };
    assert!(
        pos("tree-tool") < pos("prerequisites") && pos("prerequisites") < pos("number-rules b"),
        "{:?}",
        f.calls
    );
    let mut g = Fake {
        tree_tool: Err("no tool".into()),
        ..Fake::default()
    };
    let e = land(&mut g);
    assert_eq!(stopped_at(&e), Some((Step::TreeTool, StopKind::NotMeasured)));
    assert!(
        !g.calls.iter().any(|c| c.starts_with("number-rules") || c.starts_with("push")),
        "{:?}",
        g.calls
    );
}

/// A branch that already holds main skipped its merge check, and nothing required it (it was run by hand twice). Now `land` checks the
/// branch's newest merge of main: a bad one stops the landing red before anything is pushed; a clean one is checked once.
#[test]
fn a_branch_that_holds_main_has_its_newest_merge_of_main_checked_and_a_bad_one_stops_it() {
    let mut f = Fake {
        main_merges: vec![MERGED.into()],
        merge_check: Err("Hunks dropped".into()),
        ..Fake::default()
    };
    let e = land(&mut f);
    assert_eq!(stopped_at(&e), Some((Step::MergeCheck, StopKind::Red)), "{e:?}");
    assert!(
        !f.calls.iter().any(|c| c.starts_with("push-") || c.starts_with("number-rules")),
        "{:?}",
        f.calls
    );
    // the control: the same branch with a clean merge is checked once and lands
    let mut f = Fake {
        main_merges: vec![MERGED.into(), NUMBERED.into()],
        ..Fake::default()
    };
    let e = land(&mut f);
    assert!(matches!(&e, Ended::Landed { merged: false, .. }), "{e:?}");
    assert_eq!(
        f.checked,
        [vec![MERGED.to_string(), NUMBERED.to_string()]],
        "every merge the branch adds is checked, in one call"
    );
}

/// A branch behind main has its own new merge checked, and also the older merges it adds (a merge of main it made before, a merged
/// sub-branch): a red one stops the landing before the push check and the dispatch, not at the push to main after the full CI run.
#[test]
fn a_branch_behind_main_has_its_older_merges_checked_too_and_a_red_one_stops_before_the_dispatch() {
    const OLDER: &str = "abababababababababababababababababababab";
    let mut f = Fake {
        mains: VecDeque::from([MAIN2.to_string()]),
        main_merges: vec![OLDER.into(), MERGED.into()],
        merge_check: Err("[whole-file] docs/gates.toml".into()),
        ..Fake::default()
    };
    let e = land(&mut f);
    assert_eq!(stopped_at(&e), Some((Step::MergeCheck, StopKind::Red)), "{e:?}");
    assert_eq!(
        f.checked,
        [vec![OLDER.to_string(), MERGED.to_string()]],
        "the new merge and the older one, in one call: {:?}",
        f.calls
    );
    assert!(
        !f.calls
            .iter()
            .any(|c| c == "push-check" || c.starts_with("dispatch") || c.starts_with("push-branch")),
        "{:?}",
        f.calls
    );
    // the control: the same branch with a clean older merge goes on to the push check
    let mut f = Fake {
        mains: VecDeque::from([MAIN2.to_string()]),
        main_merges: vec![OLDER.into(), MERGED.into()],
        ..Fake::default()
    };
    land(&mut f);
    assert_eq!(f.checked, [vec![OLDER.to_string(), MERGED.to_string()]]);
    assert!(has(&f, "push-check"), "{:?}", f.calls);
}

/// The push check of an unchanged head that holds main: it runs when no recorded green pre-push covers exactly this commit, and is
/// skipped (with a line naming the record) when one does.
#[test]
fn a_branch_that_holds_main_runs_the_push_check_without_a_record_and_skips_it_with_one() {
    let mut f = Fake {
        record: None,
        ..Fake::default()
    };
    let e = land(&mut f);
    assert!(matches!(&e, Ended::Landed { merged: false, .. }), "{e:?}");
    assert!(has(&f, "push-check"), "no record: the push check runs: {:?}", f.calls);
    let (mut ev, _) = events();
    let mut f = Fake {
        record: Some("records/b.json".into()),
        ..Fake::default()
    };
    let e = land_one(&mut f, &mut ev, "fix/x");
    assert!(matches!(&e, Ended::Landed { merged: false, .. }), "{e:?}");
    assert!(!has(&f, "push-check"), "a record covers this commit: {:?}", f.calls);
    let said = ev.lines().join("\n");
    assert!(said.contains("skipped") && said.contains("records/b.json"), "{said}");
}

/// A tool that cannot be built, or a prerequisite that cannot be made, ends the landing as not measured at its own step: the merge check
/// never ran (it would have built the tool itself, under its own limit), and nothing was pushed.
#[test]
fn a_tool_or_prerequisite_that_cannot_be_made_stops_before_the_merge_check_ran() {
    let lacks = || Fake {
        mains: VecDeque::from([MAIN2.to_string()]),
        ..Fake::default()
    };
    let cases: [(Fake, Step); 2] = [
        (
            Fake {
                tree_tool: Err("./dev --print-binary: the tool does not build".into()),
                ..lacks()
            },
            Step::TreeTool,
        ),
        (
            Fake {
                prerequisites: Err("worktree ready: node-modules failed".into()),
                ..lacks()
            },
            Step::Prerequisites,
        ),
    ];
    for (mut f, step) in cases {
        assert_eq!(stopped_at(&land(&mut f)), Some((step, StopKind::NotMeasured)));
        assert!(!has(&f, "merge-check"), "{:?}", f.calls);
        assert!(!f.calls.iter().any(|c| c.starts_with("push-")), "{:?}", f.calls);
    }
}

const RELEASED: &str = "ffffffffffffffffffffffffffffffffffffffff";

/// Decision 811: the growth approvals main already carries are removed from the merged tree after the numbering and before the push
/// check, so the head that is checked, tested and landed is the one without them; each removal is an event with the check and the digest.
#[test]
fn a_used_up_growth_approval_is_removed_before_the_push_check_and_the_commit_is_what_lands() {
    let mut f = Fake {
        mains: VecDeque::from([MAIN2.to_string()]),
        released: Some(Ok(Released {
            head: RELEASED.into(),
            removed: vec![("C173".into(), "e29892b9".into())],
        })),
        ci: VecDeque::from([CiState::NoRun("no run".into()), CiState::Green { run: 9 }]),
        ..Fake::default()
    };
    f.holds.push((RELEASED.into(), MAIN2.into()));
    let (mut ev, _) = events();
    let e = land_one(&mut f, &mut ev, "fix/x");
    assert!(matches!(&e, Ended::Landed { sha, .. } if sha == RELEASED), "{e:?}");
    let order: Vec<&str> = f.calls.iter().map(String::as_str).collect();
    let pos = |c: &str| {
        order
            .iter()
            .position(|x| *x == c)
            .unwrap_or_else(|| panic!("{c} missing: {order:?}"))
    };
    assert!(
        pos("merge-check") < pos("number-rules d")
            && pos("number-rules d") < pos("release-growth c d")
            && pos("release-growth c d") < pos("push-check"),
        "{order:?}"
    );
    assert!(order.contains(&"push-branch fix/x f"), "the released head is pushed: {order:?}");
    let log = ev.lines().join("\n");
    for want in [
        "\"Event\":\"growth-approval-removed\"",
        "\"Check\":\"C173\"",
        "\"Digest\":\"e29892b9\"",
    ] {
        assert!(log.contains(want), "events.clef lacks {want}: {log}");
    }
}

#[test]
fn a_release_that_fails_stops_the_landing_before_anything_is_pushed() {
    let mut f = Fake {
        mains: VecDeque::from([MAIN2.to_string()]),
        released: Some(Err("docs/gates.toml is not valid TOML".into())),
        ..Fake::default()
    };
    let e = land(&mut f);
    assert_eq!(stopped_at(&e), Some((Step::ReleaseGrowth, StopKind::Red)), "{e:?}");
    assert!(!f.calls.iter().any(|c| c.starts_with("push-")), "{:?}", f.calls);
}

const NUMBERED_B: &str = "1111111111111111111111111111111111111111";

/// Review of the 788 merge: the rules of a prepared merge are numbered in the preparation, between its merge check and its push check,
/// so the head the push check judged is the one that is pushed, tested and landed. The queue's own world numbers nothing for it. It goes
/// red when `number_rules` is taken out of `merge_checked`: the preparation's head is then the unnumbered merge.
#[test]
fn the_rules_of_a_prepared_merge_are_numbered_in_the_preparation_and_the_numbered_head_is_pushed_and_landed() {
    let mut f = two_branches();
    f.numbering_by_head = vec![(
        MERGED_B.into(),
        Numbering {
            head: NUMBERED_B.into(),
            assigned: vec![("alpha".into(), 130)],
        },
    )];
    f.holds.push((NUMBERED_B.into(), MERGED.into()));
    let (out, ev) = queue(&mut f);
    assert!(
        matches!(&out[1], Ended::Landed { branch, sha, merged: true, .. } if branch == "b" && sha == NUMBERED_B),
        "b lands on the numbered head: {out:?}"
    );
    let t = f.trace();
    assert!(
        at(&t, "prep: merge-check") < at(&t, "prep: number-rules f")
            && at(&t, "prep: number-rules f") < at(&t, "prep: release-growth d 1")
            && at(&t, "prep: release-growth d 1") < at(&t, "prep: push-check"),
        "numbered between the merge check and the push check, in the preparation: {t:#?}"
    );
    assert!(
        !t.iter().any(|c| c.starts_with("main: number-rules f")),
        "the queue's world does not number it again: {t:#?}"
    );
    assert!(
        at(&t, "main: push-main d") < at(&t, "main: push-branch b 1"),
        "the numbered head is pushed: {t:#?}"
    );
    assert!(
        t.contains(&"main: landing-held 1".to_string()),
        "and it is the head that is judged: {t:#?}"
    );
    assert!(
        !t.contains(&"main: push-branch b f".to_string()),
        "the unnumbered merge is never pushed: {t:#?}"
    );
    assert!(ev.lines().join("\n").contains("\"Number\":130"), "the assignment is in events.clef");
}

/// A number the preparation assigned that another branch took while it waited: the preparation is not used, the real main is merged and
/// numbered again. The numbers taken are read only for a preparation that numbered a rule, and a read that fails is never a free number.
#[test]
fn a_preparation_whose_assigned_number_was_taken_while_it_waited_is_merged_and_numbered_again() {
    let prepared_with = |taken: Result<std::collections::BTreeSet<u32>, String>| {
        let mut f = two_branches();
        f.numbering_by_head = vec![(
            MERGED_B.into(),
            Numbering {
                head: NUMBERED_B.into(),
                assigned: vec![("alpha".into(), 130)],
            },
        )];
        f.holds.push((NUMBERED_B.into(), MERGED.into()));
        f.taken = taken;
        f
    };
    // Free: the preparation is used, the numbers were looked at once and the queue's world numbers nothing again.
    let mut free = prepared_with(Ok([7].into()));
    let (out, _) = queue(&mut free);
    assert!(matches!(&out[1], Ended::Landed { sha, .. } if sha == NUMBERED_B), "{out:?}");
    let t = free.trace();
    assert_eq!(t.iter().filter(|c| c.as_str() == "main: taken-numbers").count(), 1, "{t:#?}");
    assert!(!t.contains(&"main: number-rules f".to_string()), "{t:#?}");
    // Taken, or not readable: not used.
    for taken in [Ok([130].into()), Err("origin cannot be read".to_string())] {
        let mut f = prepared_with(taken);
        let (out, ev) = queue(&mut f);
        assert!(matches!(&out[1], Ended::Landed { branch, .. } if branch == "b"), "{out:?}");
        let t = f.trace();
        assert!(t.contains(&"main: merge d".to_string()), "the real main is merged again: {t:#?}");
        assert!(
            at(&t, "main: merge d") < at(&t, "main: number-rules f"),
            "and numbered again: {t:#?}"
        );
        let log = ev.lines().join("\n");
        assert!(log.contains("the preparation of b is not used"), "{log}");
    }
}

/// The retry hint of a fix-items step that failed is the command the landing ran, `--note` included, built from the one argument list.
#[test]
fn the_retry_hint_of_the_fix_items_step_is_the_landing_s_own_command_with_the_note_flag() {
    let mut f = Fake {
        fix_items_err: Some("the server did not answer".into()),
        ..Fake::default()
    };
    let e = land(&mut f);
    let Ended::Landed { notes, .. } = &e else { panic!("{e:?}") };
    let hint = notes
        .iter()
        .find(|n| n.contains("fix items of run 7 not filed"))
        .unwrap_or_else(|| panic!("{notes:?}"));
    let want = format!("`./dev {}`", real::fix_items_args(HEAD, 7, None).join(" "));
    assert!(hint.contains(&want) && hint.contains("--note"), "{hint}");
}

/// Decision 796: a queue of two or more is test-merged first, pairwise; the lines go to the events and the queue goes on whatever they say.
#[test]
fn a_queue_of_two_gets_its_preflight_lines_in_the_events_and_a_queue_of_one_gets_none() {
    let mut f = Fake {
        preflight_answer: Some(Ok(vec![
            preflight::Line::Ok("a".into()),
            preflight::Line::ConflictWith {
                branch: "b".into(),
                other: "a".into(),
                paths: vec!["x.rs".into()],
            },
        ])),
        ..Fake::default()
    };
    f.heads = VecDeque::from([HEAD.to_string(), MERGED.to_string()]);
    let (mut ev, console) = events();
    let out = land_queue(&mut f, &mut ev, &["a".to_string(), "b".to_string()], true);
    assert_eq!(out.len(), 2, "{out:?}");
    assert_eq!(f.preflight_asked, vec![vec!["a".to_string(), "b".to_string()]]);
    let text = console.lock().unwrap().join("\n");
    assert!(text.contains("preflight: a: ok"), "{text}");
    assert!(text.contains("preflight: b: conflict with a: x.rs"), "{text}");
    assert!(
        text.contains("1 of 2 branch(es) conflict; nothing was pushed or dispatched"),
        "{text}"
    );
    // A queue of one has no pair to test.
    let mut one = Fake::default();
    let (mut ev, _) = events();
    land_queue(&mut one, &mut ev, &["a".to_string()], true);
    assert!(one.preflight_asked.is_empty());
}

/// The preflight only informs: one that cannot run is one note and the landing goes on.
#[test]
fn a_preflight_that_cannot_run_is_one_note_and_the_queue_goes_on() {
    let mut f = Fake {
        preflight_answer: Some(Err("git merge-tree did not run".into())),
        ..Fake::default()
    };
    f.heads = VecDeque::from([HEAD.to_string(), MERGED.to_string()]);
    let (mut ev, console) = events();
    let out = land_queue(&mut f, &mut ev, &["a".to_string(), "b".to_string()], true);
    assert_eq!(out.len(), 2, "{out:?}");
    assert!(
        console
            .lock()
            .unwrap()
            .join("\n")
            .contains("preflight: not measured: git merge-tree did not run")
    );
}

fn records_in(path: &std::path::Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// Decision 714: each branch that ends leaves a line with its hours, rounds and CI runs, a skipped one too.
#[test]
fn each_landing_and_each_skip_leaves_one_record_with_its_rounds_and_ci_runs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("land-records.jsonl");
    let mut f = Fake {
        mains: VecDeque::from([MAIN2.to_string()]),
        merge: Ok(Merge::Conflict("a.rs".into())),
        start: RecordStart {
            head: HEAD.into(),
            first_commit_at: Some("2026-12-01T00:00:00Z".into()),
        },
        ..Fake::default()
    };
    f.heads = VecDeque::from([HEAD.to_string(), MERGED.to_string()]);
    let (ev, _) = events();
    let mut ev = ev.with_records(path.clone());
    let out = land_queue(&mut f, &mut ev, &["a".to_string(), "b".to_string()], false);
    assert!(
        matches!(&out[0], Ended::Skipped { .. }) && matches!(&out[1], Ended::Landed { .. }),
        "{out:?}"
    );
    let recs = records_in(&path);
    assert_eq!(recs.len(), 2, "{recs:?}");
    assert_eq!(
        (recs[0]["branch"].as_str(), recs[0]["outcome"].as_str()),
        (Some("a"), Some("skipped"))
    );
    assert_eq!(
        (recs[1]["branch"].as_str(), recs[1]["outcome"].as_str()),
        (Some("b"), Some("landed"))
    );
    // The first branch was merged once and the landed one took one round; the counts come from the run, never guessed.
    assert_eq!(recs[0]["rounds"], 1, "{}", recs[0]);
    assert_eq!(recs[1]["rounds"], 1, "{}", recs[1]);
    assert!(recs[1]["hours"].as_f64().unwrap() > 100.0, "{}", recs[1]);
    assert_eq!(recs[1]["run"], 7, "{}", recs[1]);
    // Nothing was dispatched for either: the skipped one never reached CI and the landed one reused a green run already there.
    assert_eq!(recs[0]["ci_runs"], 0, "{}", recs[0]);
    assert_eq!(recs[1]["ci_runs"], 0, "{}", recs[1]);
}

/// A landing with a failed-only round before its full run counts both CI runs (user decision 759 and 714).
#[test]
fn a_failed_only_round_and_the_full_run_are_two_ci_runs_in_the_record() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("land-records.jsonl");
    let mut f = Fake {
        ci: VecDeque::from([CiState::NoRun("a new head after a fix".into()), CiState::Green { run: 9 }]),
        round_due: Some(red7()),
        ..Fake::default()
    };
    let (ev, _) = events();
    let mut ev = ev.with_records(path.clone());
    let out = land_queue(&mut f, &mut ev, &["fix/x".to_string()], false);
    assert!(matches!(&out[0], Ended::Landed { run: 9, .. }), "{out:?}");
    let recs = records_in(&path);
    assert_eq!(recs.len(), 1, "{recs:?}");
    assert_eq!(recs[0]["ci_runs"], 2, "the failed-only round and the full run: {}", recs[0]);
}

/// The preflight is one traced step with a start and an end event (and so a duration), and its failure is `not measured`, never a stop.
#[test]
fn the_preflight_is_a_traced_step_that_ends_not_measured_when_it_fails() {
    let (mut ev, _) = events();
    let mut f = Fake {
        preflight_answer: Some(Err("git merge-tree did not run".into())),
        ..Fake::default()
    };
    land_queue(&mut f, &mut ev, &["a".to_string(), "b".to_string()], true);
    let events: Vec<serde_json::Value> = ev.lines().iter().map(|l| serde_json::from_str(l).unwrap()).collect();
    let of = |kind: &str| events.iter().find(|e| e["Step"] == "preflight" && e["Event"] == kind);
    let (start, end) = (of("start").expect("a start event"), of("end").expect("an end event"));
    assert_eq!(start["SpanId"], end["SpanId"], "one id for both");
    assert_eq!(end["Outcome"], "not measured", "{end}");
    assert_eq!(end["DurationMs"], 2000, "{end}");
    assert!(end["Detail"].as_str().unwrap().contains("git merge-tree did not run"), "{end}");
    assert!(
        of("stop").is_none() && events.iter().all(|e| e["Event"] != "stop"),
        "a failed preflight is no stop"
    );
}

/// A dry run plans and records nothing.
#[test]
fn a_dry_run_writes_no_record() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("land-records.jsonl");
    let (ev, _) = events();
    let mut ev = ev.with_records(path.clone());
    let mut f = Fake::default();
    land_queue(&mut f, &mut ev, &["a".to_string()], true);
    assert!(!path.try_exists().unwrap());
}

#[test]
fn the_stale_base_warning_of_a_dispatch_is_found_in_its_output_for_the_console() {
    let search = crate::ci_runs::green::BaseSearch {
        base: None,
        refused: vec![crate::ci_runs::green::Refusal {
            sha: "a".repeat(40),
            why: "run 7: red".into(),
        }],
    };
    let warning = search.stale_warning().unwrap();
    let output = format!("landing run: testing the diff\n{warning}\nrun 12\n");
    assert_eq!(Warnings::default().in_piece(&output), [warning.as_str()]);
    // Positive control: a dispatch whose base is main's newest prints none.
    assert!(
        Warnings::default()
            .in_piece("landing run: testing the diff from abc\nrun 12\n")
            .is_empty()
    );
    // A line that comes in two pieces is shown once, whole.
    let (a, b) = output.split_at(output.find(&warning).unwrap() + 15);
    let mut seen = Warnings::default();
    assert!(seen.in_piece(a).is_empty());
    assert_eq!(seen.in_piece(b), [warning]);
}
