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

/// `(id, workflow, ref, status)` as the run list shows them (event `workflow_dispatch`); a ref below `ci/` was dispatched as a landing.
fn list(runs: &[(u64, &str, &str, &str)]) -> Value {
    json!({"total_count": runs.len(), "workflow_runs": runs.iter().map(|(id, wf, r, st)| json!({
        "id": id, "path": format!("{wf}@refs/heads/{r}"), "status": st, "event": "workflow_dispatch", "head_sha": "abc",
        "display_title": if r.starts_with("ci/") { LANDING_TITLE } else { "" }
    })).collect::<Vec<_>>()})
}

/// The title of a run that was dispatched as a landing.
const LANDING_TITLE: &str = "ci [dispatch 0123456789abcdef.full.landing]";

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
fn wait(queue: &Queue, ticket: &mut Ticket, runs: Vec<Value>, limit: Duration) -> (Result<Result<Duration, Dispatched>, String>, String) {
    let mut log = Vec::new();
    let mut clock = Fake(Duration::ZERO);
    let got = wait_turn(
        &mut Runs::new(runs),
        &target(),
        queue,
        ticket,
        ("ci.yml", "trial/fix/mine"),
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

/// A ticket that can't be opened may have a holder that waits: it is no free turn.
#[test]
fn a_ticket_that_cannot_be_opened_is_not_passed_over() {
    let (_dir, q) = queue();
    let mine = q.join("fix/mine", 10, me()).unwrap();
    let theirs = Seen {
        seq: 0,
        holder: other(77),
        admitted: true,
        label: "theirs".into(),
    };
    assert!(q.scan(&mine.path).unwrap().live.is_empty());
    std::fs::create_dir(q.dir.join(theirs.file_name())).unwrap();
    let why = q.scan(&mine.path).unwrap_err();
    assert!(why.contains(&theirs.file_name()) && why.contains("is not known"), "{why}");
}

#[test]
fn only_a_trial_is_queued_and_a_landing_or_rule_54_goes_first() {
    assert!(is_trial("trial/fix/x") && is_trial("refs/heads/trial/x"));
    assert!(!is_trial("feat/x") && !is_trial("main"));
    let run = |git_ref: &str, title: &str| crate::ci_runs::client::RunInfo {
        id: 1,
        path: format!("ci.yml@{git_ref}"),
        event: "workflow_dispatch".into(),
        status: "queued".into(),
        conclusion: String::new(),
        head_sha: "h".into(),
        head_branch: String::new(),
        created_at: String::new(),
        completed_at: String::new(),
        run_attempt: 1,
        title: title.into(),
    };
    let landing = LANDING_TITLE;
    assert!(goes_first(&run("refs/heads/throwaway/rule54-x-abc-1", "")));
    assert!(goes_first(&run("refs/heads/ci/x", landing)), "a declared landing goes first");
    assert!(!goes_first(&run("refs/heads/ci/x", "")) && !goes_first(&run("refs/heads/trial/x", landing)));
}

#[test]
fn a_trial_waits_behind_a_landing_and_goes_when_it_is_over() {
    let (_dir, q) = queue();
    let mut t = q.join("fix/x", 10, me()).unwrap();
    let busy = list(&[(9248, "ci.yml", "ci/bk", "in_progress")]);
    let (got, log) = wait(&q, &mut t, vec![busy.clone(), busy, list(&[])], Duration::from_secs(3600));
    assert!(matches!(got, Ok(Ok(w)) if w == Duration::from_secs(30)), "{got:?}");
    assert!(
        log.contains("place 1 of 1; waits behind: run 9248 (ci.yml, in_progress) on ci/bk goes first"),
        "{log}"
    );
    assert!(t.seen().admitted);
}

#[test]
fn a_trial_waits_behind_a_rule_54_run_of_any_workflow() {
    let (_dir, q) = queue();
    let mut t = q.join("fix/x", 10, me()).unwrap();
    let busy = list(&[(9300, "debrief.yml", "throwaway/rule54-bk-abc123-1", "queued")]);
    let (got, log) = wait(&q, &mut t, vec![busy], Duration::from_secs(60));
    assert!(matches!(got, Ok(Err(Dispatched::StillBusy { .. }))), "{got:?}");
    assert!(
        log.contains("run 9300 (debrief.yml, queued) on throwaway/rule54-bk-abc123-1 goes first"),
        "{log}"
    );
    assert!(!t.seen().admitted, "never admitted while rule 54 runs");
}

#[test]
fn a_third_trial_waits_while_two_run() {
    let (_dir, q) = queue();
    let mut t = q.join("fix/third", 10, me()).unwrap();
    let two = list(&[(1, "ci.yml", "trial/fix/a", "in_progress"), (2, "ci.yml", "trial/fix/b", "queued")]);
    let one = list(&[(2, "ci.yml", "trial/fix/b", "queued")]);
    let (got, log) = wait(&q, &mut t, vec![two.clone(), two, one], Duration::from_secs(3600));
    assert!(matches!(got, Ok(Ok(w)) if w == Duration::from_secs(30)), "{got:?}");
    assert!(
        log.contains("2 trials run (at most 2 at once): run 1 (ci.yml, in_progress) on trial/fix/a, run 2"),
        "{log}"
    );
    // With two running and none finishing, it never gets in.
    let (_dir2, q2) = queue();
    let mut t2 = q2.join("fix/third", 10, me()).unwrap();
    let two = list(&[(1, "ci.yml", "trial/fix/a", "in_progress"), (2, "ci.yml", "trial/fix/b", "queued")]);
    let (got, _) = wait(&q2, &mut t2, vec![two], Duration::from_secs(600));
    assert!(matches!(got, Ok(Err(Dispatched::StillBusy { .. }))), "{got:?}");
    assert!(!t2.seen().admitted);
}

#[test]
fn trials_go_in_the_order_they_came_and_say_their_place() {
    let (_dir, q) = queue();
    let mut first = q.join("fix/first", 10, other(900)).unwrap();
    let mut second = q.join("fix/second", 20, me()).unwrap();
    // The second one waits behind the first, with nothing else running.
    let (got, log) = wait(&q, &mut second, vec![list(&[])], Duration::from_secs(60));
    assert!(matches!(got, Ok(Err(Dispatched::StillBusy { .. }))), "{got:?}");
    assert!(log.contains("place 2 of 2; waits behind: trial fix_first (pid 900"), "{log}");
    // The first one goes; its admitted ticket then counts against the cap, not as someone ahead.
    let (got, _) = wait(&q, &mut first, vec![list(&[])], Duration::from_secs(60));
    assert!(matches!(got, Ok(Ok(_))), "{got:?}");
    let (got, _) = wait(&q, &mut second, vec![list(&[])], Duration::from_secs(60));
    assert!(matches!(got, Ok(Ok(_))), "one admitted trial leaves room for the second: {got:?}");
}

#[test]
fn an_admitted_trial_whose_run_is_not_on_the_server_yet_still_counts() {
    let (_dir, q) = queue();
    let mut a = q.join("fix/a", 10, other(901)).unwrap();
    let mut b = q.join("fix/b", 20, other(902)).unwrap();
    let mut c = q.join("fix/c", 30, me()).unwrap();
    for t in [&mut a, &mut b] {
        let (got, _) = wait(&q, t, vec![list(&[])], Duration::from_secs(60));
        assert!(matches!(got, Ok(Ok(_))), "{got:?}");
    }
    let (got, log) = wait(&q, &mut c, vec![list(&[])], Duration::from_secs(60));
    assert!(matches!(got, Ok(Err(Dispatched::StillBusy { .. }))), "{got:?}");
    assert!(log.contains("2 trials run (at most 2 at once): trial fix_a"), "{log}");
}

#[test]
fn the_wait_for_a_turn_does_not_count_against_max() {
    // A 5 h wait behind two long trials, then the turn: `--max 4h` (a run's own limit) never ends it, as the old wait
    // (bounded by --max) ended four trials after 2 to 3 h.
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
    let (got, _) = wait(&q, &mut t, lists, turn_limit(max));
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
    assert!(path.try_exists().unwrap(), "a killed holder leaves its file");
    let mut t = q.join("fix/live", 10, me()).unwrap();
    let one = list(&[(1, "ci.yml", "trial/fix/a", "in_progress")]);
    let (got, log) = wait(&q, &mut t, vec![one], Duration::from_secs(60));
    assert!(
        matches!(got, Ok(Ok(w)) if w.is_zero()),
        "the dead admitted ticket must not hold a slot: {got:?}"
    );
    assert!(log.contains("queue: took over the turn of fix_dead (pid 903"), "{log}");
    assert!(
        !path.try_exists().unwrap(),
        "the dead holder's ticket is removed by the one that took the turn over"
    );
}

#[test]
fn a_dead_holder_waiting_ahead_does_not_hold_the_line() {
    let (_dir, q) = queue();
    let ahead = q.join("fix/ahead", 5, other(904)).unwrap();
    let _ = ahead.abandon();
    let mut t = q.join("fix/live", 10, me()).unwrap();
    let (got, _) = wait(&q, &mut t, vec![list(&[])], Duration::from_secs(60));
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
    assert!(scan.taken_over.is_empty() && held_path.try_exists().unwrap());
    let own = t.path.clone();
    let _ = &mut t;
    drop(t);
    assert!(!own.try_exists().unwrap(), "the file goes with its holder");
    drop(held);
    assert!(!held_path.try_exists().unwrap());
}

#[test]
fn a_ticket_that_is_still_being_made_is_not_read() {
    let (_dir, q) = queue();
    let t = q.join("fix/a", 5, me()).unwrap();
    std::fs::write(q.dir.join("making.99.5.tmp"), b"").unwrap();
    let scan = q.scan(&t.path).unwrap();
    assert!(scan.live.is_empty() && scan.taken_over.is_empty(), "{scan:?}");
    assert!(q.dir.join("making.99.5.tmp").try_exists().unwrap());
}

#[test]
fn the_pure_decision_names_every_reason() {
    let view = View {
        first_runs: vec!["run 1 (ci.yml, queued) on ci/x".into()],
        trial_runs: vec![(2, "run 2".into()), (3, "run 3".into())],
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
            assert_eq!(behind.len(), 3, "{behind:?}");
        }
        Verdict::Go => panic!("must wait"),
    }
    assert_eq!(decide(&View::default(), 5), Verdict::Go);
}

/// The reason from below and its next step stay, and the setting is named beside them.
#[test]
fn a_queue_folder_that_cannot_be_derived_names_both_ways_out() {
    let here = || Err(paddock_cli::CliError::failure("The current folder is gone.").with_hint("Change to one that is there."));
    let e = queue_root_from(&|_| None, &here).unwrap_err().text();
    assert!(
        e.starts_with("The current folder is gone. Change to one that is there. Or set PADDOCK_CI_QUEUE_ROOT"),
        "{e}"
    );
}

/// A red trial is repaired and sent again. Its own old run is cancelled by the new one, so it holds no place; one of another branch, of another
/// workflow or a run by schedule does.
#[test]
fn a_repaired_trial_does_not_wait_behind_the_run_that_it_replaces() {
    let turn = |runs: &[(u64, &str, &str, &str)]| {
        let dir = tempfile::tempdir().unwrap();
        let queue = Queue::new(dir.path().to_path_buf());
        let mut ticket = queue.join("fix/mine", 5, me()).unwrap();
        wait(&queue, &mut ticket, vec![list(runs)], Duration::from_secs(60))
            .0
            .unwrap()
            .is_ok()
    };
    let theirs = (1, "ci.yml", "trial/fix/a", "in_progress");
    assert!(turn(&[theirs, (2, "ci.yml", "trial/fix/mine", "in_progress")]));
    for held in [
        (2, "ci.yml", "trial/fix/mine-too", "in_progress"),
        (2, "debrief.yml", "trial/fix/mine", "in_progress"),
    ] {
        assert!(!turn(&[theirs, held]), "{held:?}");
    }
    assert!(
        !turn(&[
            (3, "ci.yml", "ci/land", "in_progress"),
            (2, "ci.yml", "trial/fix/mine", "in_progress")
        ]),
        "a landing goes first"
    );
}
