//! What comes to the windows from other threads stops at a gate, and only the test opens it.
//!
//! A test that **looks** lets in only what stood at the gate before its look. So one that forgets to wait sees the old state at every run, on
//! every machine. A test that **acts** lets everything in first, until nothing is on its way. Without [`Gate`] nothing stops, as in the program.

use super::page::refuses_in_a_look;
use crate::{App, Global, TestAppContext};
use futures::channel::oneshot;
use paddock_testkit::wait::wait_for_seen;
use std::cell::{Cell, RefCell};
use std::panic::Location;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// Whether a person is asked just now. Such a question isn't on its way: nobody knows when it is answered.
type WithAPerson = Arc<AtomicBool>;
type Runs = Arc<Mutex<Vec<&'static Location<'static>>>>;

thread_local! {
    /// The question for which this thread works.
    static WORKS_FOR: RefCell<Option<WithAPerson>> = const { RefCell::new(None) };
    static GOES_ON: Cell<bool> = const { Cell::new(false) };
}

/// The gate of one test. What it counts belongs to this test and not to the process.
#[derive(Clone, Default)]
pub struct Gate {
    inner: Rc<RefCell<Inner>>,
    /// The threads that work, by the line that began them. One can go on when nobody waits for its answer any more.
    runs: Runs,
}

impl Global for Gate {}

#[derive(Default)]
struct Inner {
    open: bool,
    next: u64,
    /// What is on its way, and the line that began it.
    coming: Vec<(u64, &'static Location<'static>, WithAPerson)>,
    /// What stands at the gate, the oldest first.
    here: Vec<oneshot::Sender<()>>,
}

impl Gate {
    fn of(cx: &TestAppContext) -> Option<Self> {
        cx.read(|cx| cx.try_global::<Self>().cloned())
    }

    /// The lines of code that began what is on its way. A question that a person has isn't among them.
    pub fn on_its_way(&self) -> Vec<String> {
        let inner = self.inner.borrow();
        let moves = inner.coming.iter().filter(|(.., person)| !person.load(Ordering::SeqCst));
        moves.map(|(_, from, _)| from.to_string()).collect()
    }

    /// The lines of code that began what still works on another thread.
    pub fn runs(&self) -> Vec<String> {
        let runs = self.runs.lock().unwrap_or_else(PoisonError::into_inner);
        runs.iter().map(ToString::to_string).collect()
    }

    fn lets_in(&self, many: usize) {
        // Taken out first: whoever is let in may ask the next thing at once.
        let goes: Vec<_> = {
            let mut inner = self.inner.borrow_mut();
            let many = many.min(inner.here.len());
            inner.here.drain(..many).collect()
        };
        drop(goes);
    }

    /// From now on nothing stops any more, for the end of a test.
    pub fn opens(&self) {
        self.inner.borrow_mut().open = true;
        self.lets_in(usize::MAX);
    }
}

/// Something that is on its way to the windows, until they take it or nobody waits for it any more.
pub struct Coming {
    gate: Gate,
    id: u64,
    from: &'static Location<'static>,
    person: WithAPerson,
}

impl Drop for Coming {
    fn drop(&mut self) {
        self.gate.inner.borrow_mut().coming.retain(|(id, ..)| *id != self.id);
    }
}

/// From now on something is on its way. `None`: this test has no gate.
#[track_caller]
pub fn comes(cx: &App) -> Option<Coming> {
    comes_from(Location::caller(), cx)
}

/// The same, begun by this line.
pub fn comes_from(from: &'static Location<'static>, cx: &App) -> Option<Coming> {
    let gate = cx.try_global::<Gate>()?.clone();
    let person = WithAPerson::default();
    let id = {
        let mut inner = gate.inner.borrow_mut();
        inner.next += 1;
        let id = inner.next;
        inner.coming.push((id, from, person.clone()));
        id
    };
    Some(Coming { gate, id, from, person })
}

impl Coming {
    /// For the thread that does the work.
    pub fn work(&self) -> Work {
        let (runs, from) = (self.gate.runs.clone(), self.from);
        runs.lock().unwrap_or_else(PoisonError::into_inner).push(from);
        let person = self.person.clone();
        Work { runs, from, person }
    }

