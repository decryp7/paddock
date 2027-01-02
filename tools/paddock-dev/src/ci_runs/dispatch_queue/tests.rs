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
    let q = Queue::new(Line::Trials, dir.path().join("queue"));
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

/// Whoever follows that line deletes a ticket: it names the command whose place it is, never the other line's.
#[test]
fn a_ticket_that_cannot_be_opened_names_the_command_of_its_line() {
    for (line, command) in [(Line::Trials, "`./dev ci dispatch`"), (Line::SingleRuns, "`./dev ci run-test`")] {
        let dir = tempfile::tempdir().unwrap();
        let q = Queue::new(line, dir.path().to_path_buf());
        let mine = q.join("fix/mine", 10, me()).unwrap();
        let theirs = Seen {
            seq: 0,
            holder: other(77),
            admitted: true,
            label: "theirs".into(),
        };
        std::fs::create_dir(q.dir.join(theirs.file_name())).unwrap();
        let why = q.scan(&mine.path).unwrap_err();
        assert!(why.contains(&format!("when no {command} runs here, delete it")), "{line:?}: {why}");
    }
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
        running: vec![(2, "run 2".into()), (3, "run 3".into())],
        others: vec![Seen {
            seq: 1,
            holder: other(7),
            admitted: false,
            label: "a".into(),
        }],
    };
    match decide(Line::Trials, &view, 5) {
        Verdict::Wait { place, of, behind } => {
            assert_eq!((place, of), (2, 2));
            assert_eq!(behind.len(), 3, "{behind:?}");
        }
        Verdict::Go => panic!("must wait"),
    }
    assert_eq!(decide(Line::Trials, &View::default(), 5), Verdict::Go);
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
        let queue = Queue::new(Line::Trials, dir.path().to_path_buf());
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

/// The server as a single test run sees it: the list of runs, and the jobs of each.
struct Linux {
    runs: VecDeque<Value>,
    /// What the server answers for the jobs of run 15873 (a landing) or 4 (the last single run), in order; the last one repeats.
    jobs: VecDeque<Result<Value, String>>,
    asked: usize,
}

impl Http for Linux {
    fn get_json(&mut self, url: &str, _token: &str) -> Result<Value, String> {
        if url.contains("/actions/runs?") {
            self.asked += 1;
            return Ok(next(&mut self.runs));
        }
        let is_known = ["/actions/runs/15873/jobs", "/actions/runs/4/jobs"]
            .iter()
            .any(|run| url.contains(run));
        assert!(is_known, "{url}");
        next(&mut self.jobs)
    }
    fn post_json(&mut self, url: &str, _token: &str, _body: &Value) -> Result<Value, String> {
        panic!("the queue never sends a dispatch: {url}");
    }
}

fn next<T: Clone>(answers: &mut VecDeque<T>) -> T {
    if answers.len() > 1 {
        answers.pop_front().unwrap()
    } else {
        answers[0].clone()
    }
}

/// `(name, label, status)` as the server lists the jobs of a run.
fn jobs(of: &[(&str, &str, &str)]) -> Result<Value, String> {
    let all: Vec<Value> = of
        .iter()
        .enumerate()
        .map(|(i, (name, label, status))| json!({"id": i + 1, "name": name, "labels": [label], "status": status}))
        .collect();
    Ok(json!({"total_count": all.len(), "jobs": all}))
}

/// Unfinished `run-test` runs with these titles, numbered from 1.
fn singles(titles: &[&str]) -> Vec<Value> {
    let run = |(i, title): (usize, &&str)| {
        json!({"id": i + 1, "path": "run-test.yml@refs/heads/fix/x", "status": "in_progress", "event": "workflow_dispatch",
               "head_sha": "abc", "display_title": title})
    };
    titles.iter().enumerate().map(run).collect()
}

fn with(mut runs: Vec<Value>, more: &[(u64, &str, &str, &str)]) -> Value {
    runs.extend(list(more)["workflow_runs"].as_array().unwrap().clone());
    json!({"total_count": runs.len(), "workflow_runs": runs})
}

const ON_LINUX: &str = "run-test.yml linux [dispatch 0123456789abcdef.part]";

struct Turn {
    got: Result<Ticket, String>,
    log: String,
    waited: Duration,
    asked: usize,
}

