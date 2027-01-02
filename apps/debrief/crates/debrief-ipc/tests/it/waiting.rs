//! The wait for an answer of a child that does nothing: who is given up and who is not. Nothing here is judged by the clock: a call that
//! is not excused stands still beside the one that is, and when it is given up, the other one has stood still for as long.

use debrief_ipc::launch::launch;
use debrief_ipc::peer::NoCalls;
use debrief_ipc::waiting::{answer, Caller, Meanwhile, NoAnswer, Patience, Working};
use debrief_ipc::{Child, IpcError};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Waits for an answer that never comes.
#[derive(Default)]
struct Waits {
    /// The child waits for Debrief.
    for_us: bool,
    looks: AtomicBool,
    cancelled: AtomicBool,
}

impl Caller for &Waits {
    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    fn item(&mut self, _: Vec<u8>) -> Result<(), IpcError> {
        Ok(())
    }

    fn meanwhile(&mut self, _: Option<Duration>) -> Meanwhile {
        self.looks.store(true, Ordering::SeqCst);
        Meanwhile {
            // What Debrief does for the child ends with the Cancel.
            waits_for_us: self.for_us && !self.cancelled(),
            ..Meanwhile::default()
        }
    }
}

fn unanswered(c: &Child, mut waits: &Waits) -> NoAnswer {
    let patience = Patience {
        // conformance: expiry-under-test — the call that stands still runs out of it, and the other one must not
        stall: Duration::from_secs(1),
        spin: Duration::MAX,
        ..Patience::default()
    };
    let mut stream = c.peer().stream(b"hang".to_vec(), 1).unwrap();
    answer(&mut stream, Working::on(c.pid(), patience), Duration::from_millis(5), &mut waits).expect_err("it never answers")
}

/// Two calls of one child, which does nothing. Only the one that waits for Debrief is not given up.
#[test]
fn a_child_that_waits_for_debrief_does_not_stand_still() {
    only_the_excused_call_goes_on();
}

#[test]
fn planted_red_the_mark_is_ignored() {
    debrief_ipc::planted::STEP.store(debrief_ipc::planted::MARK_IGNORED, Ordering::SeqCst);
    only_the_excused_call_goes_on();
}

fn only_the_excused_call_goes_on() {
    let c = launch(&crate::launch::spec(&[]), Arc::new(NoCalls)).unwrap();
    let excused = Waits {
        for_us: true,
        ..Waits::default()
    };
    std::thread::scope(|s| {
        let its = s.spawn(|| unanswered(&c, &excused));
        paddock_testkit::wait_until("the first call waits", || excused.looks.load(Ordering::SeqCst));
        let given_up = unanswered(&c, &Waits::default());
        excused.cancelled.store(true, Ordering::SeqCst);
        let its = its.join().unwrap();
        assert!(matches!(given_up, NoAnswer::Failed(IpcError::Stuck(_))), "{given_up:?}");
        assert!(matches!(its, NoAnswer::StillRuns), "{its:?}");
    });
}
