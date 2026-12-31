//! The system's programs that Dyno runs at the moment, so that none stays behind when Dyno's agent stops. A program that only reads is
//! ended: nobody hears its answer any more, and its time limit would be gone with Dyno. One that changes something is let finish, and the
//! stop waits for it, up to a limit.
//!
//! This is the ordered stop. When Dyno itself is killed, only the time limit of the program or its own end stops it on every system
//! (ADR 0119 has the plan for that case).

use dyno_core::ports::PlatformError;
use paddock_proc::ProcessId;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// What a stop of Dyno does with a program that runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AtStop {
    /// It only reads: it is ended.
    #[default]
    Ended,
    /// It changes something: it is let finish.
    Finishes,
    /// It puts something back that Dyno has begun, such as a disk image that it opened: it is let finish, and it may still start while
    /// the stop waits for the work that it belongs to ([`whole_work`]).
    CleansUp,
}

/// One program that runs.
struct Runs {
    ticket: u64,
    program: String,
    at_stop: AtStop,
    /// `None` until it has started, or when the system doesn't say who it is.
    id: Option<ProcessId>,
}

#[derive(Default)]
struct State {
    /// How many agents of this process may start programs (tests start more than one).
    agents: usize,
    /// The last agent has stopped: nothing starts any more.
    closed: bool,
    next: u64,
    runs: Vec<Runs>,
}

/// The programs that run, and whether more may start.
pub(crate) struct RunningTools {
    state: Mutex<State>,
    ended: Condvar,
}

/// The ones of this process.
pub(crate) static TOOLS: RunningTools = RunningTools::new();

impl RunningTools {
    pub(crate) const fn new() -> RunningTools {
        RunningTools {
            state: Mutex::new(State {
                agents: 0,
                closed: false,
                next: 0,
                runs: Vec::new(),
            }),
            ended: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Before `program` is started. Held until it has ended.
    ///
    /// # Errors
    /// Dyno is stopping.
    pub(crate) fn enter(&self, program: &str, at_stop: AtStop) -> Result<Entry<'_>, PlatformError> {
        let mut state = self.lock();
        if state.closed && at_stop != AtStop::CleansUp {
            return Err(stopping(program));
        }
        state.next += 1;
        let ticket = state.next;
        state.runs.push(Runs {
            ticket,
            program: program.into(),
            at_stop,
            id: None,
        });
        Ok(Entry { tools: self, ticket })
    }

    /// An agent begins.
    pub(crate) fn begin(&self) {
        let mut state = self.lock();
        state.agents += 1;
        state.closed = false;
    }

    /// An agent has stopped. After the last one nothing starts any more, and the programs that only read are ended.
    pub(crate) fn end(&self) {
        let mut state = self.lock();
        state.agents = state.agents.saturating_sub(1);
        if state.agents == 0 {
            state.closed = true;
            let readers = readers(&state);
            drop(state);
            if !dyno_core::red::red("not-ended") {
                end_all(readers);
            }
        }
    }

    /// Waits until nothing runs, for `longest` at most. The names of what still runs then; none when an agent still works.
    pub(crate) fn wait(&self, longest: Duration) -> Vec<String> {
        let until = Instant::now() + longest;
        let mut state = self.lock();
        while state.closed && !state.runs.is_empty() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return state.runs.iter().map(|run| run.program.clone()).collect();
            }
            state = self.ended.wait_timeout(state, left).unwrap_or_else(PoisonError::into_inner).0;
        }
        Vec::new()
    }
}

/// The programs that only read, as far as they are known by their identity.
fn readers(state: &State) -> Vec<(String, ProcessId)> {
    let readers = state.runs.iter().filter(|run| run.at_stop == AtStop::Ended);
    readers.filter_map(|run| Some((run.program.clone(), run.id?))).collect()
}

fn end_all(readers: Vec<(String, ProcessId)>) {
    for (program, id) in readers {
        log::info!(Program = program.as_str(), Pid = id.pid(); "Dyno stops, so it ends a program that was reading for it");
        paddock_proc::kill_tree(id);
    }
}

fn stopping(program: &str) -> PlatformError {
    PlatformError::Failed(format!("Dyno is stopping, so the system's program “{program}” gave no answer."))
}

/// A program between its start and its end.
pub(crate) struct Entry<'a> {
    tools: &'a RunningTools,
    ticket: u64,
}

impl Entry<'_> {
    /// It has started. A stop that came in between ends it here.
    pub(crate) fn started(&self, id: Option<ProcessId>) {
        let mut state = self.tools.lock();
        let closed = state.closed;
        let Some(run) = state.runs.iter_mut().find(|run| run.ticket == self.ticket) else {
            return;
        };
        run.id = id;
        let ends = closed && run.at_stop == AtStop::Ended;
        drop(state);
        if let (true, Some(id)) = (ends, id) {
            paddock_proc::kill_tree(id);
        }
    }

    /// It has ended. A program that the stop ended gave no answer, whatever its exit code says.
    ///
    /// # Errors
    /// Dyno has stopped meanwhile, and the program only read.
    pub(crate) fn answered(&self) -> Result<(), PlatformError> {
        let state = self.tools.lock();
        match state.runs.iter().find(|run| run.ticket == self.ticket) {
            Some(run) if state.closed && run.at_stop == AtStop::Ended => Err(stopping(&run.program)),
            _ => Ok(()),
        }
    }
}

