//! A measurement (ignored): how three ways of ending a process group that holds a helper fare against programs that start the next one
//! before they end. Stand-ins only, and a register of this test's own, so no real helper is ever stopped or signalled.
//!
//! `cargo test -p paddock-proc --lib group_measure -- --ignored --nocapture` prints, for each way and each shape, how many of the rounds
//! left a program of the group running, and how long the middle round took.

use super::*;
use crate::ProcessId;
use paddock_testkit::{Actions, Scratch, Spawn, StandIn};
use std::collections::HashSet;

static OWN: &[HelperDef] = &[HelperDef {
    id: "measure-helper",
    program: "measure-helper",
    args: Args::Any,
    clients: &[],
}];

const ROUNDS: usize = 100;

const KILL: i32 = libc::SIGKILL;
const STOP: i32 = libc::SIGSTOP;
const CONT: i32 = libc::SIGCONT;

#[derive(Clone, Copy, Debug)]
enum Shape {
    Chain,
    Burst,
}

struct Round {
    _scratch: Scratch,
    leader: std::process::Child,
    pgid: u32,
    helper: ProcessId,
}

fn start(shape: Shape) -> Round {
    let scratch = Scratch::new();
    let bin = scratch.work().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let pid_file = scratch.work().join("helper.pid");
    StandIn::new(&bin, "measure-helper")
        .answers(Actions::new().sleeps(paddock_testkit::stand_in::MAX_SLEEP))
        .install()
        .unwrap();
    // A chain of 8 programs: each starts the next and ends at once; the last one sleeps. A burst is 8 sleepers.
    for i in 1..8 {
        StandIn::new(&bin, &format!("chain{i}"))
            .answers(Actions::new().spawns(&Spawn::new(&format!("chain{}", i + 1))))
            .install()
            .unwrap();
    }
    StandIn::new(&bin, "chain8")
        .answers(Actions::new().sleeps(paddock_testkit::stand_in::MAX_SLEEP))
        .install()
        .unwrap();
    StandIn::new(&bin, "sleeper")
        .answers(Actions::new().sleeps(paddock_testkit::stand_in::MAX_SLEEP))
        .install()
        .unwrap();
    let mut actions = Actions::new().spawns(&Spawn::new("measure-helper").pid_file(&pid_file));
    match shape {
        Shape::Chain => actions = actions.spawns(&Spawn::new("chain1")),
        Shape::Burst => {
            for _ in 0..8 {
                actions = actions.spawns(&Spawn::new("sleeper"));
            }
        }
    }
    let leader = StandIn::new(&bin, "leader")
        .answers(actions.sleeps(paddock_testkit::stand_in::MAX_SLEEP))
        .install()
        .unwrap();
    let mut cmd = crate::command(leader.program());
    crate::own::own_group(&mut cmd);
    let leader = cmd.spawn().unwrap();
    let pgid = leader.id();
    let pid: u32 = paddock_testkit::wait::wait_for("the helper pid", || {
        std::fs::read_to_string(&pid_file).ok()?.trim().parse().ok()
    });
    // conformance: recorded-pid — a stand-in of this measurement, running until the round ends it
    let helper = ProcessId::of(pid).unwrap();
    Round {
        _scratch: scratch,
        leader,
        pgid,
        helper,
    }
}

fn members(pgid: u32) -> Vec<ProcessId> {
    crate::sys::group_members_now(pgid).unwrap_or_default()
}

fn plain(pgid: u32) {
    let _none = use_register(&[]);
    crate::sys::signal_group(pgid, KILL);
}

/// Today: list, end by identity, again, at most 16 passes, the leader last.
fn passes(pgid: u32) {
    crate::sys::end_in_passes_for_measure(pgid);
}

/// Stop every member that may be ended (never the helper), listing again until a pass finds none running that was not stopped, then kill.
fn stop_each(pgid: u32) {
    let mut stopped: HashSet<ProcessId> = HashSet::new();
    loop {
        let fresh: Vec<ProcessId> = without_helpers(members(pgid))
            .into_iter()
            .filter(|m| !stopped.contains(m))
            .collect();
        if fresh.is_empty() {
            break;
        }
        for m in fresh {
            crate::sys::signal_one(m, STOP);
            stopped.insert(m);
        }
    }
    for m in stopped {
        crate::sys::signal_one(m, KILL);
    }
}

/// One group SIGSTOP, then SIGCONT to the helper and what runs below it at once; list the frozen group, kill the rest.
fn freeze_group(pgid: u32) {
    let all = members(pgid);
    let ends: HashSet<u32> = without_helpers(all.clone())
        .iter()
        .map(|m| m.pid())
        .collect();
    let keep: Vec<ProcessId> = all
        .iter()
        .copied()
        .filter(|m| !ends.contains(&m.pid()))
        .collect();
    crate::sys::signal_group_raw(pgid, STOP);
    for k in &keep {
        crate::sys::signal_one(*k, CONT);
    }
    loop {
        let rest: Vec<ProcessId> = members(pgid)
            .into_iter()
            .filter(|m| !keep.iter().any(|k| k.pid() == m.pid()))
            .collect();
        if rest.is_empty() {
            break;
        }
        for m in rest {
            crate::sys::signal_one(m, KILL);
        }
    }
}

fn escaped(round: &mut Round) -> bool {
    // The leader is ours: reap it if it ended. Then list; a stopped or running member that is not the helper escaped.
    let _ = round.leader.try_wait();
    // A kill lands a moment later: look for up to two seconds (a measurement, not a check), and an escape is a member still there then.
    for _ in 0..200 {
        if without_helpers(members(round.pgid)).is_empty() {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    true
}

fn finish(mut round: Round) {
    let _none = use_register(&[]);
    for _ in 0..4 {
        crate::sys::signal_group(round.pgid, KILL);
    }
    let _ = round.leader.kill();
    let _ = round.leader.wait();
    let _ = round.helper;
}

fn measure(name: &str, shape: Shape, way: fn(u32)) {
    let _own = use_register(OWN);
    let (mut lost, mut helper_ended) = (0, 0);
    for _ in 0..ROUNDS {
        let mut round = start(shape);
        way(round.pgid);
        if escaped(&mut round) {
            lost += 1;
        }
        if !round.helper.confirmed_running() {
            helper_ended += 1;
        }
        finish(round);
    }
    eprintln!(
        "group_measure {name:>10} {shape:?}: {lost} of {ROUNDS} rounds left a member running, {helper_ended} ended the helper"
    );
}

#[test]
#[ignore = "a measurement for the review, not a check"]
fn group_measure() {
    let only = std::env::var("MEASURE_SHAPE").unwrap_or_default();
    for shape in [Shape::Chain, Shape::Burst] {
        if !only.is_empty() && !format!("{shape:?}").eq_ignore_ascii_case(&only) {
            continue;
        }
        measure("plain", shape, plain);
        measure("passes", shape, passes);
        measure("stop_each", shape, stop_each);
        measure("freeze", shape, freeze_group);
    }
}
