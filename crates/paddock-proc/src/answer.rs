//! Waiting for a child that was just started to answer (ADR 0031: patience, not wall clocks). The one function [`wait_answer`] returns
//! when the child writes its first line, when it ends, or when the start judge ([`StartJudge`]) calls it stuck; elapsed time alone
//! never fails it, so a loaded machine only makes it slower (decision 852; run 11655: a 30 s limit called a slow slot holder dead).
//! A child that is a start is judged here; a program that is already running belongs to the hang watch instead.
//!
//! The judge is fed by an [`AnswerProbe`]: the real child ([`ChildAnswer`]) or a test's own, with a [`Pace`] that has no clock.

use crate::instance::ThreadPace;
use crate::{
    ExitInfo, Liveness, Pace, Patience, ProcessId, StartProbe, StartState, StartWatch, Watched,
    tree_cpu_time,
};
use std::io::{BufRead, BufReader};
use std::process::Child;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

/// Why a child that did not end and did not answer is not waited for any longer, or why its answer cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unanswered {
    /// What was started ("The slot holder").
    pub what: String,
    /// The judge's sentence (spinning, doing nothing, or not observable) with the next step, or the error of the read.
    pub why: String,
    /// The last sign of life the probe saw.
    pub last_sign: String,
}

impl std::fmt::Display for Unanswered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} gave no answer that can be used: {} Last sign of life: {}.",
            self.what, self.why, self.last_sign
        )
    }
}

impl std::error::Error for Unanswered {}

/// What the wait reads from the child it waits for.
pub trait AnswerProbe: StartProbe {
    /// The line the child wrote (empty when it ended without one), once it is known, or why it cannot be read.
    fn take_line(&mut self) -> Option<std::io::Result<String>>;
    /// The last sign of life seen, in words, for the error.
    fn last_sign(&self) -> String {
        "none seen".to_string()
    }
}

/// The real child: its handle, and the thread that reads its one line.
pub struct ChildAnswer<'a> {
    child: &'a mut Child,
    lines: Receiver<std::io::Result<String>>,
    line: Option<std::io::Result<String>>,
    id: Option<ProcessId>,
    cpu: Option<Duration>,
}

impl<'a> ChildAnswer<'a> {
    /// A probe over `child`, whose output is taken; `None` when it has no piped output to read.
    pub fn start(child: &'a mut Child) -> Option<ChildAnswer<'a>> {
        let out = child.stdout.take()?;
        let (tx, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let read = BufReader::new(out).read_line(&mut line);
            // Whoever started the child has stopped waiting for its line.
            paddock_env::nobody_waits(tx.send(read.map(|_| line)));
        });
        let id = ProcessId::of(child.id());
        Some(ChildAnswer {
            child,
            lines,
            line: None,
            id,
            cpu: None,
        })
    }
}

/// The reader stopped without a word: no line can come any more.
fn reader_ended() -> std::io::Error {
    std::io::Error::other("its reader ended")
}

impl StartProbe for ChildAnswer<'_> {
    fn liveness(&mut self) -> Liveness {
        match self.child.try_wait() {
            Ok(None) => Liveness::Running,
            Ok(Some(status)) => {
                // It ended: its pipe is closed, so the reader ends at once. What it wrote before ending is still read, never taken
                // for "ended without a line" because the reader had not passed it on yet.
                if self.line.is_none() {
                    self.line = Some(self.lines.recv().unwrap_or_else(|_| Err(reader_ended())));
                }
                Liveness::Exited(ExitInfo {
                    status: status.code(),
                    stderr_tail: None,
                })
            }
            // conformance: dropped-error — the wait status cannot be read, so the end is not seen: the judge's own bounds decide
            Err(_) => Liveness::Running,
        }
    }
    fn pid(&self) -> Option<ProcessId> {
        self.id
    }
    fn ready(&mut self) -> bool {
        if self.line.is_none() {
            self.line = match self.lines.try_recv() {
                Ok(line) => Some(line),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(reader_ended())),
            };
        }
        self.line.is_some()
    }
    fn cpu_time(&mut self) -> Option<Duration> {
        let cpu = self.id.and_then(tree_cpu_time);
        if cpu.is_some() {
            self.cpu = cpu;
        }
        cpu
    }
}

