//! How a step starts: the one place that says whether it waits for room, how many threads its command gets, what is said about both, what
//! its record keeps of it, and that nothing below it waits again. A `run` and a step of a CI job both ask here.

use super::{PASSED_VAR, Room, World, idle_text, is_heavy, with_threads};
use crate::log::Field;
use crate::programs::{AnswerWord, Fact, Service, Work};
use crate::running::RunMark;
use crate::session::Session;
use std::process::Command;
use std::time::Duration;

/// What is known of a step before it starts.
#[derive(Debug, Clone, Copy, Default)]
pub struct Asks<'a> {
    /// Its name in the lines.
    pub name: &'a str,
    /// What its caller says it is for: a compile or test step waits, whatever its command is.
    pub work: Option<Work>,
    /// Its command line; empty for a line of a shell.
    pub words: &'a [String],
    /// The number of threads that its caller asks for.
    pub threads: Option<u32>,
    /// It was told not to wait, or what it belongs to has waited.
    pub settled: bool,
}

/// How a step starts. The default: it asks nobody, and is let go now.
#[derive(Debug, Default)]
pub struct Admission {
    room: Option<Room>,
    settled: bool,
    /// The number of threads, and the command line with it; `None`: the command takes no number.
    threads: Option<(u32, Option<Vec<String>>)>,
}

impl Admission {
    /// Waits for room when this step has to, as a part of the run `h`. Without a run it belongs to work that does not wait.
    pub fn of(h: Option<&Session>, asks: &Asks<'_>, stopped: &dyn Fn() -> bool) -> Admission {
        let waits = h.filter(|h| !asks.settled && !h.cfg.waited);
        let heavy = matches!(asks.work, Some(Work::Compile | Work::Test)) || is_heavy(asks.words);
        let room = waits.filter(|_| heavy).map(|h| look(h, asks.name, stopped));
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
            unthreaded.then_some(("room-threads", AnswerWord::Unchanged)),
        ];
        let all = all.into_iter().flatten();
        all.filter_map(|(service, answer)| Service::waited_for(service, room.waited, answer))
            .map(Fact::Service)
            .collect()
    }
}

/// Waits for room, and says and logs what is missing and who works meanwhile.
fn look(h: &Session, name: &str, stopped: &dyn Fn() -> bool) -> Room {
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
    let world = World {
        load: h.load.as_ref(),
        clock: h.clock.as_ref(),
        turn: &h.turn,
        random: &super::random,
        stopped,
        say: &say,
    };
    let room = super::wait(&world, &h.cfg.wait);
    h.log.info(
        "run.room",
        "looked for room",
        &[
            ("WaitedSeconds", Field::from(room.waited.as_secs_f64())),
            ("Looks", Field::from(room.looks)),
            ("Found", Field::from(h.own(&idle_text(room.idle)))),
            (
                "Missing",
                Field::from(room.why.map(|why| h.own(&why.to_string()))),
            ),
            ("Late", Field::from(room.late.is_some())),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room::Why;
    use std::sync::{Arc, Mutex};

    fn long() -> Room {
        Room {
            // clock: data — what a made-up wait says it took
            waited: Duration::from_secs(600),
            why: Some(Why::Behind),
            late: Some(Why::Behind),
            ..Room::default()
        }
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
        // One that was late.
        let late = |line: Option<&str>| Admission {
            room: Some(long()),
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
            ["room-behind"]
        );
        assert_eq!(services(&late(None)), ["room-behind", "room-threads"]);
        assert!(late(None).text().unwrap().contains("threads unchanged"));
    }
}
