//! T6: a cancel, and T3's place that belongs to the work.

use crate::calls::{Running, start_with};
use paddock_rpc::first::Way;
use paddock_rpc::rpc::{Trial, Windows, Work};
use paddock_rpc::work::{Ended, TwoSteps, Works};
use paddock_testkit::{HANG_GUARD, wait_until};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tonic::Status;

const STREAMS: u32 = 64;

fn started(places: usize, steps: &TwoSteps) -> Running {
    let service = Trial {
        works: Some(Works::with_places(places)),
        two_steps: steps.clone(),
        ..Trial::default()
    };
    start_with(
        Way::AppCalls,
        service,
        STREAMS,
        Windows::for_streams(STREAMS),
    )
}

fn ask(r: &Running, work: Work) -> JoinHandle<Result<Ended, Status>> {
    let mut calls = r.calls.clone();
    r.calling.spawn(async move { calls.work(work).await })
}

fn at_step(steps: &TwoSteps, step: u64) {
    wait_until("the work is at its step", || {
        steps.steps.load(Ordering::SeqCst) == step
    });
}

#[test]
fn a_cancelled_worker_stops_and_says_so() {
    let steps = TwoSteps::default();
    let r = started(1, &steps);
    let mut waiting = ask(
        &r,
        Work {
            id: 7,
            ..Work::default()
        },
    );
    at_step(&steps, 1);
    let ended = r
        .calling
        .block_on(r.calls.clone().cancel(7, &mut waiting, HANG_GUARD));
    assert_eq!(ended, Ended::Cancelled);
    assert_eq!(steps.at_work.load(Ordering::SeqCst), 0);
    assert_eq!(steps.steps.load(Ordering::SeqCst), 1);
}

/// The cancel arrives when the last step is done and nobody has said so yet: that is "finished".
#[test]
fn a_cancel_that_comes_while_the_work_finishes_never_says_cancelled() {
    let say_it = Arc::new(Notify::new());
    let steps = TwoSteps {
        say_it: say_it.clone(),
        ..TwoSteps::default()
    };
    let r = started(1, &steps);
    let mut waiting = ask(
        &r,
        Work {
            id: 7,
            ..Work::default()
        },
    );
    at_step(&steps, 1);
    steps.go_on.notify_one();
    r.calling.block_on(steps.done.notified());
    let mut calls = r.calls.clone();
    let ended = r.calling.block_on(async {
        let cancel = calls.cancel(7, &mut waiting, HANG_GUARD);
        let later = async {
            // The cancel is under way; the worker says its end a moment later.
            tokio::time::sleep(Duration::from_millis(200)).await;
            say_it.notify_one();
        };
        tokio::join!(cancel, later).0
    });
    assert_eq!(ended, Ended::Finished);
    assert_eq!(steps.steps.load(Ordering::SeqCst), 2);
}

/// The planted fault: a worker that doesn't look. The app says "not known", and the work is indeed still there.
#[test]
fn a_worker_that_doesnt_look_is_not_called_cancelled() {
    let steps = TwoSteps::default();
    let r = started(1, &steps);
    let mut waiting = ask(
        &r,
        Work {
            id: 7,
            looks_away: true,
            ..Work::default()
        },
    );
    at_step(&steps, 1);
    let ended = r.calling.block_on(
        r.calls
            .clone()
            .cancel(7, &mut waiting, Duration::from_secs(2)),
    );
    assert_eq!(ended, Ended::NotKnown);
    assert_eq!(steps.at_work.load(Ordering::SeqCst), 1);
    steps.go_on.notify_one();
    at_step(&steps, 2);
}

/// What plain gRPC does, as the reason for all this: the caller leaves, and the work is cut between its two steps without a word.
#[test]
fn work_inside_a_call_is_cut_in_the_middle_when_the_caller_leaves() {
    let steps = TwoSteps::default();
    let r = started(1, &steps);
    let waiting = ask(
        &r,
        Work {
            id: 7,
            in_the_call: true,
            ..Work::default()
        },
    );
    at_step(&steps, 1);
    waiting.abort();
    wait_until("the server has thrown the work away", || {
        steps.cut.load(Ordering::SeqCst) == 1
    });
    steps.go_on.notify_one();
    assert_eq!(steps.steps.load(Ordering::SeqCst), 1);
    assert_eq!(
        steps.at_work.load(Ordering::SeqCst),
        1,
        "the work could say that it has ended"
    );
}

/// Ten callers ask and leave. `in_the_call`: the planted fault, the place ends with the call.
fn ten_that_leave(r: &Running, steps: &TwoSteps) -> u64 {
    for id in 0..10 {
        let before = steps.steps.load(Ordering::SeqCst);
        let waiting = ask(
            r,
            Work {
                id,
                looks_away: true,
                ..Work::default()
            },
        );
        // It works now, or it was told that no place is free.
        wait_until("the work runs or is refused", || {
            waiting.is_finished() || steps.steps.load(Ordering::SeqCst) > before
        });
        waiting.abort();
    }
    steps.most_at_work.load(Ordering::SeqCst)
}

#[test]
fn a_caller_that_leaves_ten_times_never_gets_more_than_its_places() {
    let steps = TwoSteps::default();
    let r = started(2, &steps);
    assert_eq!(ten_that_leave(&r, &steps), 2);
    // The places come back when the work has ended, not before.
    steps.go_on.notify_waiters();
    steps.say_it.notify_one();
    steps.say_it.notify_one();
}

/// The control: with room for all, ten run at the same time, so the count can see it.
#[test]
fn with_ten_places_all_ten_would_run() {
    let steps = TwoSteps::default();
    let r = started(10, &steps);
    assert_eq!(ten_that_leave(&r, &steps), 10);
}
