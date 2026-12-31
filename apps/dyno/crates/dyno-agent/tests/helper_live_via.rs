#![allow(clippy::unwrap_used, clippy::expect_used)]

//! The live push says who read the process list and the "Other users" total (WP-PROC), end to end over the fake platform.

use dyno_agent::cli::ask;
use dyno_agent::paths::Dirs;
use dyno_agent::Running;
use dyno_core::others::{OtherUsers, ProcessProvenance};
use dyno_core::ports::{PlatformError, ProcessSource};
use dyno_core::process::{Measured, ProcessDetails, ProcessRef, ProcessSample};
use dyno_core::protocol::{LiveDetail, LiveUpdate, Message, Request};
use dyno_core::read_via::ReadVia;
use dyno_platform::fake::Fake;
use paddock_ipc::{BodyOptions, BodyPeer};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::Duration;

/// The fake's process table, saying the helper read it and counted three other accounts' processes. It counts how often it was told to ask
/// the helper again.
struct Helped(Fake, Arc<AtomicUsize>);
impl ProcessSource for Helped {
    fn processes(&mut self) -> Vec<ProcessSample> {
        self.0.clone().processes()
    }
    fn details(&mut self, t: ProcessRef) -> Result<ProcessDetails, PlatformError> {
        self.0.clone().details(t)
    }
    fn retry_helper(&mut self) {
        self.1.fetch_add(1, Ordering::SeqCst);
    }
    fn provenance(&self) -> ProcessProvenance {
        ProcessProvenance {
            processes: ReadVia::Helper,
            others: ReadVia::Helper,
            lists_others: false,
            others_total: Some(OtherUsers {
                count: 3,
                cpu: Measured::Value(1.5),
                memory: Measured::Value(3 << 30),
                partial: false,
            }),
            hint: None,
        }
    }
}

/// Runs `test` with the push of the readings, a way to subscribe, and how often the helper was to be asked again.
fn with_a_subscriber(test: impl FnOnce(&Receiver<LiveUpdate>, &dyn Fn(LiveDetail), &dyn Fn() -> usize)) {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let dirs = Dirs::at(tmp.path().join("data"));
    let fake = Fake::new();
    fake.add_process(dyno_platform::fake::process(100, "busy", 60.0));
    let mut platform = fake.platform();
    let asked = Arc::new(AtomicUsize::new(0));
    platform.processes = Box::new(Helped(fake.clone(), asked.clone()));
    let running = Running::start(dirs.clone(), platform, Box::new(fake.clone()), Box::new(|_| Ok(()))).unwrap();
    let d = dyno_agent::discovery::Discovery::read(&dirs.discovery()).unwrap();
    let conn = dyno_agent::wire::connect(&d.endpoint, &d.token().unwrap()).unwrap();
    let (tx, rx) = channel();
    let peer = BodyPeer::start(
        conn,
        BodyOptions::new("the agent").on_push(move |m| {
            if let Message::Live(l) = m {
                let _ = tx.send(*l);
            }
        }),
    )
    .unwrap();
    let subscribe = |detail| drop(ask(&peer, Request::Subscribe { detail }).unwrap());
    test(&rx, &subscribe, &|| asked.load(Ordering::SeqCst));
    running.stop();
}

fn next(updates: &Receiver<LiveUpdate>) -> LiveUpdate {
    updates.recv_timeout(Duration::from_secs(30)).expect("a live update")
}

#[test]
fn the_live_push_carries_who_read_the_processes_and_the_helpers_others_total() {
    with_a_subscriber(|updates, subscribe, _| {
        subscribe(LiveDetail::Processes);
        let live = next(updates);
        assert_eq!((live.via.processes, live.via.others), (ReadVia::Helper, ReadVia::Helper));
        assert_eq!(live.other_users.expect("the helper's total").count, 3);
    });
}

/// "Try again" on the page of the processes subscribes once more to what it has.
#[test]
fn each_request_for_the_processes_asks_the_helper_again() {
    with_a_subscriber(|updates, subscribe, asked| {
        // The answer to the request itself is the first; what was measured after it comes with the ones behind it.
        let measured = || (0..3).for_each(|_| drop(next(updates)));
        subscribe(LiveDetail::Processes);
        measured();
        assert_eq!(asked(), 1, "once, however often it is measured");
        subscribe(LiveDetail::Processes);
        measured();
        assert_eq!(asked(), 2);
        subscribe(LiveDetail::Summary);
        measured();
        assert_eq!(asked(), 2, "nobody looks at the processes");
    });
}
