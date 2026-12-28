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
pub(crate) const MOMENT: Duration = Duration::from_secs(2);
/// The longest wait that a test can ask for.
pub(crate) const LONGEST: Duration = Duration::from_secs(60);
/// By which a test that starts the program makes the wait longer: it reads a file right after the end, and on a machine that is held up the
/// short wait is over first. Only a build for tests reads it, so set by hand it changes nothing.
pub(crate) const WAIT_VAR: &str = "DEVKIT_RUN_DISK_WAIT";
/// The most writes that wait for a disk that does not answer; what comes on top is left out.
const MOST: usize = 1000;

/// How long one write is waited for. `asked` is the value of [`WAIT_VAR`]; it counts `under_test` alone, and never makes the wait shorter.
///
/// # Errors
///
/// When a test asks for something that is no time.
pub(crate) fn wait(under_test: bool, asked: Option<&str>) -> Result<Duration, String> {
    let asked = asked
        .filter(|_| under_test)
        .map(paddock_env::parse_duration);
    let asked = asked.transpose().map_err(|why| why.to_string())?;
    Ok(asked.map_or(MOMENT, |time| time.clamp(MOMENT, LONGEST)))
}

type Work = Box<dyn FnOnce() + Send>;

/// Why there is no answer of a write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoAnswer {
    /// It was not done in this time; it still may be.
    Late(Duration),
    /// As [`NoAnswer::Late`], after one before it that was waited for: this one was not.
    Behind,
    /// [`MOST`] writes wait already: it is left out.
    Full,
    /// The system gave no thread for it: it is left out.
    NoThread,
    /// It stopped half way.
    Stopped,
}

