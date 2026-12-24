//! The priority lane (ADR 0102): a landing push's heavy step goes first, other runs yield while it is queued or running, the
//! yielding is bounded, and queue time and run time are separate (queue limit, run limit). Fixture folders and fake clocks only (ER-14).
use crate::helpers::*;
use paddock_throttle::exit;
use paddock_throttle::lock::{Acquirer, Poll};
use paddock_throttle::runner::{RunOpts, run};
use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn live_marker(rig: &Rig, pid: u32, name: &str, age_secs: u64) -> std::path::PathBuf {
    rig.procs.run(pid, rig.now() - 50 - age_secs);
    let m = rig.root().join(format!("pitcrew-heavy.high.{pid}-{name}"));
    fs::write(&m, format!("{pid}\nx\n{}\n", rig.now() - age_secs)).unwrap();
    m
}

fn opts() -> RunOpts {
    RunOpts {
        gate: false,
        low: false,
        queue_max: None,
        queue_stall: None,
        run_max: None,
        stall: None,
    }
}

#[test]
fn a_priority_marker_older_than_the_bound_is_ignored_and_said() {
    let rig = Rig::new();
    let mut cfg = rig.cfg();
    cfg.priority_max = Duration::from_secs(600);
    let n = rig.agent_with(12, cfg);
    live_marker(&rig, 72, "hung", 601);
    let mut acq = Acquirer::new(&n.h, req("N")).unwrap();
    assert_eq!(
        acq.poll(),
        Poll::Held,
        "a priority marker older than the bound does not starve everyone"
    );
    assert!(n.said().contains("priority bound"), "{}", n.said());
}

#[test]
fn a_waiter_stops_yielding_to_priority_after_waiting_the_bound_itself() {
    let rig = Rig::new();
    let mut cfg = rig.cfg();
    cfg.priority_max = Duration::from_secs(600);
    let n = rig.agent_with(12, cfg);
    let mut acq = Acquirer::new(&n.h, req("N")).unwrap();
    rig.clock.advance(Duration::from_secs(601));
    // a stream of fresh priority runs: each marker is young, but this waiter has been waiting longer than the bound
    live_marker(&rig, 73, "next", 0);
    assert_eq!(acq.poll(), Poll::Held);
}

#[test]
fn a_young_marker_and_a_young_waiter_still_yield() {
    let rig = Rig::new();
    let mut cfg = rig.cfg();
    cfg.priority_max = Duration::from_secs(600);
    let n = rig.agent_with(12, cfg);
    live_marker(&rig, 74, "go", 10);
    let mut acq = Acquirer::new(&n.h, req("N")).unwrap();
    assert_eq!(acq.poll(), Poll::Waiting);
}

#[test]
fn with_several_slots_the_marker_lasts_while_the_priority_run_holds_one() {
    let rig = Rig::new();
    let mut cfg = rig.cfg();
    cfg.slots = 2;
    let (hh, b) = (rig.agent_with(13, cfg.clone()), rig.agent_with(12, cfg));
    let mut hi = Acquirer::new(&hh.h, req_high("H")).unwrap();
    assert_eq!(hi.poll(), Poll::Held);
    assert_eq!(
        rig.count("pitcrew-heavy.high."),
        1,
        "still announced while it runs"
    );
    let mut hb = Acquirer::new(&b.h, req("B")).unwrap();
    assert_eq!(
        hb.poll(),
        Poll::Waiting,
        "a free slot is not taken by a normal run while a priority run is going"
    );
    hi.release();
    assert_eq!(rig.count("pitcrew-heavy.high."), 0);
    assert_eq!(hb.poll(), Poll::Held);
}

