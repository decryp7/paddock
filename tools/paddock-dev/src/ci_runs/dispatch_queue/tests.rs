// ci-runs-reader: the tests of the trial queue, over the fake runs API
//! The trial queue against a fake runs API and real ticket files in a temporary folder.

use super::*;
use crate::http::Http;
use crate::wait::Clock;
use serde_json::{Value, json};
use std::collections::VecDeque;

const SERVER: &str = "https://gitea.invalid";
const REPO: &str = "decryp7/paddock";

/// The run lists the fake server answers with, in order (the last one repeats).
struct Runs {
    lists: VecDeque<Value>,
}

impl Runs {
    fn new(lists: Vec<Value>) -> Runs {
        Runs { lists: lists.into() }
    }
}

impl Http for Runs {
    fn get_json(&mut self, url: &str, token: &str) -> Result<Value, String> {
        assert!(!token.is_empty());
        assert!(url.contains("/actions/runs?"), "{url}");
        Ok(if self.lists.len() > 1 {
            self.lists.pop_front().unwrap()
        } else {
            self.lists[0].clone()
        })
    }
    fn post_json(&mut self, url: &str, _token: &str, _body: &Value) -> Result<Value, String> {
        panic!("the queue never sends a dispatch: {url}");
    }
}

/// A clock that moves only when the wait sleeps.
struct Fake(Duration);
impl Clock for Fake {
    fn elapsed(&self) -> Duration {
        self.0
    }
    fn sleep(&mut self, d: Duration) {
        self.0 += d;
    }
}

/// The reservation: free, or held by a named sequence.
struct Reservation(Option<&'static str>);
impl Held for Reservation {
    fn holder(&mut self) -> Result<Option<String>, String> {
        Ok(self.0.map(str::to_string))
    }
}

/// `(id, workflow, ref, status)` as the run list shows them (event `workflow_dispatch`).
fn list(runs: &[(u64, &str, &str, &str)]) -> Value {
    json!({"total_count": runs.len(), "workflow_runs": runs.iter().map(|(id, wf, r, st)| json!({
        "id": id, "path": format!("{wf}@refs/heads/{r}"), "status": st, "event": "workflow_dispatch", "head_sha": "abc"
    })).collect::<Vec<_>>()})
}

fn target() -> Target<'static> {
    Target {
        server: SERVER,
        repo: REPO,
        token: "t",
    }
}

fn me() -> ProcessId {
    ProcessId::new(std::process::id(), StartTime::from_micros(1_000))
}

fn other(pid: u32) -> ProcessId {
    ProcessId::new(pid, StartTime::from_micros(2_000))
}

/// Waits for a turn with a backstop of `limit`; returns the result and the log.
fn wait(
    queue: &Queue,
    ticket: &mut Ticket,
    runs: Vec<Value>,
    reservation: Option<&'static str>,
    limit: Duration,
) -> (Result<Result<Duration, Dispatched>, String>, String) {
    let mut log = Vec::new();
    let mut clock = Fake(Duration::ZERO);
    let got = wait_turn(
        &mut Runs::new(runs),
        &target(),
        queue,
        ticket,
        &mut Reservation(reservation),
        &mut clock,
        limit,
        Duration::from_secs(15),
        &mut log,
        None,
    );
    (got, String::from_utf8(log).unwrap())
}

fn queue() -> (tempfile::TempDir, Queue) {
    let dir = tempfile::tempdir().unwrap();
    let q = Queue::new(dir.path().join("queue"));
    (dir, q)
}

#[test]
fn a_ticket_name_says_who_holds_it_and_reads_back() {
    let seen = Seen {
        seq: 42,
        holder: other(77),
        admitted: true,
        label: label_of("fix/a.b c"),
    };
    assert_eq!(seen.label, "fix_a_b_c");
    assert_eq!(Seen::parse(&seen.file_name()), Some(seen));
    assert_eq!(Seen::parse("making.1.2.tmp"), None);
    assert_eq!(Seen::parse("x.ticket"), None);
}