impl AnswerProbe for ChildAnswer<'_> {
    fn take_line(&mut self) -> Option<std::io::Result<String>> {
        self.line.take()
    }
    fn last_sign(&self) -> String {
        self.cpu.map_or_else(
            || "its CPU time could not be read".to_string(),
            |c| format!("{} ms of CPU time used", c.as_millis()),
        )
    }
}

/// The child's first line (empty when it ended without one); `Err` when it is stuck or its line cannot be read. The child is
/// not stopped here: the caller ends it.
pub fn wait_answer(child: &mut Child, what: &str) -> Result<String, Unanswered> {
    match ChildAnswer::start(child) {
        Some(probe) => wait_answer_with(probe, what, Patience::default(), ThreadPace),
        None => Err(Unanswered {
            what: what.to_string(),
            why: "It has no output to read.".to_string(),
            last_sign: "none seen".to_string(),
        }),
    }
}

/// [`wait_answer`] over any probe, with the patience and pace given (a test's own, with no clock).
pub fn wait_answer_with<P: AnswerProbe, C: Pace>(
    probe: P,
    what: &str,
    patience: Patience,
    pace: C,
) -> Result<String, Unanswered> {
    let mut watch = StartWatch::new(patience, what, probe, pace);
    let stuck = loop {
        match watch.wait() {
            // A note ("still starting") or a pause is not an end: the wait goes on.
            Watched::State(StartState::Stalled(report)) if !report.cause.is_stuck() => {}
            Watched::State(StartState::Stalled(report)) => break Some(report.message),
            Watched::State(_) => break None,
            Watched::Cancelled => break Some("The wait was cancelled.".to_string()),
        }
    };
    let mut probe = watch.into_probe();
    let why = match stuck {
        Some(why) => format!("{why} It was stopped; run it by hand to see why."),
        None => match probe.take_line().unwrap_or_else(|| Ok(String::new())) {
            Ok(line) => return Ok(line),
            Err(e) => format!("Its answer cannot be read: {e}."),
        },
    };
    Err(Unanswered {
        what: what.to_string(),
        why,
        last_sign: probe.last_sign(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reader of the line failed. Without a word the child would be waited for as one that may still answer.
    #[test]
    fn a_reader_that_stopped_is_an_answer_with_its_reason() {
        let mut child = crate::testchild::child(crate::testchild::Mode::Sleep)
            .spawn()
            .unwrap();
        let (say, lines) = std::sync::mpsc::channel();
        let mut asked = ChildAnswer {
            child: &mut child,
            lines,
            line: None,
            id: None,
            cpu: None,
        };
        let before = asked.ready();
        drop(say);
        let answer = (asked.ready(), asked.take_line());
        // Ended before the first question that can fail.
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!before, "the reader is still at it");
        let (true, Some(Err(why))) = answer else {
            panic!("{answer:?}")
        };
        assert_eq!(why.to_string(), "its reader ended");
    }

    /// A child as the judge sees it: tick by tick, with no clock. `line_at`: the tick its line is there; `ends_at`: the tick it ends;
    /// `cpu_grows`: it uses CPU every tick.
    struct Fake {
        tick: u32,
        line_at: Option<u32>,
        ends_at: Option<u32>,
        cpu_grows: bool,
        line: String,
        taken: Option<String>,
    }

    impl Fake {
        fn new(line_at: Option<u32>, ends_at: Option<u32>, cpu_grows: bool, line: &str) -> Fake {
            Fake {
                tick: 0,
                line_at,
                ends_at,
                cpu_grows,
                line: line.to_string(),
                taken: None,
            }
        }
    }

    impl StartProbe for Fake {
        fn liveness(&mut self) -> Liveness {
            if self.ends_at.is_some_and(|t| self.tick >= t) {
                self.taken = Some(if self.line_at.is_some() {
                    self.line.clone()
                } else {
                    String::new()
                });
                return Liveness::Exited(ExitInfo {
                    status: Some(0),
                    stderr_tail: None,
                });
            }
            Liveness::Running
        }
        fn ready(&mut self) -> bool {
            self.tick += 1;
            if self.line_at.is_some_and(|t| self.tick >= t) {
                self.taken = Some(self.line.clone());
            }
            self.taken.is_some()
        }
        fn cpu_time(&mut self) -> Option<Duration> {
            Some(Duration::from_millis(if self.cpu_grows {
                u64::from(self.tick)
            } else {
                1
            }))
        }
    }

    impl AnswerProbe for Fake {
        fn take_line(&mut self) -> Option<std::io::Result<String>> {
            self.taken.take().map(Ok)
        }
        fn last_sign(&self) -> String {
            format!("tick {}", self.tick)
        }
    }

    struct Ticks;

    impl Pace for Ticks {
        fn wait(&mut self, _: Duration) -> bool {
            true
        }
    }

    /// Patience counted in ticks of one second: a stall is `idle` ticks without CPU, whatever the wall clock says.
    fn patience() -> Patience {
        Patience {
            spin: Duration::from_secs(100_000),
            idle: Duration::from_secs(5),
            hang_guard: Duration::from_secs(8),
            note_after: 0,
            tick: Duration::from_secs(1),
            cpu_every: 1,
        }
    }

    fn wait(f: Fake) -> Result<String, Unanswered> {
        wait_answer_with(f, "The child", patience(), Ticks)
    }

    /// Decision 852: a child that starts slowly is waited for. Run 11655 gave the slot holder 30 s on a loaded runner and called it dead;
    /// here it takes 5000 ticks, far more than any wall limit would have given, and it is still answered.
    #[test]
    fn a_child_that_starts_slowly_is_waited_for_as_long_as_it_works() {
        assert_eq!(
            wait(Fake::new(Some(5000), None, true, "s1 tok\n")).unwrap(),
            "s1 tok\n"
        );
    }

    #[test]
    fn a_child_that_ends_is_answered_at_once_with_what_it_wrote_or_nothing() {
        assert_eq!(wait(Fake::new(None, Some(3), false, "")).unwrap(), "");
        assert_eq!(
            wait(Fake::new(Some(2), Some(3), false, "none\n")).unwrap(),
            "none\n"
        );
    }

    /// An answer that is no text is not an empty one: the child gave an answer, and why it cannot be read is said.
    #[cfg(unix)]
    #[test]
    fn an_answer_that_cannot_be_read_is_not_an_empty_one() {
        let said = |script: &str| {
            let mut cmd = crate::command("sh");
            cmd.args(["-c", script])
                .stdout(std::process::Stdio::piped());
            let mut child = cmd.spawn().unwrap();
            let answer = wait_answer(&mut child, "The child");
            child.wait().unwrap();
            answer
        };
        assert_eq!(said("echo s1").unwrap(), "s1\n");
        let text = said(r"printf '\377\n'").unwrap_err().to_string();
        assert!(
            text.contains("cannot be read: stream did not contain valid UTF-8")
                && !text.contains("It was stopped"),
            "{text}"
        );
    }

    #[test]
    fn a_child_that_does_nothing_is_called_stuck_and_the_error_names_it_and_its_last_sign() {
        let e = wait(Fake::new(None, None, false, "")).unwrap_err();
        let text = e.to_string();
        assert!(e.why.contains("nothing for"), "{text}");
        assert!(
            text.contains("The child")
                && text.contains("Last sign of life: tick")
                && text.contains("It was stopped; run it by hand"),
            "{text}"
        );
    }
}
