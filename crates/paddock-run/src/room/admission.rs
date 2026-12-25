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
use std::time::{Duration, Instant};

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
#[derive(Debug)]
pub struct Admission {
    room: Option<Arc<Room>>,
    settled: bool,
    /// The number of threads, and the command line with it; `None`: the command takes no number.
    threads: Option<(u32, Option<Vec<String>>)>,
    /// When the wait was over.
    over: Instant,
}

impl Default for Admission {
    /// A step that asks nobody, let go now.
    fn default() -> Admission {
        Admission {
            room: None,
            settled: false,
            threads: None,
            over: Instant::now(),
        }
    }
}

impl Admission {
    /// Waits for room when this step has to, as a part of the run `h`. Without a run it belongs to work that does not wait.
    pub fn of(h: Option<&Session>, asks: &Asks<'_>, stopped: &dyn Fn() -> bool) -> Admission {
        let waits = h.filter(|h| !asks.settled && !h.cfg.waited);
        let heavy = matches!(asks.work, Some(Work::Compile | Work::Test)) || is_heavy(asks.words);
        let room = waits.filter(|_| heavy).and_then(|h| {
            OF_THIS_RUN.wait(asks.key, stopped, |steps| look(h, asks, steps, stopped))
        });
        let late = room.as_ref().is_some_and(|r| r.late.is_some());
        let threads = if late { Some(1) } else { asks.threads };
        Admission {
            settled: waits.is_none() || heavy,
            threads: threads.map(|n| (n, with_threads(asks.words, n))),
            room,
            over: Instant::now(),
        }
    }