#[test]
fn only_a_builders_trial_is_queued_not_a_member_trial_or_a_train() {
    assert!(is_builder_trial("trial/fix/x") && is_builder_trial("refs/heads/trial/x"));
    assert!(
        !is_builder_trial("trial/sync/member/abc"),
        "an integrator's member trial is train work"
    );
    assert!(!is_builder_trial("train/2026-12-12-bk") && !is_builder_trial("main"));
    let run = |git_ref: &str, title: &str| crate::ci_runs::client::RunInfo {
        id: 1,
        path: format!("ci.yml@{git_ref}"),
        event: "workflow_dispatch".into(),
        status: "queued".into(),
        conclusion: String::new(),
        head_sha: "h".into(),
        head_branch: String::new(),
        created_at: String::new(),
        run_attempt: 1,
        title: title.into(),
    };
    let landing = "ci [dispatch 0123456789abcdef.full.landing]";
    assert!(goes_first(&run("refs/heads/train/x", "")) && goes_first(&run("refs/heads/throwaway/rule54-train-x-abc-1", "")));
    assert!(goes_first(&run("refs/heads/ci/x", landing)), "a declared landing goes first");
    assert!(!goes_first(&run("refs/heads/ci/x", "")) && !goes_first(&run("refs/heads/trial/x", landing)));
}

#[test]
fn a_trial_waits_behind_a_train_run_and_goes_when_it_is_over() {
    let (_dir, q) = queue();
    let mut t = q.join("fix/x", 10, me()).unwrap();
    let busy = list(&[(9248, "ci.yml", "train/2026-12-12-bk", "in_progress")]);
    let (got, log) = wait(&q, &mut t, vec![busy.clone(), busy, list(&[])], None, Duration::from_secs(3600));
    assert!(matches!(got, Ok(Ok(w)) if w == Duration::from_secs(30)), "{got:?}");
    assert!(
        log.contains("place 1 of 1; waits behind: run 9248 (ci.yml, in_progress) on train/2026-12-12-bk goes first"),
        "{log}"
    );
    assert!(t.seen().admitted);
}

#[test]
fn a_trial_waits_behind_a_rule_54_run_of_any_workflow() {
    let (_dir, q) = queue();
    let mut t = q.join("fix/x", 10, me()).unwrap();
    let busy = list(&[(9300, "debrief.yml", "throwaway/rule54-train-bk-abc123-1", "queued")]);
    let (got, log) = wait(&q, &mut t, vec![busy], None, Duration::from_secs(60));
    assert!(matches!(got, Ok(Err(Dispatched::StillBusy { .. }))), "{got:?}");
    assert!(
        log.contains("run 9300 (debrief.yml, queued) on throwaway/rule54-train-bk-abc123-1 goes first"),
        "{log}"
    );
    assert!(!t.seen().admitted, "never admitted while rule 54 runs");
}

#[test]
fn a_trial_waits_while_the_train_sequence_holds_the_reservation() {
    let (_dir, q) = queue();
    let mut t = q.join("fix/x", 10, me()).unwrap();
    let (got, log) = wait(&q, &mut t, vec![list(&[])], Some("train bk sequence"), Duration::from_secs(60));
    assert!(matches!(got, Ok(Err(Dispatched::StillBusy { .. }))), "{got:?}");
    assert!(log.contains("a train's CI sequence holds the runners (train bk sequence)"), "{log}");
}

