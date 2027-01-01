//! A trial (roadmap 2041), never to land: each answer and each push stops at a gate, and only the test opens it.

use futures::channel::oneshot;
use gpui::{App, Global, TestAppContext};
use paddock_testkit::wait::wait_until_within;
use std::cell::RefCell;
use std::panic::Location;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Whether the work asks a person just now. Such a question isn't on its way: nobody knows when it is answered.
type WithAPerson = Arc<AtomicBool>;

thread_local! {
    static WORKS_FOR: RefCell<Option<WithAPerson>> = const { RefCell::new(None) };
}

/// From now on this thread does the work that `person` belongs to.
pub fn works_for(person: Option<WithAPerson>) {
    WORKS_FOR.replace(person);
}

/// Until this is dropped the work of this thread waits for a person.
pub struct PersonAnswers(Option<WithAPerson>);

impl Drop for PersonAnswers {
    fn drop(&mut self) {
        if let Some(person) = &self.0 {
            person.store(false, Ordering::SeqCst);
        }
    }
}

/// A person is asked now.
pub fn person_answers() -> PersonAnswers {
    let person = WORKS_FOR.with_borrow(Clone::clone);
    if let Some(person) = &person {
        person.store(true, Ordering::SeqCst);
    }
    PersonAnswers(person)
}

/// The gate of one test. Without it everything goes as in the program.
#[derive(Clone, Default)]
pub struct Gate(Rc<RefCell<Inner>>);

impl Global for Gate {}

#[derive(Default)]
struct Inner {
    open: bool,
    next: u64,
    /// What is on its way, and which line began it.
    coming: Vec<(u64, &'static Location<'static>, WithAPerson)>,
    /// What stands at the gate, the oldest first.
    here: Vec<oneshot::Sender<()>>,
}

/// Something that is on its way to the windows, until it is taken or nobody waits for it any more.
pub struct Coming {
    gate: Gate,
    id: u64,
    person: WithAPerson,
}

impl Drop for Coming {
    fn drop(&mut self) {
        self.gate.0.borrow_mut().coming.retain(|(id, ..)| *id != self.id);
    }
}

impl Coming {
    /// For [`works_for`].
    pub fn person(&self) -> WithAPerson {
        self.person.clone()
    }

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
    let person = WithAPerson::default();
    let id = {
        let mut inner = gate.0.borrow_mut();
        inner.next += 1;
        let id = inner.next;
        inner.coming.push((id, Location::caller(), person.clone()));
        id
    };
    Some(Coming { gate, id, person })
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
                let coming: Vec<_> = inner.coming.iter().map(|(_, from, _)| from.to_string()).collect();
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
        let inner = gate.0.borrow();
        inner.coming.iter().all(|(.., person)| person.load(Ordering::SeqCst))
    });
}
