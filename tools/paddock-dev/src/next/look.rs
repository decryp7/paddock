//! A look at everything, as a program of its own beside the watcher.
//!
//! The watcher starts this same program once more, asks it on its standard input, and reads the answer when it has ended. So one handle ends the
//! look with every git it started, and a crash, a hang and half an answer are one case: there is no usable answer, because of this.
//!
//! When the watcher is killed nobody holds that handle any more. The look then ends its own programs. The guardian of `paddock_proc` can't do
//! that: each git has a process group of its own, and the guardian ends only the group of the look.

use super::folder::runs_now;
use super::watch::{PAUSE, Settings};
use crate::ci_host::phase::Held;
use crate::ci_tool::{Ran, ToolCall};
use crate::overview::read::safe;
use devkit_next::{Fact, Judged, Process, Silence};
use paddock_run::mask::Secrets;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

/// A look that took longer is not used: the machine slept meanwhile, or a program hangs, and nobody knows how old its facts are. In seconds.
pub const LONGEST: i64 = 5 * 60;

/// What the watcher asks.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ask {
    /// The settings that held before: one that can't be used keeps its value.
    pub last: Settings,
    /// When the turn ended.
    pub at: i64,
    /// How many helpers worked then, if that is known.
    pub helpers: Option<usize>,
    /// The watcher: its pid and when it started, in µs.
    pub watcher: (u32, u64),
}

/// The first line of the answer. It is there also when what comes after it hangs.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Known {
    settings: Settings,
    wrong: String,
}

/// The second line.
#[derive(Serialize, Deserialize)]
enum Answer {
    /// It is quiet time, so nobody looked.
    Quiet,
    Judged(Judged),
    Failed(String),
}

/// What came of a look.
#[derive(Debug, Clone)]
pub struct Looked {
    /// The settings now; `None`: it didn't get that far.
    pub settings: Option<Settings>,
    /// What is wrong with them; empty: all are right.
    pub wrong: String,
    /// What stands still, or why there is no usable answer. `None`: nobody looks in the quiet hours.
    pub judged: Result<Option<Judged>, String>,
}

/// Looks, and writes the answer: first the settings, then the facts. `minute` is the time of day.
///
/// # Errors
/// The answer can't be written.
pub fn tell(
    out: &mut dyn Write,
    minute: impl Fn() -> u16,
    settings: impl FnOnce() -> (Settings, String),
    judged: impl FnOnce(Silence) -> Result<Judged, String>,
) -> Result<(), String> {
    let mut line = |json: serde_json::Result<String>| {
        let text = json.map_err(|e| format!("the answer can't be put in words: {e}"))?;
        let written = writeln!(out, "{text}").and_then(|()| out.flush());
        written.map_err(|e| format!("the answer can't be written: {e}"))
    };
    let (settings, wrong) = settings();
    line(serde_json::to_string(&Known { settings, wrong }))?;
    let answer = if settings.quiet.is_some_and(|q| q.holds(minute())) {
        Answer::Quiet
    } else {
        judged(settings.silence).map_or_else(Answer::Failed, Answer::Judged)
    };
    line(serde_json::to_string(&answer))
}

impl Looked {
    fn failed(why: String) -> Looked {
        Looked {
            settings: None,
            wrong: String::new(),
            judged: Err(why),
        }
    }

    /// Reads the answer of a look that has ended. `secrets` are masked in what it said on its error output.
    pub fn of(ran: Result<Ran, String>, secrets: &Secrets) -> Looked {
        let ran = match ran {
            Ok(ran) => ran,
            Err(why) => return Looked::failed(why),
        };
        let text = match &ran.stdout {
            Ok(text) => text.as_str(),
            Err(why) => return Looked::failed(why.clone()),
        };
        let mut lines = text.lines();
        // conformance: dropped-error — half a line; how the look ended says why
        let known = lines.next().and_then(|l| serde_json::from_str::<Known>(l).ok());
        let answer = lines.next().map(serde_json::from_str::<Answer>);
        let judged = match answer {
            _ if !ran.success => {
                // A panic says after its reason how to see more.
                let mut said = ran.stderr.lines().filter(|l| !l.trim().is_empty() && !l.starts_with("note: "));
                let last = said.next_back().map(|l| format!(": {}", safe(secrets, l)));
                Err(format!("it ended with {}{}", ran.how, last.unwrap_or_default()))
            }
            Some(Ok(Answer::Quiet)) => Ok(None),
            Some(Ok(Answer::Judged(judged))) => Ok(Some(judged)),
            Some(Ok(Answer::Failed(why))) => Err(why),
            Some(Err(e)) => Err(format!("its answer can't be read: {e}")),
            None => Err("it ended before its answer was whole".into()),
        };
        let (settings, wrong) = known.map_or((None, String::new()), |k| (Some(k.settings), k.wrong));
        Looked { settings, wrong, judged }
    }
}

/// A look that somebody began. It ends with this value, and every program that it started too.
pub struct UnderWay {
    held: Arc<Held>,
    answer: Receiver<Looked>,
}

impl UnderWay {
    /// Starts `call`, which gets `ask`, beside this program.
    pub fn begin(call: Result<ToolCall, String>, ask: &Ask, env: HashMap<String, String>) -> UnderWay {
        let held = Arc::new(Held::default());
        let (tell, answer) = channel();
        let input = serde_json::to_vec(ask).map_err(|e| format!("the question can't be put in words: {e}"));
        let call = call.and_then(|call| {
            // clock: matter — the facts are only of use while they are new
            let call = call.timeout(Duration::from_secs(LONGEST.unsigned_abs()));
            Ok(call.input(input?).held_by(held.clone()))
        });
        let run = move || {
            let looked = Looked::of(call.and_then(|call| call.run(&env, &mut std::io::sink())), &Secrets::of(&env));
            if tell.send(looked).is_err() {
                // Nobody waits for the answer any more.
            }
        };
        if let Err(e) = std::thread::Builder::new().name("look".into()).spawn(run) {
            // The sender is gone with it, so [`UnderWay::looked`] says that the look broke off.
            eprintln!("the look can't begin: {e}");
        }
        UnderWay { held, answer }
    }

    /// The answer; `None`: the look goes on.
    pub fn looked(&self) -> Option<Looked> {
        match self.answer.try_recv() {
            Ok(looked) => Some(looked),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Looked::failed("it broke off".into())),
        }
    }
}

impl Drop for UnderWay {
    fn drop(&mut self) {
        let left = self.held.end_all(&mut |line| eprintln!("{line}")).left;
        if !left.is_empty() {
            eprintln!("a look was told to end, and {} of its programs still run", left.len());
        }
    }
}

/// Ends this program and what it started when `watcher` is gone.
pub fn end_with(watcher: (u32, u64)) {
    let watcher = Process {
        pid: watcher.0,
        started: watcher.1,
    };
    std::thread::spawn(move || {
        while runs_now(watcher) != Fact::Is(false) {
            std::thread::sleep(PAUSE);
        }
        let me = paddock_proc::ProcessId::of(std::process::id());
        // The other thread goes on and may start the next one, about twenty in all.
        // says-none: a list that can't be read names nobody to end, and nobody is there to hear of it.
        let programs = || me.and_then(paddock_proc::descendants_of).filter(|all| !all.is_empty());
        for all in std::iter::from_fn(programs).take(40) {
            // per-item: each is ended with its own group, by its identity
            for program in all {
                paddock_proc::kill_tree(program);
            }
        }
        std::process::exit(1);
    });
}

#[cfg(test)]
#[path = "look_tests.rs"]
mod tests;
