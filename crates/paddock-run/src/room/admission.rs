//! How a step starts: the one place that says whether it waits for room, how many threads its command gets, what is said about both, what
//! its record keeps of it, and that nothing below it waits again. A `run` and a step of a CI job both ask here.

use super::{PASSED_VAR, Room, is_heavy, with_threads};
use crate::history::History;
use crate::log::Field;
use crate::programs::{AnswerWord, Fact, Service, Work};
use crate::running::RunMark;
use crate::session::Session;
use std::process::Command;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

/// What is known of a step before it starts.
#[derive(Debug, Clone, Copy, Default)]
pub struct Asks<'a> {
    /// Its name in the lines.
    pub name: &'a str,
    /// The name under which the memory it needs is known here.
    pub key: Option<&'a str>,
    /// What its caller says it is for: a compile or test step waits, whatever its command is.
    pub work: Option<Work>,
    /// Its command line; empty for a line of a shell.
    pub words: &'a [String],
    /// The number of threads that its caller asks for.
    pub threads: Option<u32>,
    /// It was told not to wait, or what it belongs to has waited.
    pub settled: bool,
    /// Why nobody else who waits can be seen, when that is known before.
    pub alone: Option<&'a str>,
}

/// How a step starts.
#[derive(Debug, Default)]
pub struct Admission {
    room: Option<Arc<Room>>,
    settled: bool,
    /// The number of threads, and the command line with it; `None`: the command takes no number.
    threads: Option<(u32, Option<Vec<String>>)>,
}

impl Admission {
    /// Waits for room when this step has to, as a part of the run `h`. Without a run it belongs to work that does not wait.
    pub fn of(h: Option<&Session>, asks: &Asks<'_>, stopped: &dyn Fn() -> bool) -> Admission {
        let waits = h.filter(|h| !asks.settled && !h.cfg.waited);
        let heavy = matches!(asks.work, Some(Work::Compile | Work::Test)) || is_heavy(asks.words);
        let room = waits.filter(|_| heavy).and_then(|h| {
            let need = asks.key.and_then(|key| memory(h).highest(key));
            let need = need.map_or(h.cfg.wait.memory_mb, |bytes| bytes.div_ceil(1 << 20));
            OF_THIS_RUN.wait(need, stopped, |need| look(h, asks, need, stopped))
        });
        let late = room.as_ref().is_some_and(|r| r.late.is_some());
        let threads = if late { Some(1) } else { asks.threads };
        Admission {
            settled: waits.is_none() || heavy,
            threads: threads.map(|n| (n, with_threads(asks.words, n))),
            room,
        }
    }

    /// Whether it waited or looked, so that what comes after it does not.
    pub fn has_looked(&self) -> bool {
        self.room.is_some()
    }

    /// How long it waited.
    pub fn waited(&self) -> Duration {
        self.room.as_ref().map_or(Duration::ZERO, |r| r.waited)
    }

    /// The command line to run in the place of the one that was asked for, when its number of threads changes.
    pub fn words(&self) -> Option<&[String]> {
        self.threads.as_ref()?.1.as_deref()
    }

    /// What to say about its threads.
    pub fn text(&self) -> Option<String> {
        let (n, words) = self.threads.as_ref()?;
        Some(match words {
            Some(_) => format!("the command gets {n} thread(s)"),
            None => "threads unchanged: the command takes no number, or an unknown one".into(),
        })
    }

    /// Tells the command that the wait is settled, for everything below it. A light step says nothing where nobody has waited yet: a heavy one
    /// that it starts is then the first.
    pub fn hand_on(&self, command: &mut Command) {
        if self.settled {
            command.env(PASSED_VAR, "1");
        }
    }

    /// What the record keeps, so that its reader sees what the screen said (ER-33).
    pub fn facts(&self) -> Vec<Fact> {
        let Some(room) = &self.room else {
            return Vec::new();
        };
        let answer = if room.late.is_some() {
            AnswerWord::Silent
        } else {
            AnswerWord::Ok
        };
        let unthreaded = room.late.is_some() && self.words().is_none();
        let all = [
            room.service().map(|service| (service, answer)),
            room.alone
                .as_ref()
                .map(|_| ("room-others", AnswerWord::Unreachable)),
            unthreaded.then_some(("room-threads", AnswerWord::Unchanged)),
        ];
        let all = all.into_iter().flatten();
        all.filter_map(|(service, answer)| Service::waited_for(service, room.waited, answer))
            .map(Fact::Service)
            .collect()
    }
}