/// Takes the turn of a single test run in `queue`, for at most an hour.
fn single_turn(queue: &Queue, runs: Vec<Value>, jobs: Vec<Result<Value, String>>) -> Turn {
    let mut http = Linux {
        runs: runs.into(),
        jobs: jobs.into(),
        asked: 0,
    };
    let (mut log, mut clock) = (Vec::new(), Fake(Duration::ZERO));
    let asks = Asks {
        http: &mut http,
        target: &target(),
        clock: &mut clock,
        limit: Duration::from_secs(3600),
        interval: Duration::from_secs(30),
        log: &mut log,
        health: None,
    };
    let got = take_turn(queue, "fix/mine", ("run-test.yml", "fix/mine"), asks).map_err(|e| e.text());
    Turn {
        got,
        log: String::from_utf8(log).unwrap(),
        waited: clock.0,
        asked: http.asked,
    }
}

fn singles_queue() -> (tempfile::TempDir, Queue) {
    let dir = tempfile::tempdir().unwrap();
    let q = Queue::new(Line::SingleRuns, dir.path().to_path_buf());
    (dir, q)
}

/// A landing (run 15873) with these jobs: does a single test run wait for it?
fn held_by(git_ref: &str, of: &[(&str, &str, &str)]) -> bool {
    let (_dir, q) = singles_queue();
    let runs = with(Vec::new(), &[(15873, "ci.yml", git_ref, "in_progress")]);
    let turn = single_turn(&q, vec![runs], vec![jobs(of)]);
    if let Err(why) = &turn.got {
        assert!(
            why.contains("run 15873") && why.contains("goes first") && why.contains("--max"),
            "{why}"
        );
        assert_eq!(turn.waited, Duration::from_secs(3600), "it waits to the end of --max");
    }
    turn.got.is_err()
}

const LANDING: &str = "ci/land";
const PLAN: &str = "affected projects";

/// On 2 January 2027 six single runs held all six places of the Linux machine, and the landing's run 15873 waited.
#[test]
fn the_fifth_single_run_waits_and_goes_when_one_ends() {
    let (_dir, q) = singles_queue();
    let four = with(singles(&[ON_LINUX; 4]), &[]);
    let three = with(singles(&[ON_LINUX; 3]), &[]);
    let turn = single_turn(&q, vec![four.clone(), four, three.clone()], vec![]);
    assert!(turn.got.as_ref().unwrap().seen().admitted);
    assert_eq!(turn.waited, Duration::from_secs(60), "{}", turn.log);
    assert!(
        turn.log
            .contains("place 1 of 1; waits behind: 4 single test runs run (at most 4 at once): run 1 (run-test.yml, in_progress) on fix/x"),
        "{}",
        turn.log
    );
    // Its place is taken from now on, although the server doesn't list its run yet.
    let second = single_turn(&q, vec![three], vec![]);
    assert!(second.got.is_err(), "three runs and one that is being sent are four");
    assert!(second.log.contains("single test run fix_mine"), "{}", second.log);
}

/// Only what runs on Linux takes a place there. Where the title names no system, the jobs of the run do (run 16164 was on Windows and held
/// one of the four places, because its branch was from before the word).
#[test]
fn a_run_on_another_system_takes_no_place_on_linux() {
    let goes_with = |fourth: &str, its_jobs: Vec<Result<Value, String>>| {
        let (_dir, q) = singles_queue();
        let runs = with(singles(&[ON_LINUX, ON_LINUX, ON_LINUX, fourth]), &[]);
        single_turn(&q, vec![runs], its_jobs).got.is_ok()
    };
    let goes = |fourth: &str| goes_with(fourth, vec![]);
    assert!(goes("run-test.yml windows [dispatch 0123456789abcdef.part]"));
    assert!(goes("run-test.yml macos [dispatch 0123456789abcdef.part]"));
    for untold in ["run-test.yml [dispatch 0123456789abcdef.part]", "chore: started on the web page"] {
        let on = |label| {
            let page = ("run page", "ubuntu-latest", "requested");
            goes_with(untold, vec![jobs(&[page, ("run-test", label, "in_progress")])])
        };
        assert!(on("windows-latest") && on("macos-latest"), "{untold}");
        assert!(!on("ubuntu-latest") && !on(""), "{untold}");
        assert!(!goes_with(untold, vec![jobs(&[])]), "{untold}: sent a moment ago");
        let away = Err("curl: (22) The requested URL returned error: 502".to_string());
        assert!(!goes_with(untold, vec![away]), "{untold}: what can't be read is no free place");
    }
}

