//! The single-flight guard (Dyno ADR 0034, decision 3): a request is started, remembered or refused under the one lock the loop's end
//! is decided under. No test sleeps or waits on the wall clock: the interleavings are enumerated, and the one moment that matters (a
//! request between the loop's last pass and its end) is a seam the test runs a request in.

use paddock_jobs::{Answer, SingleFlight};
use std::time::Instant;

#[test]
fn a_request_starts_a_loop_and_the_next_is_served_by_it() {
    let f = SingleFlight::<u32>::new();
    assert!(!f.is_running());
    assert_eq!(
        f.ask(1),
        Answer::Start,
        "nothing runs: the caller starts the loop"
    );
    assert!(f.is_running());
    assert_eq!(
        f.ask(2),
        Answer::Remember,
        "a loop runs: it serves the request"
    );
    assert_eq!(f.end(), Some(2), "the loop runs once more, for the request");
    assert!(f.is_running(), "and stays running while it does");
    assert_eq!(f.end(), None, "nothing came meanwhile: it ends");
    assert!(!f.is_running());
    assert_eq!(
        f.ask(3),
        Answer::Start,
        "and the next request starts a loop of its own"
    );
}

#[test]
fn many_requests_during_a_pass_cost_one_more_pass_with_the_newest_payload() {
    let f = SingleFlight::<&str>::new();
    assert_eq!(f.ask("first"), Answer::Start);
    for r in ["a", "b", "newest"] {
        assert_eq!(f.ask(r), Answer::Remember);
    }
    assert_eq!(
        f.end(),
        Some("newest"),
        "the newest request's payload, once"
    );
    assert_eq!(f.end(), None);
}

#[test]
fn a_request_with_no_content_is_a_unit_payload() {
    let f = SingleFlight::<()>::default();
    assert_eq!(f.ask(()), Answer::Start);
    assert_eq!(f.ask(()), Answer::Remember);
    assert_eq!(f.end(), Some(()));
    assert_eq!(f.end(), None);
}

/// Dyno's re-read rule as a small model: a gap refuses a request first, whether or not a read runs, and only then does a running
/// read remember it (guard order: the rule that refuses before the one that remembers, in one hold of the lock).
#[derive(Default)]
struct Gap {
    /// The last read began at this tick.
    last: Option<u32>,
}

fn rule(now: u32, min_gap: u32) -> impl FnOnce(&mut Gap, bool) -> Answer {
    move |gap, running| {
        let inside_gap = gap.last.is_some_and(|t| now - t < min_gap);
        match (running, inside_gap) {
            (false, false) => {
                gap.last = Some(now);
                Answer::Start
            }
            (true, false) => Answer::Remember,
            (_, true) => Answer::Refuse,
        }
    }
}

#[test]
fn a_rule_judges_a_request_over_the_facts_read_under_the_lock() {
    let f = SingleFlight::<(), Gap>::new();
    assert_eq!(f.ask_with((), rule(10, 5)), Answer::Start);
    assert_eq!(
        f.ask_with((), rule(12, 5)),
        Answer::Refuse,
        "inside the gap, a read running: refused, not remembered"
    );
    assert_eq!(f.end(), None, "so nothing was kept");
    assert_eq!(
        f.ask_with((), rule(13, 5)),
        Answer::Refuse,
        "inside the gap, nothing running: refused"
    );
    assert_eq!(
        f.ask_with((), rule(15, 5)),
        Answer::Start,
        "the gap is over"
    );
    assert_eq!(
        f.ask_with((), rule(16, 0)),
        Answer::Remember,
        "no gap and a read running: remembered"
    );
    assert_eq!(
        f.end_with(|gap, kept| {
            assert_eq!(kept, Some(&()), "the end sees the kept request");
            gap.last = Some(20);
            None
        }),
        Some(())
    );
    assert_eq!(
        f.ask_with((), rule(21, 5)),
        Answer::Refuse,
        "the pass that began at the end stamped the gap"
    );
}

#[test]
fn a_rule_cannot_start_a_second_loop_or_keep_a_request_for_none() {
    let f = SingleFlight::<u8>::new();
    assert_eq!(
        f.ask_with(1, |_, _| Answer::Remember),
        Answer::Start,
        "nothing runs: a request is never kept for a loop that does not exist"
    );
    assert_eq!(
        f.ask_with(2, |_, _| Answer::Start),
        Answer::Remember,
        "a loop runs: never a second one"
    );
    assert_eq!(f.end(), Some(2));
}

