//! The small writes of a run into the state folder: its troubleshooting log, what its steps teach the next run. None of them is worth a run that
//! stands still, so one thread does them, one after the other, and who asks for one waits a moment at most.
//!
//! The wait is there because a program may end right after its last line. A disk that does not answer costs that moment once: from then on
//! nobody waits, until it has answered again. What was asked for meanwhile is still done, in its order.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// How long one write is waited for, unless a test says otherwise.
const MOMENT: Duration = Duration::from_secs(2);
/// The most writes that wait for a disk that does not answer; what comes on top is left out.
const MOST: usize = 1000;

type Work = Box<dyn FnOnce() + Send>;

/// Why there is no answer to a write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Undone {
    /// It is not done yet: the disk does not answer.
    Late,
    /// It broke off with a panic.
    Broken,
    /// It is left out: the system gives no thread to do it.
    NoThread,
    /// It is left out: [`MOST`] others waited for the disk already.
    Full,
}

#[derive(Debug, Default)]
struct State {
    waiting: AtomicUsize,
    silent: AtomicBool,
}

/// The way to the disk of one run. The thread starts with the first write and ends when this is dropped and everything is done.
pub(crate) struct Disk {
    moment: Duration,
    way: Mutex<Option<Sender<Work>>>,
    state: Arc<State>,
}

impl Default for Disk {
    fn default() -> Disk {
        Disk::waiting(MOMENT)
    }
}

impl Disk {
    /// A way on which each write is waited for `moment` long.
    pub fn waiting(moment: Duration) -> Disk {
        Disk {
            moment,
            way: Mutex::default(),
            state: Arc::default(),
        }
    }

    /// Does `work` on the disk's thread, and what it answers.
    ///
    /// # Errors
    ///
    /// Why that is not known: `work` is left out, or not done yet.
    pub fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, Undone> {
        self.run_within(self.moment, work)
    }

    fn run_within<T: Send + 'static>(
        &self,
        limit: Duration,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, Undone> {
        let state = &self.state;
        if state.waiting.load(Ordering::SeqCst) >= MOST {
            return Err(Undone::Full);
        }
        let (say, answer) = channel();
        let work = Box::new(move || drop(say.send(work())));
        state.waiting.fetch_add(1, Ordering::SeqCst);
        if !self.way().is_some_and(|way| way.send(work).is_ok()) {
            // The system gives no thread. It is not done here instead: nothing would end the wait for a disk that does not answer.
            state.waiting.fetch_sub(1, Ordering::SeqCst);
            return Err(Undone::NoThread);
        }
        if self.is_silent() {
            return answer.try_recv().map_err(|why| match why {
                TryRecvError::Empty => Undone::Late,
                TryRecvError::Disconnected => Undone::Broken,
            });
        }
        let answer = answer.recv_timeout(limit).map_err(|why| match why {
            RecvTimeoutError::Timeout => Undone::Late,
            RecvTimeoutError::Disconnected => Undone::Broken,
        });
        if matches!(answer, Err(Undone::Late)) {
            state.silent.store(true, Ordering::SeqCst);
        }
        answer
    }

    /// A way on which every write is left out, for that reason.
    #[cfg(test)]
    pub fn stuck(why: Undone) -> Disk {
        let disk = Disk::waiting(paddock_testkit::HANG_GUARD);
        match why {
            // A way that leads nowhere, as one whose thread is gone.
            Undone::NoThread => *disk.way.lock().unwrap() = Some(channel().0),
            _ => disk.state.waiting.store(MOST, Ordering::SeqCst),
        }
        disk
    }

    /// Whether it did not answer the last time somebody waited, and has not since.
    pub fn is_silent(&self) -> bool {
        self.state.silent.load(Ordering::SeqCst)
    }

    /// The thread's own end of the way; `None` when the system gives no thread.
    fn way(&self) -> Option<Sender<Work>> {
        let mut way = self.way.lock().unwrap_or_else(PoisonError::into_inner);
        if way.is_none() {
            let (send, asked) = channel::<Work>();
            let state = Arc::clone(&self.state);
            let thread = std::thread::Builder::new().name("run-disk".into());
            thread
                .spawn(move || {
                    for work in asked {
                        // A panic costs its own answer and no other write.
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
                        state.waiting.fetch_sub(1, Ordering::SeqCst);
                        state.silent.store(false, Ordering::SeqCst);
                    }
                })
                .ok()?;
            *way = Some(send);
        }
        way.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A disk that does not answer is waited for once, and what was asked for meanwhile is done in its order when it answers.
    #[test]
    fn a_silent_disk_costs_one_wait_and_no_write() {
        let disk = Disk::default();
        let (go, wait) = channel::<()>();
        let done = Arc::new(Mutex::new(Vec::new()));
        // clock: expires — the disk does not answer
        let moment = Duration::from_millis(20);
        let first = disk.run_within(moment, move || wait.recv().is_err());
        assert_eq!(first, Err(Undone::Late));
        // Who waits for the writes that follow gets their answer: the disk answers then.
        let (asked, all) = channel();
        let answers = std::thread::spawn(move || {
            // clock: data — conformance: expiry-under-test — no write may be waited for; else the disk answers after this time, so the test ends
            let _ = all.recv_timeout(Duration::from_secs(10));
            drop(go);
        });
        for n in 0..3 {
            let done = Arc::clone(&done);
            let more = disk.run_within(paddock_testkit::HANG_GUARD, move || {
                done.lock().unwrap().push(n)
            });
            assert_eq!(more, Err(Undone::Late));
        }
        asked.send(()).unwrap();
        answers.join().unwrap();
        paddock_testkit::wait::wait_until("the disk has done it all", || {
            done.lock().unwrap().len() == 3 && !disk.state.silent.load(Ordering::SeqCst)
        });
        assert_eq!(*done.lock().unwrap(), [0, 1, 2]);
        assert_eq!(disk.run_within(paddock_testkit::HANG_GUARD, || 7), Ok(7));
    }

    /// Without a thread each write that was left out still counted as one that waits, so that in the end every later one was left out too.
    #[test]
    fn a_write_that_found_no_thread_is_not_one_that_waits() {
        let disk = Disk::stuck(Undone::NoThread);
        for _ in 0..MOST + 5 {
            assert_eq!(disk.run(|| ()), Err(Undone::NoThread));
        }
        *disk.way.lock().unwrap() = None;
        assert_eq!(disk.run(|| 7), Ok(7), "there are threads again");
        // A panic of one write is that one's alone.
        let broken: Result<(), Undone> = disk.run(|| panic!("expected by this test"));
        assert_eq!(broken, Err(Undone::Broken));
        assert_eq!((disk.is_silent(), disk.run(|| 7)), (false, Ok(7)));
    }

    #[test]
    fn a_silent_disk_keeps_a_bounded_number_of_writes() {
        let disk = Disk::default();
        let (go, wait) = channel::<()>();
        // clock: expires — the disk does not answer
        let moment = Duration::from_millis(1);
        let _ = disk.run_within(moment, move || wait.recv().is_err());
        for _ in 0..MOST + 5 {
            let _ = disk.run_within(moment, || ());
        }
        assert_eq!(disk.state.waiting.load(Ordering::SeqCst), MOST);
        assert_eq!(disk.run_within(moment, || ()), Err(Undone::Full));
        drop(go);
    }
}