#[test]
fn a_run_that_never_gets_a_slot_within_the_queue_limit_ends_with_its_own_code_and_queue_time() {
    let rig = Rig::new();
    let n = rig.agent(12);
    rig.procs.run(31, rig.now() - 50);
    let _holder = rig.plant_holder(&format!("31\nx\nholder\n{}\n/work\nsleep 9\n", rig.now()));
    let args = paddock_throttle::safe::Argv::new(vec!["true".to_string()]);
    let code = run(
        &n.h,
        req("N"),
        &args,
        RunOpts {
            queue_max: Some(Duration::from_secs(2)),
            ..opts()
        },
        &|| None,
    );
    assert_eq!(code, exit::QUEUE_LIMIT);
    let said = n.said();
    assert!(
        said.contains("queue limit") && said.contains("queued 2."),
        "{said}"
    );
}

#[test]
fn queue_and_run_time_are_reported_apart() {
    let rig = Rig::new();
    let n = rig.agent(12);
    let args = paddock_throttle::safe::Argv::new(vec!["true".to_string()]);
    assert_eq!(run(&n.h, req("N"), &args, opts(), &|| None), 0);
    let said = n.said();
    assert!(said.contains("N timing queued 0.0 s, ran "), "{said}");
}

#[cfg(unix)]
#[test]
fn a_command_over_the_run_limit_is_ended_with_the_run_limit_code() {
    let rig = Rig::new();
    let n = rig.agent(12);
    let args = paddock_throttle::safe::Argv::new(["sh", "-c", "sleep 30"]);
    let t = std::time::Instant::now();
    let code = run(
        &n.h,
        req("N"),
        &args,
        RunOpts {
            run_max: Some(Duration::from_secs(1)),
            ..opts()
        },
        &|| None,
    );
    assert_eq!(code, exit::RUN_LIMIT);
    assert!(t.elapsed() < Duration::from_secs(20));
    assert!(n.said().contains("run limit"), "{}", n.said());
}

// A CI job on this host (ADR 0102): the job's holder process announces it with `throttle mark ci-<slot>`, agents' normal runs yield
// while it lives, the bound is the job's own (`ci_priority_max`), and a dead holder or an old marker never blocks for good.

#[test]
fn a_ci_job_marker_holds_normal_runs_past_the_push_gates_bound() {
    let rig = Rig::new();
    let mut cfg = rig.cfg();
    cfg.priority_max = Duration::from_secs(600);
    cfg.ci_priority_max = Duration::from_secs(7200);
    let ci = rig.agent_with(81, cfg.clone());
    let n = rig.agent_with(12, cfg);
    rig.procs.run(81, rig.now() - 50);
    ci.h.mark("ci-s1", 81).unwrap();
    // The job keeps running: the same process, so the same OS start the marker recorded.
    rig.clock.advance(Duration::from_secs(601));
    let mut acq = Acquirer::new(&n.h, req("N")).unwrap();
    assert_eq!(
        acq.poll(),
        Poll::Waiting,
        "a job that runs 10 minutes still goes first: its bound is the CI one"
    );
}

#[test]
fn a_ci_job_marker_older_than_the_ci_bound_is_ignored_and_said() {
    let rig = Rig::new();
    let mut cfg = rig.cfg();
    cfg.ci_priority_max = Duration::from_secs(7200);
    let ci = rig.agent_with(82, cfg.clone());
    let n = rig.agent_with(12, cfg);
    rig.procs.run(82, rig.now() - 50);
    ci.h.mark("ci-s1", 82).unwrap();
    rig.clock.advance(Duration::from_secs(7201));
    let mut acq = Acquirer::new(&n.h, req("N")).unwrap();
    assert_eq!(
        acq.poll(),
        Poll::Held,
        "a crashed or hung job cannot block the agents for good"
    );
    assert!(n.said().contains("priority bound 7200 s"), "{}", n.said());
}

#[test]
fn a_ci_job_marker_of_a_dead_holder_is_removed_and_does_not_block() {
    let rig = Rig::new();
    let ci = rig.agent(83);
    let n = rig.agent(12);
    rig.procs.run(83, rig.now() - 50);
    ci.h.mark("ci-s1", 83).unwrap();
    rig.procs.end(83);
    let mut acq = Acquirer::new(&n.h, req("N")).unwrap();
    assert_eq!(acq.poll(), Poll::Held);
    assert_eq!(rig.count("pitcrew-heavy.high."), 0);
}