/// Keeps for the next step of this name what a good one needed of the memory. `None` and 0: it was not looked at.
///
/// # Errors
///
/// When the history cannot be written; it is as it was then.
pub fn learn(h: &Session, key: &str, peak: Option<u64>) -> std::io::Result<()> {
    match peak {
        Some(bytes) if bytes > 0 => memory(h).add(key, bytes, h.now()),
        _ => Ok(()),
    }
}

fn memory(h: &Session) -> History {
    History::of_memory(&h.cfg.root)
}

/// Waits for room with `need` MiB free, and says and logs what is missing and who works meanwhile.
fn look(h: &Session, asks: &Asks<'_>, need: &dyn Fn() -> u64, stopped: &dyn Fn() -> bool) -> Room {
    let name = asks.name;
    let say = |missing: &str| {
        let who = RunMark::running(&h.cfg.root);
        let who = if who.is_empty() {
            "no step of this folder".into()
        } else {
            who.join(", ")
        };
        let line = format!("{name} {missing}. Running now: {who}");
        (h.say)(&line);
        h.log.info("run.room", h.own(&line), &[]);
    };
    let mut room = super::Ask {
        root: &h.cfg.root,
        limits: h.cfg.wait,
        need,
        first: h.cfg.first,
        load: h.load.as_ref(),
        clock: h.clock.as_ref(),
        stopped,
        say: &say,
    }
    .wait();
    if let Some(why) = asks.alone {
        room.alone.get_or_insert_with(|| why.into());
    }
    h.log.info(
        "run.room",
        "looked for room",
        &[
            ("WaitedSeconds", Field::from(room.waited.as_secs_f64())),
            ("Found", Field::from(h.own(&room.seen.text()))),
            ("NeededMemoryMb", Field::from(need())),
            (
                "Missing",
                Field::from(room.late.map(|why| h.own(&why.to_string()))),
            ),
            ("Alone", Field::from(room.alone.as_ref().map(|a| h.own(a)))),
        ],
    );
    if let Some(told) = room.text() {
        let warning = if room.late.is_some() {
            "::warning::run: "
        } else {
            ""
        };
        (h.say)(&format!("{warning}{name} {told}"));
    }
    room
}

/// The wait of this process: its first compile or test step waits, others that come meanwhile wait with it, and later ones do not: they
/// have nothing of it, neither the time nor its one thread.
static OF_THIS_RUN: Once = Once::new();

/// One wait for all who come while it lasts.
pub(super) struct Once {
    state: Mutex<State>,
    over: Condvar,
}

struct State {
    phase: Phase,
    /// The most free memory that any of them needs, MiB.
    need: u64,
}

enum Phase {
    Nobody,
    Waits,
    Over(Arc<Room>),
}

/// How often one who waits with another looks at its own stop.
const OWN_STOP: Duration = Duration::from_millis(100);