impl std::fmt::Display for NoAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NoAnswer::Late(most) => write!(
                f,
                "not done within {} s (a slow disk or a busy machine)",
                most.as_secs_f64()
            ),
            NoAnswer::Behind => {
                f.write_str("not done yet: a write before it still waits for the disk")
            }
            NoAnswer::Full => write!(f, "left out: {MOST} writes wait for the disk already"),
            NoAnswer::NoThread => f.write_str("left out: the system gave no thread for it"),
            NoAnswer::Stopped => f.write_str("it stopped half way"),
        }
    }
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
    pub fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, NoAnswer> {
        self.run_within(self.moment, work)
    }

    fn run_within<T: Send + 'static>(
        &self,
        limit: Duration,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, NoAnswer> {
        let state = &self.state;
        if state.waiting.load(Ordering::SeqCst) >= MOST {
            return Err(NoAnswer::Full);
        }
        let (say, answer) = channel();
        let work = Box::new(move || drop(say.send(work())));
        let way = self.way().ok_or(NoAnswer::NoThread)?;
        state.waiting.fetch_add(1, Ordering::SeqCst);
        if way.send(work).is_err() {
            state.waiting.fetch_sub(1, Ordering::SeqCst);
            return Err(NoAnswer::Stopped);
        }
        if self.is_silent() {
            return answer.try_recv().map_err(|why| match why {
                TryRecvError::Empty => NoAnswer::Behind,
                TryRecvError::Disconnected => NoAnswer::Stopped,
            });
        }
        // clock: matter — a disk that does not answer must not hold the command; what is missing is said
        answer.recv_timeout(limit).map_err(|why| match why {
            RecvTimeoutError::Timeout => {
                state.silent.store(true, Ordering::SeqCst);
                NoAnswer::Late(limit)
            }
            RecvTimeoutError::Disconnected => NoAnswer::Stopped,
        })
    }

    /// A way on which every write is left out, for that reason.
    #[cfg(test)]
    pub fn stuck(why: NoAnswer) -> Disk {
        let disk = Disk::waiting(paddock_testkit::HANG_GUARD);
        match why {
            NoAnswer::Full => disk.state.waiting.store(MOST, Ordering::SeqCst),
            // A way that leads nowhere, as one whose thread is gone.
            _ => *disk.way.lock().unwrap() = Some(channel().0),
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
            let started = thread.spawn(move || {
                    for work in asked {
                        #[expect(
                            clippy::let_underscore_must_use,
                            reason = "a panic is said by the panic hook; whoever asked hears that it stopped half way, and the other writes go on"
                        )]
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
                        state.waiting.fetch_sub(1, Ordering::SeqCst);
                        state.silent.store(false, Ordering::SeqCst);
                    }
                });
            if let Err(why) = started {
                // Said after the lock: the logger may write through this way.
                drop(way);
                log::warn!("There is no thread that writes to the disk: {why}");
                return None;
            }
            *way = Some(send);
        }
        way.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Set by hand it changes nothing in a program that somebody uses, and in a test it only makes the wait longer, up to its limit.
    #[test]
    fn only_a_test_makes_the_wait_longer() {
        for (under_test, asked, seconds) in [
            (false, None, 2),
            (false, Some("30s"), 2),
            (false, Some("no time"), 2),
            (true, None, 2),
            (true, Some("30s"), 30),
            (true, Some("60s"), 60),
            (true, Some("2h"), 60),
            (true, Some("1s"), 2),
            (true, Some("0"), 2),
        ] {
            let most = wait(under_test, asked);
            assert_eq!(most, Ok(Duration::from_secs(seconds)), "{asked:?}");
        }
        assert!(wait(true, Some("no time")).is_err());
    }

    /// A disk that does not answer is waited for once, and what was asked for meanwhile is done in its order when it answers.
    #[test]
    fn a_silent_disk_costs_one_wait_and_no_write() {
        let disk = Disk::default();
        let (go, wait) = channel::<()>();
        let done = Arc::new(Mutex::new(Vec::new()));
        // clock: expires — the disk does not answer
        let moment = Duration::from_millis(20);
        let first = disk.run_within(moment, move || wait.recv().is_err());
        assert_eq!(first, Err(NoAnswer::Late(moment)));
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
            assert_eq!(more, Err(NoAnswer::Behind));
        }
        asked.send(()).unwrap();
        answers.join().unwrap();
        paddock_testkit::wait::wait_until("the disk has done it all", || {
            done.lock().unwrap().len() == 3 && !disk.state.silent.load(Ordering::SeqCst)
        });
        assert_eq!(*done.lock().unwrap(), [0, 1, 2]);
        assert_eq!(disk.run_within(paddock_testkit::HANG_GUARD, || 7), Ok(7));
    }

    /// A write that stops half way is no slow disk: nobody waits for it, and the next one is waited for as ever.
    #[test]
    fn a_write_that_stops_half_way_is_not_a_silent_disk() {
        let disk = Disk::default();
        let stopped = disk.run_within(paddock_testkit::HANG_GUARD, || panic!("the test's own"));
        assert_eq!(stopped, Err::<(), _>(NoAnswer::Stopped));
        assert_eq!(disk.run_within(paddock_testkit::HANG_GUARD, || 7), Ok(7));
    }

    /// A write that nobody took counted as one that waits, so that in the end every later one was left out too.
    #[test]
    fn a_write_that_nobody_took_is_not_one_that_waits() {
        let disk = Disk::stuck(NoAnswer::Stopped);
        for _ in 0..MOST + 5 {
            assert_eq!(disk.run(|| ()), Err(NoAnswer::Stopped));
        }
        *disk.way.lock().unwrap() = None;
        assert_eq!(disk.run(|| 7), Ok(7), "there is a thread again");
    }

    #[test]
    fn a_silent_disk_keeps_a_bounded_number_of_writes() {
        let disk = Disk::default();
        let (go, wait) = channel::<()>();
        // clock: expires — the disk does not answer
        let moment = Duration::from_millis(1);
        let first = disk.run_within(moment, move || wait.recv().is_err());
        assert_eq!(first, Err(NoAnswer::Late(moment)));
        let last = (0..MOST + 5).map(|_| disk.run_within(moment, || ())).last();
        assert_eq!(last, Some(Err(NoAnswer::Full)));
        assert_eq!(disk.state.waiting.load(Ordering::SeqCst), MOST);
        drop(go);
    }
}