#[test]
fn a_landing_holds_a_single_run_while_it_needs_a_place_on_linux() {
    let linux = |plan: &str, crates: &str| {
        held_by(
            LANDING,
            &[
                (PLAN, "ubuntu-latest", plan),
                ("crates", "ubuntu-latest", crates),
                ("crates (mac)", "macos-latest", crates),
            ],
        )
    };
    assert!(linux("queued", "requested"));
    assert!(linux("in_progress", "requested"));
    assert!(linux("completed", "queued"));
    assert!(linux("completed", "a word that nobody knows"));
    assert!(!linux("completed", "in_progress"));
    assert!(!linux("completed", "completed"));
    assert!(held_by(LANDING, &[]), "the landing was sent a moment ago");
    assert!(
        held_by(LANDING, &[(PLAN, "", "queued")]),
        "a job without a system may be one for Linux"
    );
    for label in ["windows-latest", "macos-latest"] {
        let other = |status| held_by(LANDING, &[(PLAN, "ubuntu-latest", "completed"), ("crates", label, status)]);
        assert!(!other("queued"), "{label} has machines of its own");
        assert!(other("requested"), "a job that is requested says that the plan hasn't ended");
    }
}

/// The jobs of rule 54 wait for each other to the very end: they would hold every single run for hours.
#[test]
fn rule_54_holds_a_single_run_only_while_a_job_stands_in_line() {
    let held = |status| held_by("throwaway/rule54-x-abc123-1", &[("bundle", "ubuntu-latest", status)]);
    assert!(!held("requested"));
    assert!(held("queued"));
}

/// What can't be read is no free place, and no reason to give up before `--max`.
#[test]
fn a_single_run_waits_while_the_landings_jobs_cannot_be_read() {
    let landing = with(Vec::new(), &[(15873, "ci.yml", LANDING, "in_progress")]);
    let (_dir, q) = singles_queue();
    let away = Err("curl exited with exit status: 22: curl: (22) The requested URL returned error: 502".to_string());
    let gone = "curl exited with exit status: 22: curl: (22) The requested URL returned error: 404";
    let there = jobs(&[(PLAN, "ubuntu-latest", "completed")]);
    let turn = single_turn(&q, vec![landing.clone()], vec![away.clone(), there]);
    assert!(turn.got.is_ok(), "{}", turn.log);
    assert!(turn.log.contains("look failed") && turn.log.contains("error: 502"), "{}", turn.log);
    for (never, why) in [(away, "error: 502"), (Err(gone.to_string()), "has no list of jobs on the server")] {
        let (_dir, q) = singles_queue();
        let turn = single_turn(&q, vec![landing.clone()], vec![never]);
        let said = turn.got.unwrap_err();
        assert!(said.contains(why), "{said}");
        assert_eq!(turn.waited, Duration::from_secs(3600), "{}", turn.log);
    }
}

#[test]
fn trials_and_single_runs_do_not_count_against_each_other() {
    let dir = tempfile::tempdir().unwrap();
    let (trials, single) = (
        Queue::new(Line::Trials, dir.path().to_path_buf()),
        Queue::new(Line::SingleRuns, dir.path().to_path_buf()),
    );
    let _waits = trials.join("fix/trial", 1, other(900)).unwrap();
    let busy = with(
        singles(&[ON_LINUX; 3]),
        &[(8, "ci.yml", "trial/fix/a", "in_progress"), (9, "ci.yml", "trial/fix/b", "queued")],
    );
    let turn = single_turn(&single, vec![busy], vec![]);
    assert!(turn.got.is_ok() && turn.asked == 1, "{}", turn.log);
    let (_dir, q) = queue();
    let mut t = q.join("fix/mine", 5, me()).unwrap();
    let (got, log) = wait(&q, &mut t, vec![with(singles(&[ON_LINUX; 5]), &[])], Duration::from_secs(60));
    assert!(matches!(got, Ok(Ok(_))), "{log}");
}