impl Once {
    pub(super) const fn new() -> Once {
        Once {
            state: Mutex::new(State {
                phase: Phase::Nobody,
                need: 0,
            }),
            over: Condvar::new(),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits with `wait`, which asks how much memory they need by then, or with the one who waits already. `None`: that is over. One that
    /// is `stopped` meanwhile waits no longer; when it is the one who looked, the next one looks.
    pub(super) fn wait(
        &self,
        need: u64,
        stopped: &dyn Fn() -> bool,
        wait: impl FnOnce(&dyn Fn() -> u64) -> Room,
    ) -> Option<Arc<Room>> {
        let mut state = self.state();
        if matches!(state.phase, Phase::Over(_)) {
            return None;
        }
        state.need = state.need.max(need);
        loop {
            match &state.phase {
                Phase::Nobody => break,
                Phase::Over(room) => return Some(Arc::clone(room)),
                Phase::Waits => {
                    if stopped() {
                        return Some(Arc::default());
                    }
                    let woken = self.over.wait_timeout(state, OWN_STOP);
                    state = woken.unwrap_or_else(PoisonError::into_inner).0;
                }
            }
        }
        state.phase = Phase::Waits;
        drop(state);
        let mut turn = Turn {
            once: self,
            room: None,
        };
        let room = Arc::new(wait(&|| self.state().need));
        turn.room = (!stopped()).then(|| Arc::clone(&room));
        Some(room)
    }
}

/// The one who looks. When it has no answer, stopped or in a panic, the next one takes its place.
struct Turn<'a> {
    once: &'a Once,
    room: Option<Arc<Room>>,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.once.state().phase = self.room.take().map_or(Phase::Nobody, Phase::Over);
        self.once.over.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room::Why;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::channel;

    fn long() -> Room {
        Room {
            // clock: data — what a made-up wait says it took
            waited: Duration::from_secs(600),
            why: Some(Why::Behind),
            late: Some(Why::Behind),
            ..Room::default()
        }
    }

    /// One long wait slows the steps that waited, and no step that comes when it is over.
    #[test]
    fn a_step_that_comes_when_the_wait_is_over_has_nothing_of_it() {
        let once = Once::new();
        let first = once.wait(1, &|| false, |_| long());
        assert!(
            first.is_some_and(|r| r.late.is_some()),
            "the control: the step that waited is told"
        );
        assert!(once.wait(1, &|| false, |_| long()).is_none());
    }

    /// Two steps of one process: the second one's need counts for the look of the first, and its own stop ends its wait at once.
    #[test]
    fn who_joins_a_wait_brings_its_need_and_keeps_its_own_stop() {
        let once = &Once::new();
        let (begun, has_begun) = channel();
        let (go, may_go) = channel::<()>();
        std::thread::scope(|s| {
            let first = s.spawn(move || {
                once.wait(5, &|| false, |need| {
                    let before = need();
                    begun.send(()).unwrap();
                    may_go.recv().unwrap();
                    assert_eq!((before, need()), (5, 9));
                    long()
                })
            });
            has_begun.recv().unwrap();
            let looks = |_: &dyn Fn() -> u64| -> Room { panic!("the first one looks") };
            let stopped = once.wait(9, &|| true, looks).unwrap();
            assert!(stopped.late.is_none(), "it has nothing of a wait it left");
            let second = s.spawn(move || once.wait(7, &|| false, looks));
            go.send(()).unwrap();
            assert!(first.join().unwrap().unwrap().late.is_some());
            // It waited with the first, or came when that was over.
            let second = second.join().unwrap();
            assert!(second.is_none_or(|r| r.late.is_some()));
        });
    }

    /// One that is stopped, or fails, leaves the look to the next.
    #[test]
    fn a_look_without_an_answer_is_taken_over() {
        let once = Once::new();
        let stop = AtomicBool::new(false);
        let left = once.wait(1, &|| stop.load(Ordering::SeqCst), |_| {
            stop.store(true, Ordering::SeqCst);
            Room::default()
        });
        assert!(left.is_some());
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            once.wait(1, &|| false, |_| panic!("the test's own panic"))
        }));
        assert!(failed.is_err());
        assert!(
            once.wait(1, &|| false, |_| long())
                .is_some_and(|r| r.late.is_some())
        );
    }

    /// What is told to the command, to the record and on the screen, for each way in which a step starts.
    #[test]
    fn a_step_hands_on_that_the_wait_is_settled_and_tells_what_it_could_not_do() {
        let words = |line: &str| line.split(' ').map(String::from).collect::<Vec<_>>();
        let handed = |a: &Admission| {
            let mut command = paddock_proc::command("x");
            a.hand_on(&mut command);
            command
                .get_envs()
                .any(|(name, value)| name == PASSED_VAR && value.is_some_and(|value| value == "1"))
        };
        let build = words("cargo build");
        let asks = Asks {
            words: &build,
            ..Asks::default()
        };
        // Work that does not wait: a landing's step, and one inside a step.
        let landing = Admission::of(None, &asks, &|| false);
        assert!(handed(&landing) && !landing.has_looked());
        assert_eq!((landing.text(), landing.facts().len()), (None, 0));
        let two = Asks {
            threads: Some(2),
            ..asks
        };
        let two = Admission::of(None, &two, &|| false);
        assert_eq!(two.words(), Some(&*words("cargo build --jobs=2")));
        assert_eq!(two.text().unwrap(), "the command gets 2 thread(s)");
        // One that was late, beside others that it could not see.
        let late = |line: Option<&str>| Admission {
            room: Some(Arc::new(Room {
                alone: Some("a test".into()),
                ..long()
            })),
            settled: true,
            threads: Some((1, line.map(words))),
        };
        let services = |a: &Admission| -> Vec<String> {
            let of = |f: &Fact| match f {
                Fact::Service(s) => s.service.as_str().to_string(),
                other => panic!("{other:?}"),
            };
            a.facts().iter().map(of).collect()
        };
        assert_eq!(
            services(&late(Some("cargo build --jobs=1"))),
            ["room-behind", "room-others"]
        );
        assert_eq!(
            services(&late(None)),
            ["room-behind", "room-others", "room-threads"]
        );
        assert!(late(None).text().unwrap().contains("threads unchanged"));
    }
}