    /// How long ago it let the step go: how long the step has run, without its wait.
    pub fn ago(&self) -> Duration {
        self.over.elapsed()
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
    let Some(bytes) = peak.filter(|bytes| *bytes > 0) else {
        return Ok(());
    };
    let (memory, key, now) = (memory(h), key.to_string(), h.now());
    h.on_disk(move || memory.add(&key, bytes, now))
}

fn memory(h: &Session) -> History {
    History::of_memory(&h.cfg.root)
}

/// Waits for room with as much memory free as the neediest of `steps` needs, and says and logs what is missing and who works meanwhile.
/// What they need is asked at each look: another process may have learned it meanwhile.
fn look(h: &Session, asks: &Asks<'_>, steps: &Steps<'_>, stopped: &dyn Fn() -> bool) -> Room {
    let name = asks.name;
    let memory = memory(h);
    let told = std::cell::Cell::new(false);
    let need_of = |step: &Option<String>| {
        let known = step.as_ref().and_then(|key| {
            memory.highest(key).unwrap_or_else(|why| {
                // Asked at each look, and said once.
                if !told.replace(true) {
                    h.log.warn(
                        "run.room",
                        "what a step needs of the memory is not measured: the usual is taken",
                        &[("Error", Field::from(h.own(&why.to_string())))],
                    );
                }
                None
            })
        });
        known.map_or(h.cfg.wait.memory_mb, |bytes| bytes.div_ceil(1 << 20))
    };
    let need = || steps.now().iter().map(need_of).max().unwrap_or_default();
    let say = |missing: &str| {
        let who = match RunMark::running(&h.cfg.root) {
            Ok(who) if who.is_empty() => "no step of this folder".into(),
            Ok(who) => who.join(", "),
            Err(why) => {
                format!("not measured, the list of the running steps cannot be read: {why}")
            }
        };
        let line = format!("{name} {missing}. Running now: {who}");
        (h.say)(&line);
        h.log.info("run.room", h.own(&line), &[]);
    };
    let mut room = super::Ask {
        root: &h.cfg.root,
        limits: h.cfg.wait,
        need: &need,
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
    /// The steps that wait together, by the name under which the memory they need is known.
    steps: Vec<Option<String>>,
}

/// Those who wait together. Only their names: a number read when one came would be old when the wait ends.
pub(super) struct Steps<'a>(&'a Once);

impl Steps<'_> {
    /// Who waits by now.
    pub(super) fn now(&self) -> Vec<Option<String>> {
        self.0.state().steps.clone()
    }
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
                steps: Vec::new(),
            }),
            over: Condvar::new(),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits with `wait`, which asks who waits by then, or with the one who waits already. `None`: that is over. One that
    /// is `stopped` meanwhile waits no longer; when it is the one who looked, the next one looks.
    pub(super) fn wait(
        &self,
        step: Option<&str>,
        stopped: &dyn Fn() -> bool,
        wait: impl FnOnce(&Steps<'_>) -> Room,
    ) -> Option<Arc<Room>> {
        let mut state = self.state();
        if matches!(state.phase, Phase::Over(_)) {
            return None;
        }
        let step = step.map(String::from);
        if !state.steps.contains(&step) {
            state.steps.push(step);
        }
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
        let room = Arc::new(wait(&Steps(self)));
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
        let first = once.wait(None, &|| false, |_| long());
        assert!(
            first.is_some_and(|r| r.late.is_some()),
            "the control: the step that waited is told"
        );
        assert!(once.wait(None, &|| false, |_| long()).is_none());
    }

    /// Two steps of one process: the second one's need counts for the look of the first, and its own stop ends its wait at once.
    #[test]
    fn who_joins_a_wait_brings_its_need_and_keeps_its_own_stop() {
        let once = &Once::new();
        let (begun, has_begun) = channel();
        let (go, may_go) = channel::<()>();
        std::thread::scope(|s| {
            let first = s.spawn(move || {
                once.wait(Some("a"), &|| false, |steps| {
                    let before = steps.now();
                    begun.send(()).unwrap();
                    may_go.recv().unwrap();
                    let named = |s: &str| Some(s.to_string());
                    assert_eq!(before, [named("a")]);
                    assert_eq!(steps.now(), [named("a"), named("b")]);
                    long()
                })
            });
            has_begun.recv().unwrap();
            let looks = |_: &Steps<'_>| -> Room { panic!("the first one looks") };
            let stopped = once.wait(Some("b"), &|| true, looks).unwrap();
            assert!(stopped.late.is_none(), "it has nothing of a wait it left");
            let second = s.spawn(move || once.wait(Some("a"), &|| false, looks));
            go.send(()).unwrap();
            assert!(first.join().unwrap().unwrap().late.is_some());
            // It waited with the first, or came when that was over.
            let second = second.join().unwrap();
            assert!(second.is_none_or(|r| r.late.is_some()));
        });
    }

    /// What a step needs is asked at each look: another process, that ran it meanwhile, has just learned that it needs more than is free.
    #[test]
    fn the_memory_a_step_needs_is_not_older_than_the_look() {
        let dir = tempfile::tempdir().unwrap();
        let (mut cfg, _) = crate::config::Config::from_env(&|_| None, &crate::places::Host::none());
        cfg.root = dir.path().to_path_buf();
        cfg.wait.longest = Duration::from_secs(60);
        let clock = Arc::new(crate::clock::FakeClock::at_secs(1_800_000_000));
        let load = Arc::new(crate::machine::FakeLoad::new(1.0));
        load.set_idle(Some(0.0));
        let (root, calm) = (cfg.root.clone(), Arc::clone(&load));
        let learned = move |_: &str| {
            History::of_memory(&root).add("k", 1 << 40, 1).unwrap();
            calm.set_idle(Some(90.0));
        };
        let log = crate::log::Logger::new("r-1".into(), 1, clock.clone(), None, false)
            .waiting(paddock_testkit::HANG_GUARD);
        let h = Session::new(cfg, clock, load, Arc::new(log), Arc::new(learned));
        let asks = Asks {
            key: Some("k"),
            ..Asks::default()
        };
        let room = Once::new().wait(asks.key, &|| false, |steps| {
            look(&h, &asks, steps, &|| false)
        });
        assert_eq!(room.unwrap().late, Some(Why::Memory(64 * 1024)));
    }

    /// What a step needs of the memory stands in a file. One that cannot be read is no step without a history, and is said once.
    #[test]
    fn a_need_of_memory_that_cannot_be_read_is_said_once() {
        let dir = tempfile::tempdir().unwrap();
        let (mut cfg, _) = crate::config::Config::from_env(&|_| None, &crate::places::Host::none());
        cfg.root = dir.path().to_path_buf();
        let clock = Arc::new(crate::clock::FakeClock::at_secs(1_800_000_000));
        let load = Arc::new(crate::machine::FakeLoad::new(1.0));
        let log = crate::log::Logger::new("r-1".into(), 1, clock.clone(), None, false);
        let h = Session::new(cfg, clock, load, Arc::new(log), Arc::new(|_: &str| {}));
        let asks = Asks {
            key: Some("k"),
            ..Asks::default()
        };
        let said = || {
            Once::new().wait(asks.key, &|| false, |steps| {
                look(&h, &asks, steps, &|| false)
            });
            let lines = h.log.lines();
            let of = |l: &&String| l.contains("needs of the memory is not measured");
            lines.iter().filter(of).count()
        };
        assert_eq!(said(), 0, "no file is no history");
        std::fs::create_dir(dir.path().join(crate::history::MEMORY_FILE)).unwrap();
        assert_eq!(said(), 1);
    }

    /// Who waits is told who works. A list that cannot be read is not "nobody".
    #[test]
    fn a_step_that_waits_is_not_told_that_nobody_works_when_nobody_could_look() {
        let dir = tempfile::tempdir().unwrap();
        let (mut cfg, _) = crate::config::Config::from_env(&|_| None, &crate::places::Host::none());
        cfg.root = dir.path().to_path_buf();
        cfg.wait.longest = Duration::from_secs(60);
        let clock = Arc::new(crate::clock::FakeClock::at_secs(1_800_000_000));
        let load = Arc::new(crate::machine::FakeLoad::new(1.0));
        load.set_idle(Some(0.0));
        let log = crate::log::Logger::new("r-1".into(), 1, clock.clone(), None, false);
        let said = Arc::new(Mutex::new(Vec::new()));
        let heard = Arc::clone(&said);
        let say = move |line: &str| heard.lock().unwrap().push(line.to_string());
        let h = Session::new(cfg, clock, load, Arc::new(log), Arc::new(say));
        let words = ["cargo", "build"].map(String::from);
        let asks = Asks {
            words: &words,
            ..Asks::default()
        };
        // It is let go once it was told who works.
        let wait = || {
            said.lock().unwrap().clear();
            let all = || said.lock().unwrap().join("\n");
            Admission::of(Some(&h), &asks, &|| all().contains("Running now"));
            all()
        };
        let nobody = wait();
        assert!(
            nobody.contains("Running now: no step of this folder"),
            "{nobody}"
        );
        std::fs::write(dir.path().join("running"), "").unwrap();
        let all = wait();
        assert!(all.contains("Running now: not measured, the list"), "{all}");
    }

    /// The time of a step begins when its wait is over: a wait of 10 minutes is none of the 3 seconds that a command ran.
    #[test]
    fn a_step_begins_after_its_wait() {
        let dir = tempfile::tempdir().unwrap();
        let (mut cfg, _) = crate::config::Config::from_env(&|_| None, &crate::places::Host::none());
        cfg.root = dir.path().to_path_buf();
        let clock = Arc::new(crate::clock::FakeClock::at_secs(1_800_000_000));
        let load = Arc::new(crate::machine::FakeLoad::new(1.0));
        load.set_idle(Some(0.0));
        let log = crate::log::Logger::new("r-1".into(), 1, clock.clone(), None, false)
            .waiting(paddock_testkit::HANG_GUARD);
        let h = Session::new(cfg, clock, load, Arc::new(log), Arc::new(|_: &str| {}));
        let words = ["cargo", "build"].map(String::from);
        let asks = Asks {
            words: &words,
            ..Asks::default()
        };
        // It waits, and is let go by its stop at the third question.
        let asked = Mutex::new(Vec::new());
        let stopped = || {
            let mut asked = asked.lock().unwrap();
            asked.push(Instant::now());
            asked.len() > 2
        };
        let step = Admission::of(Some(&h), &asks, &stopped);
        assert!(step.has_looked(), "the control: it waited");
        assert!(step.over >= *asked.lock().unwrap().last().unwrap());
    }

    /// One that is stopped, or fails, leaves the look to the next.
    #[test]
    fn a_look_without_an_answer_is_taken_over() {
        let once = Once::new();
        let stop = AtomicBool::new(false);
        let left = once.wait(None, &|| stop.load(Ordering::SeqCst), |_| {
            stop.store(true, Ordering::SeqCst);
            Room::default()
        });
        assert!(left.is_some());
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            once.wait(None, &|| false, |_| panic!("the test's own panic"))
        }));
        assert!(failed.is_err());
        assert!(
            once.wait(None, &|| false, |_| long())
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
            over: Instant::now(),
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