#[test]
fn a_third_trial_waits_while_two_run() {
    let (_dir, q) = queue();
    let mut t = q.join("fix/third", 10, me()).unwrap();
    let two = list(&[(1, "ci.yml", "trial/fix/a", "in_progress"), (2, "ci.yml", "trial/fix/b", "queued")]);
    let one = list(&[(2, "ci.yml", "trial/fix/b", "queued")]);
    let (got, log) = wait(&q, &mut t, vec![two.clone(), two, one], None, Duration::from_secs(3600));
    assert!(matches!(got, Ok(Ok(w)) if w == Duration::from_secs(30)), "{got:?}");
    assert!(
        log.contains("2 trials run (at most 2 at once): run 1 (ci.yml, in_progress) on trial/fix/a, run 2"),
        "{log}"
    );
    // With two running and none finishing, it never gets in.
    let (_dir2, q2) = queue();
    let mut t2 = q2.join("fix/third", 10, me()).unwrap();
    let two = list(&[(1, "ci.yml", "trial/fix/a", "in_progress"), (2, "ci.yml", "trial/fix/b", "queued")]);
    let (got, _) = wait(&q2, &mut t2, vec![two], None, Duration::from_secs(600));
    assert!(matches!(got, Ok(Err(Dispatched::StillBusy { .. }))), "{got:?}");
    assert!(!t2.seen().admitted);
}

#[test]
fn a_member_trial_on_the_server_does_not_count_against_the_builders() {
    let (_dir, q) = queue();
    let mut t = q.join("fix/x", 10, me()).unwrap();
    let runs = list(&[
        (1, "ci.yml", "trial/sync/m/abc", "in_progress"),
        (2, "ci.yml", "trial/sync/n/def", "in_progress"),
        (3, "ci.yml", "trial/fix/a", "in_progress"),
    ]);
    let (got, _) = wait(&q, &mut t, vec![runs], None, Duration::from_secs(60));
    assert!(matches!(got, Ok(Ok(w)) if w.is_zero()), "{got:?}");
}

#[test]
fn trials_go_in_the_order_they_came_and_say_their_place() {
    let (_dir, q) = queue();
    let mut first = q.join("fix/first", 10, other(900)).unwrap();
    let mut second = q.join("fix/second", 20, me()).unwrap();
    // The second one waits behind the first, with nothing else running.
    let (got, log) = wait(&q, &mut second, vec![list(&[])], None, Duration::from_secs(60));
    assert!(matches!(got, Ok(Err(Dispatched::StillBusy { .. }))), "{got:?}");
    assert!(log.contains("place 2 of 2; waits behind: trial fix_first (pid 900"), "{log}");
    // The first one goes; its admitted ticket then counts against the cap, not as someone ahead.
    let (got, _) = wait(&q, &mut first, vec![list(&[])], None, Duration::from_secs(60));
    assert!(matches!(got, Ok(Ok(_))), "{got:?}");
    let (got, _) = wait(&q, &mut second, vec![list(&[])], None, Duration::from_secs(60));
    assert!(matches!(got, Ok(Ok(_))), "one admitted trial leaves room for the second: {got:?}");
}

#[test]
fn an_admitted_trial_whose_run_is_not_on_the_server_yet_still_counts() {
    let (_dir, q) = queue();
    let mut a = q.join("fix/a", 10, other(901)).unwrap();
    let mut b = q.join("fix/b", 20, other(902)).unwrap();
    let mut c = q.join("fix/c", 30, me()).unwrap();
    for t in [&mut a, &mut b] {
        let (got, _) = wait(&q, t, vec![list(&[])], None, Duration::from_secs(60));
        assert!(matches!(got, Ok(Ok(_))), "{got:?}");
    }
    let (got, log) = wait(&q, &mut c, vec![list(&[])], None, Duration::from_secs(60));
    assert!(matches!(got, Ok(Err(Dispatched::StillBusy { .. }))), "{got:?}");
    assert!(log.contains("2 trials run (at most 2 at once): trial fix_a"), "{log}");
}

#[test]
fn the_wait_for_a_turn_does_not_count_against_max() {
    // A 5 h wait behind two long trials, then the turn: `--max 4h` (a run's own limit) never ends it, as the old wait
    // (`yield_to_trains`, bounded by --max) ended four trials after 2 to 3 h.
    let (_dir, q) = queue();
    let mut t = q.join("fix/x", 10, me()).unwrap();
    let two = list(&[
        (1, "ci.yml", "trial/fix/a", "in_progress"),
        (2, "ci.yml", "trial/fix/b", "in_progress"),
    ]);
    let mut lists = vec![two; 5 * 240];
    lists.push(list(&[]));
    let max = Duration::from_secs(4 * 3600);
    assert!(
        turn_limit(max) > Duration::from_secs(6 * 3600),
        "the backstop is the throttle queue's, not --max"
    );
    let (got, _) = wait(&q, &mut t, lists, None, turn_limit(max));
    match got {
        Ok(Ok(waited)) => assert!(waited >= Duration::from_secs(5 * 3600) && waited > max, "{waited:?}"),
        other => panic!("a queued trial must not give up while it is queued: {other:?}"),
    }
    assert!(t.seen().admitted);
}