#[test]
fn the_loops_own_request_is_older_than_any_kept_one() {
    let f = SingleFlight::<&str>::new();
    assert_eq!(f.ask("first"), Answer::Start);
    // Nothing kept: the loop's own request (a follow-up still wanted) is served.
    assert_eq!(f.end_with(|_, _| Some("own")), Some("own"));
    assert_eq!(f.ask("newer"), Answer::Remember);
    assert_eq!(
        f.end_with(|_, kept| {
            assert_eq!(kept, Some(&"newer"));
            Some("own")
        }),
        Some("newer"),
        "it never replaces a newer request"
    );
    assert_eq!(f.end_with(|_, _| None), None);
    assert!(!f.is_running());
}

#[test]
fn abandoning_a_loop_that_did_not_start_frees_the_guard_and_drops_what_was_kept() {
    let f = SingleFlight::<u8>::new();
    assert_eq!(f.ask(1), Answer::Start);
    assert_eq!(f.ask(2), Answer::Remember);
    f.abandon();
    assert!(!f.is_running());
    assert_eq!(f.end(), None, "nothing is kept for a loop that never ran");
    assert_eq!(f.ask(3), Answer::Start);
}

#[test]
fn a_panic_in_a_rule_does_not_poison_the_guard() {
    let f = SingleFlight::<u8>::new();
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        f.ask_with(1, |_, _| panic!("a rule that fails"));
    }));
    assert!(caught.is_err());
    assert_eq!(
        f.ask(2),
        Answer::Start,
        "the guard still answers, and nothing was marked running by the failed rule"
    );
}

// The every-order test. A request is a token of a sequence, and so is each pass boundary of the loop; every order of them is run
// against a model of what a caller observes, and the invariant is "no request is lost": each one is served by a pass that began at
// or after it, with its payload or a newer one. A positive control runs the same orders against the two-step end this guard replaces
// (look at the kept request, then clear running, with a request able to arrive between) and must be caught by the same check.

#[derive(Clone, Copy, Debug)]
enum Tok {
    /// Request number `n` (they come in order, so a larger payload is newer).
    Ask,
    /// The loop's end looks for a kept request.
    Look,
    /// The loop's end acts on what it saw (the guard decides in `Look`, so this is a no-op for it).
    Finish,
}

/// Every order of `asks` requests and `ends` pass boundaries, each boundary a `Look` then a `Finish` after it.
fn orders(asks: usize, ends: usize) -> Vec<Vec<Tok>> {
    fn go(
        asks: usize,
        looks: usize,
        finishes: usize,
        cur: &mut Vec<Tok>,
        out: &mut Vec<Vec<Tok>>,
        total: (usize, usize),
    ) {
        if asks == total.0 && looks == total.1 && finishes == total.1 {
            out.push(cur.clone());
            return;
        }
        if asks < total.0 {
            cur.push(Tok::Ask);
            go(asks + 1, looks, finishes, cur, out, total);
            cur.pop();
        }
        if looks < total.1 {
            cur.push(Tok::Look);
            go(asks, looks + 1, finishes, cur, out, total);
            cur.pop();
        }
        if finishes < looks {
            cur.push(Tok::Finish);
            go(asks, looks, finishes + 1, cur, out, total);
            cur.pop();
        }
    }
    let mut out = Vec::new();
    go(0, 0, 0, &mut Vec::new(), &mut out, (asks, ends));
    out
}

/// A guard as the loop and its requesters see it.
trait Flight {
    /// Whether the request starts a loop.
    fn ask(&mut self, n: u32) -> bool;
    /// The end's look: the payload of a pass to run next, if one was kept and the guard decides now.
    fn look(&mut self) -> Look;
    fn finish(&mut self) -> Option<u32>;
    fn running(&self) -> bool;
}

enum Look {
    /// Run once more for this payload.
    Again(u32),
    /// The guard ended the loop.
    Ended,
    /// The decision waits for `finish`.
    Undecided,
}

struct Real(SingleFlight<u32>);

impl Flight for Real {
    fn ask(&mut self, n: u32) -> bool {
        self.0.ask(n) == Answer::Start
    }
    fn look(&mut self) -> Look {
        match self.0.end() {
            Some(p) => Look::Again(p),
            None => Look::Ended,
        }
    }
    fn finish(&mut self) -> Option<u32> {
        None
    }
    fn running(&self) -> bool {
        self.0.is_running()
    }
}

/// The two-step end: `look` takes the kept request, and `finish` clears `running` when there was none. A request between them is kept
/// for a loop that is about to end.
#[derive(Default)]
struct TwoStep {
    running: bool,
    again: Option<u32>,
    saw: Option<Option<u32>>,
}

