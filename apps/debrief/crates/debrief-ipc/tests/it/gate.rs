//! The gate before an update, against real child processes. The gate belongs to the whole process: nextest gives each test one of its own.

use crate::launch::spec;
use debrief_ipc::gate::{self, NotEnded};
use debrief_ipc::launch::{launch, launch_until, Child};
use debrief_ipc::peer::{CallCtx, Handler, NoCalls};
use debrief_ipc::supervisor::{Stop, Supervisor, SupervisorConfig};
use debrief_ipc::{IpcError, RemoteError};
use paddock_proc::ProcessId;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn supervised(handler: Arc<dyn Handler>) -> Supervisor<Child> {
    let s = spec(&[]);
    Supervisor::new(SupervisorConfig::new("the fake child"), move |stop: &Stop| {
        launch_until(&s, handler.clone(), stop)
    })
}

fn who(sup: &Supervisor<Child>) -> ProcessId {
    ProcessId::of(sup.call(|c| Ok(c.pid())).unwrap()).unwrap()
}

fn ask(sup: &Supervisor<Child>, text: &str) -> Result<String, IpcError> {
    sup.call(|c| c.peer().call(text.as_bytes().to_vec(), Some(paddock_testkit::HANG_GUARD)))
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

#[test]
fn no_child_starts_while_the_gate_is_shut_and_afterwards_one_does() {
    let (sup, shut) = (supervised(Arc::new(NoCalls)), gate::shut());
    assert!(matches!(launch(&spec(&[]), Arc::new(NoCalls)), Err(IpcError::NotNow(_))));
    for _ in 0..5 {
        let said = ask(&sup, "echo x").unwrap_err();
        assert!(matches!(&said, IpcError::NotNow(why) if why.contains("update")), "{said:?}");
    }
    assert_eq!(sup.status().crashes_in_window, 0, "that is no failure of the child");
    drop(shut);
    assert_eq!(ask(&sup, "echo x").unwrap(), "x");
}

#[test]
fn every_child_has_ended_before_an_update_and_whoever_stays_gets_new_ones() {
    let (one, other) = (supervised(Arc::new(NoCalls)), supervised(Arc::new(NoCalls)));
    let before = [who(&one), who(&other)];
    let shut = gate::shut();
    shut.wait(paddock_testkit::HANG_GUARD, &|| None).unwrap();
    assert!(before.iter().all(|child| child.has_ended()));
    drop(shut);
    assert_ne!(who(&one), before[0]);
    assert_eq!(ask(&other, "echo x").unwrap(), "x");
}

/// An import, or a question that takes long.
#[test]
fn work_that_is_under_way_goes_on_and_until_it_is_done_nothing_has_ended() {
    let ((begun, begins), (release, released)) = (channel(), channel::<()>());
    let released = Mutex::new(released);
    let host = move |_: &CallCtx, _: &[u8]| -> Result<Vec<u8>, RemoteError> {
        begun.send(()).unwrap();
        released.lock().unwrap().recv().unwrap();
        Ok(b"read to its end".to_vec())
    };
    let (sup, idle) = (supervised(Arc::new(host)), supervised(Arc::new(NoCalls)));
    let (child, beside) = (who(&sup), who(&idle));
    std::thread::scope(|scope| {
        let work = scope.spawn(|| ask(&sup, "ask it"));
        begins.recv().unwrap();
        let shut = gate::shut();
        // clock: expires — the work can't end before this test lets it, so the time has to run out
        let left = shut.wait(Duration::from_millis(200), &|| None).unwrap_err();
        assert!(matches!(left, NotEnded::StillRuns { others_ended: false, .. }), "{left:?}");
        assert!(child.confirmed_running());
        assert_eq!(who(&idle), beside, "nobody is ended for an update that isn't installed");
        release.send(()).unwrap();
        assert_eq!(work.join().unwrap().unwrap(), "read to its end");
        shut.wait(paddock_testkit::HANG_GUARD, &|| None).unwrap();
        assert!(child.has_ended() && beside.has_ended());
    });
}

/// A plugin is asked to begin a recording. It says so to Debrief, and answers. From then on no call runs on it, and it records.
#[test]
fn what_the_last_call_has_begun_is_seen_and_ends_nobody() {
    let ((begun, begins), (release, released)) = (channel(), channel::<()>());
    let (released, records) = (Mutex::new(released), Arc::new(AtomicBool::new(false)));
    let seen = records.clone();
    let host = move |_: &CallCtx, _: &[u8]| -> Result<Vec<u8>, RemoteError> {
        begun.send(()).unwrap();
        released.lock().unwrap().recv().unwrap();
        seen.store(true, Ordering::SeqCst);
        Ok(Vec::new())
    };
    let sup = supervised(Arc::new(host));
    let child = who(&sup);
    let under_way = || records.load(Ordering::SeqCst).then(|| "a recording".to_string());
    // Who runs already is still asked.
    let shut = gate::shut();
    std::thread::scope(|scope| {
        let asks = scope.spawn(|| ask(&sup, "ask it"));
        begins.recv().unwrap();
        let waits = scope.spawn(|| shut.wait(paddock_testkit::HANG_GUARD, &under_way));
        release.send(()).unwrap();
        asks.join().unwrap().unwrap();
        assert_eq!(waits.join().unwrap().unwrap_err(), NotEnded::UnderWay("a recording".into()));
    });
    assert_eq!(who(&sup), child, "it still records");
}

/// Its owner gave it up while it stood aside.
#[test]
fn a_child_that_was_given_up_meanwhile_does_not_come_back() {
    let sup = supervised(Arc::new(NoCalls));
    let child = who(&sup);
    let shut = gate::shut();
    let gives_up = || {
        sup.start_over();
        Some("something else".to_string())
    };
    shut.wait(paddock_testkit::HANG_GUARD, &gives_up).unwrap_err();
    drop(shut);
    assert_ne!(who(&sup), child);
}
