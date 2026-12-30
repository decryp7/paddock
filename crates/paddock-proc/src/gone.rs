//! Waiting for the end of programs that were told to end, for whoever decides on the answer. Whoever only writes a warning takes
//! [`crate::Leftover`], a picture of the moment after the end.

use crate::hang::{HangWatch, Verdict};
use crate::{Presence, ProcessId, Progress, STALL};
use std::time::{Duration, Instant};

/// How long a wait is silent before it names whom it waits for, and how often it says so again.
const FIRST_WORD: Duration = Duration::from_secs(10);
const NEXT_WORD: Duration = Duration::from_secs(60);

/// What the wait asks of the machine. A test has one with a clock of its own and no real program.
pub trait Machine {
    /// One look at all of them, answered in their order.
    fn look(&self, ids: &[ProcessId]) -> Vec<Presence>;
    /// The time since some fixed moment.
    fn now(&self) -> Duration;
    /// Pauses between two looks.
    fn pause(&self, pause: Duration);
    /// Whether whoever waits wants no more of it: asked after each look.
    fn give_up(&self) -> bool {
        false
    }
}

/// The machine this runs on; the moment is when it was made.
#[derive(Debug, Clone, Copy)]
pub struct ThisMachine(Instant);

impl ThisMachine {
    /// Its time starts now.
    pub fn now() -> ThisMachine {
        ThisMachine(Instant::now())
    }
}

impl Machine for ThisMachine {
    fn look(&self, ids: &[ProcessId]) -> Vec<Presence> {
        crate::identity::presences(ids)
    }

    fn now(&self) -> Duration {
        self.0.elapsed()
    }

    fn pause(&self, pause: Duration) {
        std::thread::sleep(pause);
    }
}

/// Waits until every program of `told` is known to have ended, and answers those of which that isn't known, with the last look at each. A
/// slow machine only makes it wait longer. It gives up when no more of them have ended for [`STALL`], the time after which everything here
/// counts as hung. That time is counted look by look ([`HangWatch`]), so a machine that stands still, and lets nobody look, doesn't use it
/// up. [`Machine::give_up`] ends it too, after any look. `say` hears after 10 s, and then every minute, whom the wait waits for.
///
/// It ends nobody and asks nobody to end: that comes before.
pub fn wait_gone(told: &[ProcessId], say: &mut dyn FnMut(&str)) -> Vec<(ProcessId, Presence)> {
    wait_gone_on(&ThisMachine::now(), told, say)
}

/// [`wait_gone`] on this machine or a test's.
pub fn wait_gone_on(
    on: &(impl Machine + ?Sized),
    told: &[ProcessId],
    say: &mut dyn FnMut(&str),
) -> Vec<(ProcessId, Presence)> {
    let micros = || u64::try_from(on.now().as_micros()).unwrap_or(u64::MAX);
    let began = on.now();
    let mut left = told.to_vec();
    let mut watch = HangWatch::new(STALL, micros());
    let mut pause = Duration::from_millis(1);
    let mut next_word = began + FIRST_WORD;
    loop {
        let looks = on.look(&left);
        let seen: Vec<_> = left.iter().copied().zip(looks).collect();
        let seen: Vec<_> = seen
            .into_iter()
            .filter(|(_, look)| *look != Presence::Gone)
            .collect();
        left = seen.iter().map(|(id, _)| *id).collect();
        // What a program does after it was told to end is no progress: the only one is that one more has ended.
        let gone = (told.len() - left.len()) as u64;
        let verdict = watch.observe(micros(), gone, || Some(Progress::from(0)));
        if left.is_empty() || matches!(verdict, Verdict::Hung(_)) || on.give_up() {
            return seen;
        }
        if on.now() >= next_word {
            say(&waits_for(&seen, on.now().saturating_sub(began)));
            next_word = on.now() + NEXT_WORD;
        }
        on.pause(pause);
        pause = (pause * 2).min(Duration::from_millis(100));
    }
}