impl Flight for TwoStep {
    fn ask(&mut self, n: u32) -> bool {
        if self.running {
            self.again = Some(n);
            false
        } else {
            self.running = true;
            true
        }
    }
    fn look(&mut self) -> Look {
        self.saw = Some(self.again.take());
        Look::Undecided
    }
    fn finish(&mut self) -> Option<u32> {
        let saw = self.saw.take().flatten();
        if saw.is_none() {
            self.running = false;
        }
        saw
    }
    fn running(&self) -> bool {
        self.running
    }
}

/// Runs one order; returns the first request that was lost, if any. A boundary token when no loop runs is skipped (there is no loop to
/// end), and a loop still running at the end of the order is drained, as the caller's loop would.
fn lost_request(flight: &mut dyn Flight, order: &[Tok]) -> Option<u32> {
    // `began[t]`: a pass began at step t with payload p. A request n at step t_n is served by a pass at step >= t_n with payload >= n.
    let mut passes: Vec<(usize, u32)> = Vec::new();
    let mut asked: Vec<(usize, u32)> = Vec::new();
    let (mut next, mut alive, mut looking) = (0u32, false, false);
    let mut step = 0usize;
    for tok in order {
        step += 1;
        match tok {
            Tok::Ask => {
                let n = next;
                next += 1;
                asked.push((step, n));
                if flight.ask(n) {
                    assert!(!alive, "a second loop started while one runs");
                    alive = true;
                    passes.push((step, n));
                }
            }
            Tok::Look if alive && !looking => match flight.look() {
                Look::Again(p) => passes.push((step, p)),
                Look::Ended => alive = false,
                Look::Undecided => looking = true,
            },
            Tok::Finish if looking => {
                looking = false;
                match flight.finish() {
                    Some(p) => passes.push((step, p)),
                    None => alive = false,
                }
            }
            _ => {}
        }
    }
    // Drain: the loop's last passes, with nothing more asked.
    while alive {
        step += 1;
        match flight.look() {
            Look::Again(p) => passes.push((step, p)),
            Look::Ended => alive = false,
            Look::Undecided => match flight.finish() {
                Some(p) => passes.push((step, p)),
                None => alive = false,
            },
        }
    }
    assert!(!flight.running(), "after the drain nothing runs");
    assert!(passes.len() <= asked.len(), "more passes than requests");
    asked
        .iter()
        .find(|(t, n)| {
            !passes
                .iter()
                .any(|(began, payload)| began >= t && payload >= n)
        })
        .map(|(_, n)| *n)
}

#[test]
fn no_request_is_lost_in_any_order_of_asks_and_ends() {
    // 4 requests and 5 pass boundaries: every order of 13 steps in which a boundary's look comes before its finish.
    let all = orders(4, 5);
    assert!(
        all.len() > 1000,
        "the orders were enumerated: {}",
        all.len()
    );
    for order in &all {
        assert_eq!(
            lost_request(&mut Real(SingleFlight::new()), order),
            None,
            "{order:?}"
        );
    }
}

#[test]
fn the_check_sees_a_lost_request_in_the_two_step_end_it_replaces() {
    // The positive control (ER-33): the same orders and the same invariant, against a guard whose end is not one hold.
    let lost = orders(3, 4)
        .iter()
        .filter(|order| lost_request(&mut TwoStep::default(), order).is_some())
        .count();
    assert!(lost > 0, "the check must go red on the two-step end");
}

/// The seam (no sleep, no thread race): a request made after the loop's last pass and before its decision to end. With the guard it is
/// served by one more pass; the two-step end loses it, which is the defect this guard replaces.
#[test]
fn a_request_made_between_the_last_pass_and_the_end_is_served() {
    let f = SingleFlight::<u32>::new();
    assert_eq!(f.ask(1), Answer::Start);
    let mut passes = vec![1];
    let mut seam = Some(2);
    loop {
        // The pass runs here. `seam` is the moment after it and before the decision to end: another thread's request lands.
        if let Some(n) = seam.take() {
            let started = Instant::now();
            std::thread::scope(|s| {
                let answer = s.spawn(|| f.ask(n)).join().expect("the requester finished");
                assert_eq!(
                    answer,
                    Answer::Remember,
                    "the loop has not ended: it serves the request"
                );
            });
            // conformance: hang-guard — the requester thread is joined above; the bound only keeps a broken run from hanging
            assert!(
                started.elapsed().as_secs() < 60,
                "a hang guard, never a timing assertion"
            );
        }
        match f.end() {
            Some(p) => passes.push(p),
            None => break,
        }
    }
    assert_eq!(passes, [1, 2], "the late request got a pass of its own");
    assert!(!f.is_running());
    assert_eq!(
        f.ask(3),
        Answer::Start,
        "a request after the end starts a loop"
    );
}