#[test]
fn unmark_withdraws_the_marker_so_the_next_run_goes_at_once() {
    let rig = Rig::new();
    let ci = rig.agent(84);
    let n = rig.agent(12);
    rig.procs.run(84, rig.now() - 50);
    ci.h.mark("ci-s1", 84).unwrap();
    assert_eq!(rig.count("pitcrew-heavy.high."), 1);
    assert!(ci.h.unmark("ci-s1", 84));
    assert_eq!(rig.count("pitcrew-heavy.high."), 0);
    assert!(
        !ci.h.unmark("ci-s1", 84),
        "a second withdrawal finds nothing and is no error"
    );
    assert_eq!(Acquirer::new(&n.h, req("N")).unwrap().poll(), Poll::Held);
}

/// The queue is bounded by progress: a holder that never lets go stalls it, and the wait names who held the slot.
/// The four stall tests run on the in-memory folder ([`Rig::mem`]): they poll thousands of times of fake time, and a real folder made
/// each poll cost file-system calls (40 to 53 s on a Windows runner, run 9373, docs/benchmarks.md, "2026-11-28, the throttle tests off
/// the real folder"). What they assert is the stall rule, not the OS.
#[test]
fn a_queue_that_makes_no_progress_ends_stalled_and_names_the_holder() {
    let rig = Rig::mem();
    let n = rig.agent(12);
    rig.procs.run(31, rig.now() - 50);
    let _holder = rig.plant_holder(&format!("31\nx\nholder\n{}\n/work\nsleep 9\n", rig.now()));
    let args = paddock_throttle::safe::Argv::new(vec!["true".to_string()]);
    let code = run(
        &n.h,
        req("N"),
        &args,
        RunOpts {
            queue_stall: Some(Duration::from_secs(600)),
            ..opts()
        },
        &|| None,
    );
    assert_eq!(code, exit::QUEUE_LIMIT);
    let said = n.said();
    assert!(
        said.contains("queue stalled") && said.contains("holder (pid 31)"),
        "{said}"
    );
}

/// The other half: a queue whose holders change keeps its waiter far past the stall limit, then the waiter takes the slot and runs.
#[test]
fn a_queue_that_keeps_moving_is_waited_for_past_the_stall_limit() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let rig = Rig::mem();
    let n = rig.agent(12);
    let args = paddock_throttle::safe::Argv::new(vec!["true".to_string()]);
    let (swaps, last) = (AtomicU64::new(0), AtomicU64::new(rig.now()));
    let start = rig.now();
    rig.procs.run(99, start - 50);
    let cur = std::sync::Mutex::new(None);
    *cur.lock().unwrap() =
        Some(rig.plant_holder(&format!("99\nx\nholder-first\n{start}\n/work\nsleep 9\n")));
    // The stop callback is read once per poll; it hands the slot to a new holder every 100 s of fake time (12 times: four times the
    // stall limit), then leaves it free.
    let stop = || {
        let (now, done) = (rig.now(), swaps.load(Ordering::SeqCst));
        if now.saturating_sub(last.load(Ordering::SeqCst)) >= 100 && done < 12 {
            drop(cur.lock().unwrap().take());
            let pid = 100 + done as u32;
            rig.procs.run(pid, now - 50);
            *cur.lock().unwrap() = Some(
                rig.plant_holder(&format!("{pid}\nx\nholder-{done}\n{now}\n/work\nsleep 9\n")),
            );
            swaps.store(done + 1, Ordering::SeqCst);
            last.store(now, Ordering::SeqCst);
        } else if done >= 12 && now.saturating_sub(last.load(Ordering::SeqCst)) >= 100 {
            drop(cur.lock().unwrap().take());
        }
        None
    };
    let code = run(
        &n.h,
        req("N"),
        &args,
        RunOpts {
            queue_stall: Some(Duration::from_secs(300)),
            ..opts()
        },
        &stop,
    );
    assert_eq!(code, 0, "{}", n.said());
    assert!(
        rig.now() - start >= 1200,
        "it waited 1200 s of fake time, 4 times the stall limit"
    );
}

