//! A trial (roadmap 2041), never to land: each answer and each push stops at a gate, and only the test opens it.

use futures::channel::oneshot;
use gpui::{App, Global, TestAppContext};
use paddock_testkit::wait::wait_until_within;
use std::cell::RefCell;
use std::panic::Location;
use std::rc::Rc;
use std::time::Duration;

/// The gate of one test. Without it everything goes as in the program.
#[derive(Clone, Default)]
pub struct Gate(Rc<RefCell<Inner>>);

impl Global for Gate {}

#[derive(Default)]
struct Inner {
    open: bool,
    next: u64,
    /// What is on its way, and which line began it.
    coming: Vec<(u64, &'static Location<'static>)>,
    /// What stands at the gate, the oldest first.
    here: Vec<oneshot::Sender<()>>,
}

/// Something that is on its way to the windows, until it is taken or nobody waits for it any more.
pub struct Coming {
    gate: Gate,
    id: u64,
}

impl Drop for Coming {
    fn drop(&mut self) {
        self.gate.0.borrow_mut().coming.retain(|(id, _)| *id != self.id);
    }
}

impl Coming {
    /// Waits at the gate until the test lets it in.
    pub async fn passes(self) {
        let stands = {
            let mut gate = self.gate.0.borrow_mut();
            (!gate.open).then(|| {
                let (lets_in, stands) = oneshot::channel();
                gate.here.push(lets_in);
                stands
            })
        };
        if let Some(stands) = stands {
            // Dropped is let in, too.
            drop(stands.await);
        }
    }
}

/// From now on something is on its way.
#[track_caller]
pub fn comes(cx: &App) -> Option<Coming> {
    let gate = cx.try_global::<Gate>()?.clone();
    let id = {
        let mut inner = gate.0.borrow_mut();
        inner.next += 1;
        let id = inner.next;
        inner.coming.push((id, Location::caller()));
        id
    };
    Some(Coming { gate, id })
}

fn gate(cx: &TestAppContext) -> Option<Gate> {
    cx.read(|cx| cx.try_global::<Gate>().cloned())
}

/// How many stand at the gate now.
pub fn at_the_gate(cx: &TestAppContext) -> usize {
    gate(cx).map_or(0, |gate| gate.0.borrow().here.len())
}

/// Lets the oldest so many in.
pub fn lets_in(many: usize, cx: &TestAppContext) {
    if let Some(gate) = gate(cx) {
        let goes: Vec<_> = {
            let mut inner = gate.0.borrow_mut();
            let many = many.min(inner.here.len());
            inner.here.drain(..many).collect()
        };
        drop(goes);
    }
}

/// From now on nothing waits any more.
pub fn opens(cx: &TestAppContext) {
    if let Some(gate) = gate(cx) {
        gate.0.borrow_mut().open = true;
        lets_in(usize::MAX, cx);
    }
}

/// Lets everything in until nothing is on its way.
#[track_caller]
pub fn settles(cx: &TestAppContext) {
    struct Says(Gate);
    impl Drop for Says {
        fn drop(&mut self) {
            if std::thread::panicking() {
                let inner = self.0.0.borrow();
                let coming: Vec<_> = inner.coming.iter().map(|(_, from)| from.to_string()).collect();
                eprintln!("GATE-NEVER-AT-REST: still on its way, begun at {coming:?}");
            }
        }
    }
    let Some(gate) = gate(cx) else { return };
    let _says = Says(gate.clone());
    // clock: data — only for this trial, so that a test that can never come to rest doesn't hold the runner for minutes
    wait_until_within("nothing is on its way to the windows", Duration::from_secs(60), || {
        cx.run_until_parked();
        lets_in(usize::MAX, cx);
        cx.run_until_parked();
        gate.0.borrow().coming.is_empty()
    });
}