/// The line that names whom a wait waits for.
fn waits_for(seen: &[(ProcessId, Presence)], since: Duration) -> String {
    let named: Vec<String> = seen
        .iter()
        .map(|(id, look)| match look {
            Presence::Unknown => format!("{id}, which cannot be looked at"),
            Presence::Running | Presence::Gone => id.to_string(),
        })
        .collect();
    format!(
        "waiting for the end of {}, told to end {} s ago; the wait gives up when no more of them have ended for {} minutes",
        named.join("; "),
        since.as_secs(),
        STALL.as_secs() / 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testchild::{Mode, child};
    use std::cell::Cell;

    /// A machine without real programs: each program (pid 1, 2, ...) ends when the test's own clock reaches its time (`None`: never), and
    /// until then a look at it says `until`. Every pause moves the clock, by `look` more than it asks for.
    struct Script {
        clock: Cell<Duration>,
        look: Duration,
        ends_at: Vec<Option<Duration>>,
        until: Presence,
        looks: Cell<usize>,
    }

    impl Script {
        fn new(ends_at: Vec<Option<Duration>>) -> Script {
            Script {
                clock: Cell::default(),
                look: Duration::ZERO,
                ends_at,
                until: Presence::Running,
                looks: Cell::default(),
            }
        }

        /// Waits for all of them: how many are left, and what was said.
        fn wait(&self) -> (Vec<(ProcessId, Presence)>, Vec<String>) {
            let ids: Vec<ProcessId> = (1..)
                .zip(&self.ends_at)
                .map(|(pid, _)| ProcessId::new(pid, crate::StartTime::from_micros(1)))
                .collect();
            let mut said = Vec::new();
            let left = wait_gone_on(self, &ids, &mut |line| said.push(line.to_string()));
            (left, said)
        }
    }

    impl Machine for Script {
        fn look(&self, ids: &[ProcessId]) -> Vec<Presence> {
            self.looks.set(self.looks.get() + 1);
            ids.iter()
                .map(|id| match self.ends_at[id.pid() as usize - 1] {
                    Some(at) if self.clock.get() >= at => Presence::Gone,
                    _ => self.until,
                })
                .collect()
        }

        fn now(&self) -> Duration {
            self.clock.get()
        }

        fn pause(&self, pause: Duration) {
            self.clock.set(self.clock.get() + pause + self.look);
        }
    }

    const S: fn(u64) -> Duration = Duration::from_secs;
    /// The end that CI run 12655 needed; a fixed 10 s did not wait for it.
    const LATE: Duration = Duration::from_millis(13_700);

    #[test]
    fn a_program_that_ends_late_has_ended_and_one_that_never_does_is_not_known_to_have() {
        let quick = Duration::ZERO;
        for (ends_after, look, left, what) in [
            (vec![], quick, 0, "nothing to wait for"),
            (
                vec![Some(S(0))],
                quick,
                0,
                "it had ended before the first look",
            ),
            (vec![Some(LATE)], quick, 0, "it ended late"),
            (
                vec![Some(S(290))],
                quick,
                0,
                "it ended just before the wait is given up",
            ),
            (
                vec![Some(S(250)), Some(S(500)), Some(S(750))],
                quick,
                0,
                "one after the other",
            ),
            (
                vec![Some(S(3600))],
                S(1200),
                0,
                "a machine that stands still between two looks",
            ),
            (vec![None], quick, 1, "it never ends"),
            (vec![Some(S(20)), None], quick, 1, "one of two never ends"),
        ] {
            // Without an end, the wait has one: the time without an end, a look or two more, and what went before.
            let last = ends_after
                .iter()
                .flatten()
                .max()
                .copied()
                .unwrap_or_default();
            let latest = last + STALL + S(5) + look * 2;
            let on = Script {
                look,
                ..Script::new(ends_after)
            };
            let (still, _) = on.wait();
            assert_eq!(still.len(), left, "{what}, after {:?}", on.now());
            assert!(on.now() <= latest, "{what}: {:?}", on.now());
        }
    }

    #[test]
    fn one_that_cannot_be_looked_at_is_left_with_that_answer() {
        for until in [Presence::Running, Presence::Unknown] {
            let on = Script {
                until,
                ..Script::new(vec![None])
            };
            let (left, said) = on.wait();
            assert_eq!(left.iter().map(|l| l.1).collect::<Vec<_>>(), [until]);
            assert!(on.now() >= STALL, "{:?}", on.now());
            assert_eq!(
                said[0].contains("cannot be looked at"),
                until == Presence::Unknown,
                "{}",
                said[0]
            );
        }
    }

    #[test]
    fn a_wait_names_whom_it_waits_for_after_10_s_and_then_every_minute() {
        let (_, said) = Script::new(vec![Some(S(9)), Some(S(9))]).wait();
        assert_eq!(said, [""; 0], "a quick end needs no word");
        let (_, said) = Script::new(vec![Some(S(1)), Some(S(100))]).wait();
        assert_eq!(said.len(), 2, "{said:?}");
        for (line, secs) in said.iter().zip(["10 s", "70 s"]) {
            assert!(
                line.contains("pid 2 ") && !line.contains("pid 1 "),
                "{line}"
            );
            assert!(line.contains(secs), "{line}");
        }
    }

    /// Real programs: one that was told to end is waited for, together with one that nobody ended until the wait had begun.
    #[test]
    fn real_programs_are_waited_for_until_the_last_has_ended() {
        let mut both = [(); 2].map(|()| crate::Supervised::spawn(child(Mode::Sleep)).unwrap());
        let ids = [0, 1].map(|n| both[n].process().unwrap());
        assert_eq!(presences_of(&ids), [Presence::Running; 2]);
        let (looked, wait_for_look) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            let [first, second] = &mut both;
            drop(first.kill());
            s.spawn(move || {
                wait_for_look
                    .recv_timeout(paddock_testkit::HANG_GUARD)
                    .unwrap();
                drop(second.kill());
            });
            /// This machine, which tells when it has looked.
            struct Tells(ThisMachine, std::sync::mpsc::Sender<()>);
            impl Machine for Tells {
                fn look(&self, ids: &[ProcessId]) -> Vec<Presence> {
                    let seen = self.0.look(ids);
                    paddock_env::nobody_waits(self.1.send(()));
                    seen
                }
                fn now(&self) -> Duration {
                    self.0.now()
                }
                fn pause(&self, pause: Duration) {
                    self.0.pause(pause);
                }
            }
            let on = Tells(ThisMachine::now(), looked);
            assert_eq!(wait_gone_on(&on, &ids, &mut |_| {}), []);
        });
        assert_eq!(wait_gone(&ids, &mut |_| {}), []);
    }

    fn presences_of(ids: &[ProcessId]) -> Vec<Presence> {
        ThisMachine::now().look(ids)
    }
}