    /// Stops at the gate until the test lets it in.
    pub async fn passes(self) {
        let stands = {
            let mut inner = self.gate.inner.borrow_mut();
            (!inner.open).then(|| {
                let (lets_in, stands) = oneshot::channel();
                inner.here.push(lets_in);
                stands
            })
        };
        if let Some(stands) = stands {
            // conformance: dropped-error — the sender is dropped to let it in, so this is never more than "go on"
            let (Ok(()) | Err(_)) = stands.await;
        }
    }
}

/// The work of one thread, until this is dropped.
pub struct Work {
    runs: Runs,
    from: &'static Location<'static>,
    person: WithAPerson,
}

impl Work {
    /// Called on the thread itself, for [`with_a_person`].
    pub fn begins(&self) {
        WORKS_FOR.replace(Some(self.person.clone()));
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let mut runs = self.runs.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(own) = runs.iter().position(|from| *from == self.from) {
            runs.swap_remove(own);
        }
    }
}

/// Until this is dropped, a person has the question of this thread.
pub struct Person(Option<WithAPerson>);

/// This thread asks a person now.
pub fn with_a_person() -> Person {
    let person = WORKS_FOR.with_borrow(Clone::clone);
    if let Some(person) = &person {
        person.store(true, Ordering::SeqCst);
    }
    Person(person)
}

impl Drop for Person {
    fn drop(&mut self) {
        if let Some(person) = &self.0 {
            person.store(false, Ordering::SeqCst);
        }
    }
}

/// The person answers. What they were asked for is on its way again from this moment, and not only when the other thread wakes up.
pub fn person_answers(cx: &TestAppContext, answers: impl FnOnce(&TestAppContext)) {
    if let Some(gate) = Gate::of(cx) {
        for (.., person) in &gate.inner.borrow().coming {
            person.store(false, Ordering::SeqCst);
        }
    }
    answers(cx);
    cx.run_until_parked();
}

/// Looks once. When it doesn't hold, what stood at the gate before the look goes in: what the look sees in another program may be newer than
/// what the windows know of it, and then it must not hold by chance.
pub fn looks(cx: &TestAppContext, holds: impl FnOnce() -> bool) -> bool {
    cx.run_until_parked();
    let gate = Gate::of(cx);
    let stood = gate.as_ref().map_or(0, |gate| gate.inner.borrow().here.len());
    let is_so = super::only_looks(holds);
    if let Some(gate) = gate.filter(|_| !is_so) {
        gate.lets_in(stood);
    }
    is_so
}

/// Lets in what stands at the gate now, and waits for nothing.
pub(super) fn lets_all_in(cx: &TestAppContext) {
    if let Some(gate) = Gate::of(cx) {
        gate.lets_in(usize::MAX);
    }
}

/// Lets everything in, until nothing is on its way.
#[track_caller]
pub fn rests(cx: &TestAppContext) {
    refuses_in_a_look("let everything in");
    let Some(gate) = Gate::of(cx) else {
        return cx.run_until_parked();
    };
    let goes_in = || {
        cx.run_until_parked();
        gate.lets_in(usize::MAX);
        cx.run_until_parked();
    };
    if GOES_ON.get() {
        return goes_in();
    }
    wait_for_seen("nothing is on its way to the windows; begun by these lines", || {
        goes_in();
        let coming = gate.on_its_way();
        if coming.is_empty() { Ok(()) } else { Err(coming) }
    });
}

/// Acts while something is on its way, because the test holds its answer back with `_held`: a lock, a channel, whatever has to go before the
/// answer can come. What only holds in passing, such as a button that is off until an answer comes, can be seen in here and nowhere else;
/// without something that holds it, a fast answer is there before the look. Let everything in before you hold it ([`rests`]): then nothing
/// else is on its way.
pub fn meanwhile<H: ?Sized, T>(_held: &H, acts: impl FnOnce() -> T) -> T {
    struct Before(bool);
    impl Drop for Before {
        fn drop(&mut self) {
            GOES_ON.set(self.0);
        }
    }
    let _before = Before(GOES_ON.replace(true));
    acts()
}

/// Lets everything in and then moves the clock of the windows. What becomes due is on its way afterwards.
#[track_caller]
pub fn later(cx: &TestAppContext, time: std::time::Duration) {
    rests(cx);
    cx.executor().advance_clock(time);
    cx.run_until_parked();
}
