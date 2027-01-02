//! The gate before an update, against real child processes. The gate belongs to the whole process: nextest gives each test one of its own.

use crate::launch::spec;
use debrief_ipc::launch::{launch, launch_until, Child};
use debrief_ipc::peer::{CallCtx, Handler, NoCalls};
use debrief_ipc::supervisor::{Stop, Supervisor, SupervisorConfig};
use debrief_ipc::{gate, IpcError, RemoteError};
use paddock_proc::ProcessId;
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
    assert!(matches!(launch(&spec(&[]), Arc::new(NoCalls)), Err(IpcError::Denied(_))));
    for _ in 0..5 {
        let said = ask(&sup, "echo x").unwrap_err();
        assert!(matches!(&said, IpcError::Denied(why) if why.contains("update")), "{said:?}");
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
    shut.wait(paddock_testkit::HANG_GUARD).unwrap();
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
    let sup = supervised(Arc::new(host));
    let child = who(&sup);
    std::thread::scope(|scope| {
        let work = scope.spawn(|| ask(&sup, "ask it"));
        begins.recv().unwrap();
        let shut = gate::shut();
        // clock: expires — the work can't end before this test lets it, so the time has to run out
        let left = shut.wait(Duration::from_millis(200)).unwrap_err();
        assert_eq!(left.0, ["the fake child"]);
        assert!(child.confirmed_running());
        release.send(()).unwrap();
        assert_eq!(work.join().unwrap().unwrap(), "read to its end");
        shut.wait(paddock_testkit::HANG_GUARD).unwrap();
        assert!(child.has_ended());
    });
}