/// A holder running inside the bound this waiter gives its own command is progress, even when nothing else in the queue changes: the
/// waiter is not stalled after the stall limit but waits until the holder lets go (here 20 minutes, four times the limit).
#[test]
fn a_waiter_behind_a_live_holder_inside_its_cap_is_not_stalled() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let rig = Rig::mem();
    let n = rig.agent(12);
    let args = paddock_throttle::safe::Argv::new(vec!["true".to_string()]);
    let start = rig.now();
    rig.procs.run(31, start - 50);
    let cur = std::sync::Mutex::new(None);
    *cur.lock().unwrap() =
        Some(rig.plant_holder(&format!("31\nx\nholder\n{start}\n/work\nsleep 9\n")));
    let released = AtomicBool::new(false);
    let stop = || {
        if rig.now() - start >= 1200 && !released.swap(true, Ordering::SeqCst) {
            drop(cur.lock().unwrap().take());
        }
        None
    };
    let code = run(
        &n.h,
        req("N"),
        &args,
        RunOpts {
            queue_stall: Some(Duration::from_secs(300)),
            run_max: Some(Duration::from_secs(3600)),
            ..opts()
        },
        &stop,
    );
    assert_eq!(code, 0, "{}", n.said());
    assert!(rig.now() - start >= 1200);
}

/// The same holder past that bound is not trusted any more: it is the holder's own guard that ends it, and a waiter that sees nothing
/// move for the stall limit after that ends the wait.
#[test]
fn a_waiter_behind_a_holder_past_its_cap_stalls_after_the_limit() {
    let rig = Rig::mem();
    let n = rig.agent(12);
    let args = paddock_throttle::safe::Argv::new(vec!["true".to_string()]);
    rig.procs.run(31, rig.now() - 8000);
    // The record is two hours old: past the 3600 s a command may run.
    let _holder = rig.plant_holder(&format!(
        "31\nx\nholder\n{}\n/work\nsleep 9\n",
        rig.now() - 7200
    ));
    let code = run(
        &n.h,
        req("N"),
        &args,
        RunOpts {
            queue_stall: Some(Duration::from_secs(300)),
            run_max: Some(Duration::from_secs(3600)),
            ..opts()
        },
        &|| None,
    );
    assert_eq!(code, exit::QUEUE_LIMIT);
    assert!(
        n.said().contains("queue stalled") && n.said().contains("holder (pid 31)"),
        "{}",
        n.said()
    );
}

/// A slot given back (taken just as the load rose) keeps the claim's age: the ticket comes back under its own name, so a younger waiter
/// does not pass it, and a load that keeps swinging cannot push a run to the back again and again.
#[test]
fn a_slot_given_back_keeps_the_place_of_the_ticket() {
    let rig = Rig::new();
    let (a, b) = (rig.agent(12), rig.agent(13));
    let mut first = Acquirer::new(&a.h, req("A")).unwrap();
    // A younger waiter queues behind A.
    rig.clock.advance(Duration::from_secs(5));
    let mut second = Acquirer::new(&b.h, req("B")).unwrap();
    assert_eq!(first.poll(), Poll::Held);
    first.step_back();
    rig.await_slot_free(1, "A gave its slot back");
    // B is the only ticket left in the folder unless A's came back; B must wait for A, which is older.
    assert_eq!(
        second.poll(),
        Poll::Waiting,
        "A's ticket kept its age, B is second"
    );
    assert_eq!(first.poll(), Poll::Held, "A is first again");
}