#[test]
fn a_dead_holders_slot_is_taken_over() {
    let (_dir, q) = queue();
    // Two trials run on the server, and a third was admitted by a dispatcher that was then killed: its ticket stays, its lock is gone.
    let dead = q.join("fix/dead", 5, other(903)).unwrap();
    let mut dead = dead;
    dead.admit().unwrap();
    let path = dead.abandon();
    assert!(path.exists(), "a killed holder leaves its file");
    let mut t = q.join("fix/live", 10, me()).unwrap();
    let one = list(&[(1, "ci.yml", "trial/fix/a", "in_progress")]);
    let (got, log) = wait(&q, &mut t, vec![one], None, Duration::from_secs(60));
    assert!(
        matches!(got, Ok(Ok(w)) if w.is_zero()),
        "the dead admitted ticket must not hold a slot: {got:?}"
    );
    assert!(log.contains("queue: took over the turn of fix_dead (pid 903"), "{log}");
    assert!(
        !path.exists(),
        "the dead holder's ticket is removed by the one that took the turn over"
    );
}

#[test]
fn a_dead_holder_waiting_ahead_does_not_hold_the_line() {
    let (_dir, q) = queue();
    let ahead = q.join("fix/ahead", 5, other(904)).unwrap();
    let _ = ahead.abandon();
    let mut t = q.join("fix/live", 10, me()).unwrap();
    let (got, _) = wait(&q, &mut t, vec![list(&[])], None, Duration::from_secs(60));
    assert!(matches!(got, Ok(Ok(_))), "{got:?}");
}

#[test]
fn a_live_holders_ticket_is_never_taken_over_and_dropping_removes_it() {
    let (_dir, q) = queue();
    let held = q.join("fix/held", 5, other(905)).unwrap();
    let held_path = held.path.clone();
    let mut t = q.join("fix/live", 10, me()).unwrap();
    let scan = q.scan(&t.path).unwrap();
    assert_eq!(scan.live.len(), 1, "{scan:?}");
    assert!(scan.taken_over.is_empty() && held_path.exists());
    let own = t.path.clone();
    let _ = &mut t;
    drop(t);
    assert!(!own.exists(), "the file goes with its holder");
    drop(held);
    assert!(!held_path.exists());
}

#[test]
fn a_ticket_that_is_still_being_made_is_not_read() {
    let (_dir, q) = queue();
    let t = q.join("fix/a", 5, me()).unwrap();
    std::fs::write(q.dir.join("making.99.5.tmp"), b"").unwrap();
    let scan = q.scan(&t.path).unwrap();
    assert!(scan.live.is_empty() && scan.taken_over.is_empty(), "{scan:?}");
    assert!(q.dir.join("making.99.5.tmp").exists());
}

#[test]
fn the_pure_decision_names_every_reason() {
    let view = View {
        first_runs: vec!["run 1 (ci.yml, queued) on train/x".into()],
        trial_runs: vec![(2, "run 2".into()), (3, "run 3".into())],
        reservation: Some("seq".into()),
        others: vec![Seen {
            seq: 1,
            holder: other(7),
            admitted: false,
            label: "a".into(),
        }],
    };
    match decide(&view, 5) {
        Verdict::Wait { place, of, behind } => {
            assert_eq!((place, of), (2, 2));
            assert_eq!(behind.len(), 4, "{behind:?}");
        }
        Verdict::Go => panic!("must wait"),
    }
    assert_eq!(decide(&View::default(), 5), Verdict::Go);
}