impl Drop for Entry<'_> {
    fn drop(&mut self) {
        self.tools.lock().runs.retain(|run| run.ticket != self.ticket);
        self.tools.ended.notify_all();
    }
}

/// An agent holds this while it works. Dropped without [`MayRunTools::end`] (a start that failed) it doesn't wait.
pub struct MayRunTools(());

impl MayRunTools {
    /// From now on programs may start.
    #[must_use]
    pub fn begin() -> MayRunTools {
        TOOLS.begin();
        MayRunTools(())
    }

    /// The agent has stopped: ends the programs that only read, and waits for the others for `longest` at most. The names of what
    /// still runs then.
    #[must_use]
    pub fn end(self, longest: Duration) -> Vec<String> {
        drop(self);
        TOOLS.wait(longest)
    }
}

impl Drop for MayRunTools {
    fn drop(&mut self) {
        TOOLS.end();
    }
}

/// Work of several programs that has to be put in order at its end, also when Dyno stops in the middle: the stop waits for all of it, not
/// only for the program that happens to run. Held until the work is done.
pub struct WholeWork(#[expect(dead_code, reason = "held for its end")] Entry<'static>);

/// Begins `what`, in words for the log.
///
/// # Errors
/// Dyno is stopping.
pub fn whole_work(what: &str) -> Result<WholeWork, PlatformError> {
    TOOLS.enter(what, AtStop::Finishes).map(WholeWork)
}

/// The process ends at once, without an ordered stop: ends the programs that only read and waits for nothing.
pub fn end_readers_now() {
    // Not `lock`: whoever holds it may be what hangs.
    let known = TOOLS.state.try_lock().map(|state| readers(&state));
    match known {
        Ok(readers) => end_all(readers),
        Err(_) => log::warn!("Dyno ends at once; which programs of the system were running for it is not known"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command};

    /// A program of this test that runs for 10 minutes when nobody ends it.
    fn sleeper() -> (Child, ProcessId) {
        let mut cmd: Command = if cfg!(windows) {
            let mut c = crate::process::command("ping");
            c.args(["-n", "601", "127.0.0.1"]);
            c
        } else {
            let mut c = crate::process::command("sleep");
            c.arg("600");
            c
        };
        let child = cmd.stdout(std::process::Stdio::null()).spawn().unwrap();
        let id = ProcessId::of(child.id()).unwrap();
        (child, id)
    }

    #[test]
    fn a_stop_ends_what_reads_and_lets_the_rest_finish() {
        let tools = RunningTools::new();
        tools.begin();
        let (mut reads, reader) = sleeper();
        let (mut changes, changer) = sleeper();
        let read = tools.enter("reads", AtStop::Ended).unwrap();
        read.started(Some(reader));
        let change = tools.enter("changes", AtStop::Finishes).unwrap();
        change.started(Some(changer));
        assert!(read.answered().is_ok());

        tools.end();
        assert!(!reads.wait().unwrap().success(), "it was ended");
        assert!(changes.try_wait().unwrap().is_none(), "what changes something runs on");
        assert!(read.answered().unwrap_err().to_string().contains("Dyno is stopping"));
        assert!(change.answered().is_ok());
        drop(read);
        assert_eq!(tools.wait(Duration::ZERO), ["changes"], "and it is named when it takes too long");
        assert!(tools.enter("later", AtStop::Ended).is_err(), "nothing starts after the stop");

        paddock_proc::kill_tree(changer);
        changes.wait().unwrap();
        std::thread::scope(|s| {
            let waits = s.spawn(|| tools.wait(paddock_testkit::HANG_GUARD));
            drop(change);
            assert!(waits.join().unwrap().is_empty(), "the end of the last one ends the wait");
        });
        tools.begin();
        assert!(
            tools.enter("later", AtStop::Ended).is_ok(),
            "the next agent may start programs again"
        );
    }

    /// The stop comes between the look whether Dyno still works and the start of the program.
    #[test]
    fn a_program_that_starts_during_the_stop_is_ended_too() {
        let tools = RunningTools::new();
        tools.begin();
        let read = tools.enter("reads", AtStop::Ended).unwrap();
        tools.end();
        let (mut reads, reader) = sleeper();
        read.started(Some(reader));
        assert!(!reads.wait().unwrap().success());
    }

    #[test]
    fn the_stop_of_one_agent_ends_nothing_of_another() {
        let tools = RunningTools::new();
        tools.begin();
        tools.begin();
        let (mut reads, reader) = sleeper();
        let read = tools.enter("reads", AtStop::Ended).unwrap();
        read.started(Some(reader));
        tools.end();
        assert!(
            tools.wait(paddock_testkit::HANG_GUARD).is_empty(),
            "nobody waits for the other agent's programs"
        );
        assert!(reads.try_wait().unwrap().is_none() && read.answered().is_ok());
        tools.end();
        assert!(!reads.wait().unwrap().success());
    }
}