/// Covers `Acquirer::step_back`: there is no moment in which the slot is free and the older run's ticket is missing. A younger run that
/// queues and polls just before the ticket is written back must wait; with the slot given back first it found itself head of the queue
/// beside a free slot and overtook.
#[test]
fn a_younger_waiter_that_polls_while_a_slot_is_given_back_does_not_overtake() {
    let mut rig = Rig::mem();
    let mem = Arc::new(MemStore::new(rig.clock.clone()));
    rig.store = mem.clone();
    let (a, b) = (rig.agent(12), rig.agent(13));
    let mut first = Acquirer::new(&a.h, req("A")).unwrap();
    assert_eq!(first.poll(), Poll::Held);
    rig.clock.advance(Duration::from_secs(5));
    let seen = Arc::new(Mutex::new(None));
    let sink = seen.clone();
    *mem.before_claim_lands.lock().unwrap() = Some(Box::new(move || {
        let mut second = Acquirer::new(&b.h, req("B")).unwrap();
        *sink.lock().unwrap() = Some(second.poll());
    }));
    first.step_back();
    assert_eq!(
        *seen.lock().unwrap(),
        Some(Poll::Waiting),
        "B polled while A gave its slot back: A is older and goes first"
    );
    rig.await_slot_free(1, "A gave its slot back");
    assert_eq!(first.poll(), Poll::Held, "A is first again");
}

// Train priority (user decision 91, 2026-11-26): a train or integrator step runs `throttle run --high`. While one waits for a slot it takes
// the next free slot before every normal waiter, and a new normal step queues behind it. A waiting high-priority run is a marker (its
// process's identity, like a ticket): a run that is killed leaves it, and the next poll of any waiter removes it.
//
// These three take a slot lock, drop it and expect `Held` at once, so they run on the in-memory folder ([`Rig::mem`]): on a real folder a
// process another test starts at that moment holds a copy of the lock's descriptor until it execs, and the freed slot reads held for
// that moment (flock(2): the lock belongs to the open file description, which fork and posix_spawn share until exec closes the
// close-on-exec copy; lessons.md, 2026-12-02). The lock rules themselves are tested on real files in slots.rs.

#[test]
fn a_waiting_high_priority_run_takes_the_next_free_slot_before_a_normal_waiter_and_normal_goes_after()
 {
    let rig = Rig::mem();
    let (n, h) = (rig.agent(12), rig.agent(13));
    rig.procs.run(31, rig.now() - 50);
    let holder = rig.plant_holder(&format!("31\nx\nholder\n{}\n/work\nsleep 9\n", rig.now()));
    // The normal waiter came first and holds the head ticket.
    let mut normal = Acquirer::new(&n.h, req("N")).unwrap();
    assert_eq!(normal.poll(), Poll::Waiting);
    let mut train = Acquirer::new(&h.h, req_high("T")).unwrap();
    assert_eq!(train.poll(), Poll::Waiting, "the slot is held");
    drop(holder);
    rig.await_slot_free(1, "the slot is free once the holder lets go");
    assert_eq!(
        normal.poll(),
        Poll::Waiting,
        "the free slot is not taken by a normal waiter while train work waits"
    );
    assert_eq!(
        train.poll(),
        Poll::Held,
        "train work takes the next free slot"
    );
    assert_eq!(
        normal.poll(),
        Poll::Waiting,
        "and normal work stays behind it while it runs"
    );
    train.release();
    assert_eq!(
        normal.poll(),
        Poll::Held,
        "once no train work remains, normal work proceeds (no starvation)"
    );
}

#[test]
fn a_normal_step_that_arrives_while_train_work_waits_queues_behind_it() {
    let rig = Rig::mem();
    let (n, h) = (rig.agent(12), rig.agent(13));
    rig.procs.run(31, rig.now() - 50);
    let holder = rig.plant_holder(&format!("31\nx\nholder\n{}\n/work\nsleep 9\n", rig.now()));
    let mut train = Acquirer::new(&h.h, req_high("T")).unwrap();
    assert_eq!(train.poll(), Poll::Waiting);
    drop(holder);
    let mut late = Acquirer::new(&n.h, req("N")).unwrap();
    assert_eq!(
        late.poll(),
        Poll::Waiting,
        "a slot is free, but train work was waiting first"
    );
    assert_eq!(train.poll(), Poll::Held);
}