// ---- the nightly's quiet window (user decision 390): a dispatch that falls in it queues until it ends ----

use std::cell::Cell;

thread_local! {
    /// The wall time of the test, UTC minute of the day: set by the test, moved only by its clock's sleeps (ER-12, decision 358: no test
    /// reads the real clock).
    static MINUTE: Cell<u32> = const { Cell::new(0) };
}

fn wall_now() -> u32 {
    MINUTE.with(Cell::get)
}

/// A clock whose sleeps move both its elapsed time and the wall minute.
struct Wall {
    spent: Duration,
    start: u32,
}

impl Wall {
    fn at(hour: u32, minute: u32) -> Wall {
        let start = hour * 60 + minute;
        MINUTE.with(|m| m.set(start));
        Wall {
            spent: Duration::ZERO,
            start,
        }
    }
}

impl Clock for Wall {
    fn elapsed(&self) -> Duration {
        self.spent
    }
    fn sleep(&mut self, d: Duration) {
        self.spent += d;
        let minute = (self.start as u64 + self.spent.as_secs() / 60) % 1440;
        MINUTE.with(|m| m.set(minute as u32));
    }
}

fn quiet(expected: u32) -> Quiet {
    Quiet { expected, now: wall_now }
}

fn quiet_wait(clock: &mut Wall, expected: u32, limit: Duration) -> (Result<Duration, String>, String) {
    let mut log = Vec::new();
    let got = wait_quiet_window(&quiet(expected), clock, limit, Duration::from_secs(15), &mut log);
    (got, String::from_utf8(log).unwrap())
}

#[test]
fn a_dispatch_in_the_quiet_window_waits_until_it_ends_and_says_so() {
    // 20:45 UTC is 04:45 at UTC+8, inside the window (20:30 to 22:30 UTC): it waits for the end, not for --max.
    let mut clock = Wall::at(20, 45);
    let (got, log) = quiet_wait(&mut clock, 60, Duration::from_secs(8 * 3600));
    let waited = got.unwrap();
    assert!(
        waited >= Duration::from_secs(105 * 60) && waited < Duration::from_secs(106 * 60),
        "{waited:?}"
    );
    assert!(log.contains("waiting: quiet window until 22:30 UTC"), "{log}");
    assert_eq!(wall_now(), 22 * 60 + 30, "it went on at the end of the window");
    assert!(quiet(60).refusal().is_none());
}

#[test]
fn a_run_that_would_still_be_running_when_the_window_opens_waits_for_it_too() {
    let mut clock = Wall::at(20, 0);
    let (got, log) = quiet_wait(&mut clock, 60, Duration::from_secs(8 * 3600));
    assert!(
        got.unwrap() >= Duration::from_secs(150 * 60),
        "waits to 22:30, not only to the opening"
    );
    assert!(log.contains("waiting: quiet window until 22:30 UTC"), "{log}");
}

#[test]
fn outside_the_window_it_goes_at_once_and_says_nothing() {
    let mut clock = Wall::at(12, 0);
    let (got, log) = quiet_wait(&mut clock, 60, Duration::from_secs(60));
    assert_eq!(got, Ok(Duration::ZERO));
    assert!(!log.contains("waiting: quiet window"), "{log}");
}

#[test]
fn a_run_that_can_never_fit_outside_the_window_is_not_waited_for() {
    let mut clock = Wall::at(21, 0);
    let (got, _) = quiet_wait(&mut clock, 24 * 60, Duration::from_secs(60));
    assert_eq!(got, Ok(Duration::ZERO), "left to the last look before the POST, which refuses it");
    assert!(quiet(24 * 60).refusal().is_some());
}

#[test]
fn the_wait_for_the_window_has_a_backstop() {
    let mut clock = Wall::at(21, 0);
    let (got, log) = quiet_wait(&mut clock, 60, Duration::from_secs(10 * 60));
    let why = got.unwrap_err();
    assert!(why.contains("quiet window until 22:30 UTC") && why.contains("not --max"), "{why}");
    assert!(log.contains("limit 10m reached"), "{log}");
}