#[test]
fn a_killed_train_waiter_frees_the_queue() {
    let rig = Rig::mem();
    let (n, h) = (rig.agent(12), rig.agent(13));
    rig.procs.run(31, rig.now() - 50);
    let _holder = rig.plant_holder(&format!("31\nx\nholder\n{}\n/work\nsleep 9\n", rig.now()));
    let mut train = Acquirer::new(&h.h, req_high("T")).unwrap();
    assert_eq!(train.poll(), Poll::Waiting);
    let mut normal = Acquirer::new(&n.h, req("N")).unwrap();
    assert_eq!(rig.poll_said(&mut normal), Poll::Waiting);
    assert!(
        n.said().contains("waiting behind train work: T"),
        "{}",
        n.said()
    );
    // SIGKILL: the process is gone and ran no cleanup, so its marker is still in the folder.
    std::mem::forget(train);
    rig.procs.end(13);
    assert_eq!(rig.count("pitcrew-heavy.high."), 1);
    drop(_holder);
    rig.await_slot_free(1, "the slot is free once the holder lets go");
    assert_eq!(
        normal.poll(),
        Poll::Held,
        "a dead train waiter blocks nobody"
    );
    assert_eq!(
        rig.count("pitcrew-heavy.high."),
        0,
        "its marker is removed and said"
    );
}

#[test]
fn the_wait_line_names_the_train_work_it_waits_behind() {
    let rig = Rig::new();
    let (n, h) = (rig.agent(12), rig.agent(13));
    rig.procs.run(31, rig.now() - 50);
    let _holder = rig.plant_holder(&format!("31\nx\nholder\n{}\n/work\nsleep 9\n", rig.now()));
    let mut train = Acquirer::new(&h.h, req_high("merge-check")).unwrap();
    assert_eq!(train.poll(), Poll::Waiting);
    let mut normal = Acquirer::new(&n.h, req("N")).unwrap();
    assert_eq!(rig.poll_said(&mut normal), Poll::Waiting);
    let said = n.said();
    assert!(
        said.contains("waiting behind train work: merge-check (pid 13)"),
        "{said}"
    );
    assert!(
        rig.activity_log()
            .contains("waiting behind train work: merge-check"),
        "{}",
        rig.activity_log()
    );
}

/// A known value of no shape, as an argument that would stay: the activity log of a nested run does not hold it.
#[test]
fn a_nested_run_logs_its_command_without_the_values_this_machine_knows() {
    let value = ["quiet", "Harbour", "72"].concat();
    let rig = Rig::new();
    let mut cfg = rig.cfg();
    cfg.secrets =
        paddock_throttle::mask::Secrets::of([("NAS_PASSWORD".to_string(), value.clone())]);
    let n = rig.agent_with(12, cfg);
    let args = paddock_throttle::safe::Argv::new(["git", "no-such-command", &value]);
    let code = paddock_throttle::runner::run_nested(&n.h, "N", &args, opts(), &|| None, "r-1:7");
    assert_ne!(code, 0);
    let log = std::fs::read_to_string(rig.root().join("log-12.clef")).unwrap();
    assert!(log.contains("git no-such-command ***"), "{log}");
    assert!(!log.contains(&value) && !n.said().contains(&value), "{log}");
}

/// The same for what a failing command wrote as errors: its tail is in the log, the value is not.
#[cfg(unix)]
#[test]
fn a_failed_run_logs_the_end_of_its_errors_without_the_values_this_machine_knows() {
    let value = ["quiet", "Harbour", "72"].concat();
    let rig = Rig::new();
    let mut cfg = rig.cfg();
    cfg.secrets =
        paddock_throttle::mask::Secrets::of([("NAS_PASSWORD".to_string(), value.clone())]);
    let n = rig.agent_with(12, cfg);
    let say = format!("echo could not sign in as {value} >&2; exit 3");
    let args = paddock_throttle::safe::Argv::new(["sh", "-c", &say]);
    assert_eq!(run(&n.h, req("N"), &args, opts(), &|| None), 3);
    let log = std::fs::read_to_string(rig.root().join("log-12.clef")).unwrap();
    assert!(log.contains("could not sign in as ***"), "{log}");
    assert!(!log.contains(&value) && !n.said().contains(&value), "{log}");
}
