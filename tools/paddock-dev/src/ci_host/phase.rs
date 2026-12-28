//! A phase of a host step that ends when nothing moves any more: runs a closure, logs `<step>: <label> ...` before and
//! `<step>: <label>: done|failed (exit 1) in N s` after, and tells a caller that a phase did not get on. The caller decides what that
//! means: a hard step ends in one `::error::` line, a soft one (a step that must never fail its job) warns and falls back.
//!
//! A slow machine makes a phase slower, never red. While a program of it runs, that program's own guard judges it
//! ([`ToolCall::stall`](crate::ci_tool::ToolCall::stall)); between programs the phase is alive as long as this process works ([`Quiet`]).
//!
//! A phase that doesn't get on is left behind: its thread is not killable. A program (git) it holds is told to the phase's [`Held`] and is
//! ended with the phase when it is abandoned. A file-system call that hangs is abandoned and the process ends with the step.

use super::Step;
use crate::fan_out::held;
use paddock_env::{There, there};
use paddock_proc::gone::{self, ThisMachine, wait_gone_on};
use paddock_proc::{Leftover, OsSource, Presence, ProcessId, ProcessSource, Progress, STALL};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// The programs a phase runs, which its caller may have to give up on: a captured [`ToolCall`](crate::ci_tool::ToolCall)
/// (`held_by`) tells the set who it started, and [`Held::end_all`] ends them all by identity and closes the set, so a program that
/// starts after that is ended at its start. A phase's thread cannot be killed, so a phase that hit its bound is abandoned; the
/// bounded functions below end the set of an abandoned phase before they return, because the thread's own timeout may be late
/// (ending a tree takes time on a loaded machine) and a step that ends with a program still running leaves it behind.
#[derive(Debug, Default)]
pub struct Held {
    state: Mutex<HeldState>,
    /// How many programs run now.
    running: AtomicUsize,
    /// A program was ended, because it did not get on.
    hung: AtomicBool,
}

/// A program of the phase runs as long as this lives.
pub(crate) struct Runs<'a>(&'a Held);

impl Drop for Runs<'_> {
    fn drop(&mut self) {
        self.0.running.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Debug, Default)]
struct HeldState {
    closed: bool,
    running: Vec<ProcessId>,
    /// Programs whose start time could not be read: they have no identity, so nothing can end them safely (rule 53).
    unidentified: usize,
}

/// What [`Held::end_all`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct EndedAll {
    /// How many programs (with the ones below them) it ended.
    pub ended: usize,
    /// How long that took.
    pub took: Duration,
    /// Not seen to have ended when the wait for them was given up ([`STALL`]), and what the last look at each said.
    pub left: Vec<(ProcessId, Presence)>,
    /// Programs it could not identify and so did not end.
    pub unidentified: usize,
    /// Why it is not known who else belonged to them: such a program was perhaps never told to end.
    pub unread: Vec<String>,
}

/// What the end of one program and those below it answers.
struct Told {
    /// Who was told to end.
    programs: Vec<ProcessId>,
    /// Who still ran a moment later.
    left: Leftover,
    /// See [`EndedAll::unread`].
    unread: Option<String>,
}

/// What [`Held::end_all`] asks of the machine. The tests have one with a clock of its own and no real program.
trait Machine: gone::Machine {
    /// Ends the program and those below it.
    fn end(&self, id: ProcessId) -> Told;
}

impl Machine for ThisMachine {
    fn end(&self, id: ProcessId) -> Told {
        let tree = paddock_proc::kill_tree(id);
        Told {
            programs: tree.programs.iter().map(|(id, _)| *id).collect(),
            unread: tree.unread().map(str::to_string),
            left: tree.left(),
        }
    }
}

impl Held {
    /// A program of the phase runs from now on, and its own guard judges it.
    pub(crate) fn runs(&self) -> Runs<'_> {
        self.running.fetch_add(1, Ordering::SeqCst);
        Runs(self)
    }

    /// A program's own guard ended it: the phase did not get on, whatever it makes of that.
    pub(crate) fn note_hung(&self) {
        self.hung.store(true, Ordering::SeqCst);
    }

    /// A program started: `id` is its identity, `None` when its start time could not be read.
    pub(crate) fn note(&self, id: Option<ProcessId>) {
        let ended_at_once = {
            let mut s = held(&self.state);
            match id {
                Some(id) if !s.closed => s.running.push(id),
                Some(_) => {}
                None => s.unidentified += 1,
            }
            s.closed
        };
        if let (true, Some(id)) = (ended_at_once, id) {
            // `kill_tree` itself writes the warning about what it did not see end.
            drop(paddock_proc::kill_tree(id));
        }
    }

    /// Whether the phase was given up, so a program of it did not end by itself.
    pub(crate) fn given_up(&self) -> bool {
        held(&self.state).closed
    }

    /// Ends every program noted so far and every one noted later; returns once they are gone, however long the machine takes for it. Those
    /// that were not seen to end are in [`EndedAll::left`]. `say` hears whom it waits for when that takes longer.
    pub fn end_all(&self, say: &mut dyn FnMut(&str)) -> EndedAll {
        self.end_all_on(&ThisMachine::now(), say)
    }

    /// [`Held::end_all`] on this machine or a test's.
    fn end_all_on(&self, on: &impl Machine, say: &mut dyn FnMut(&str)) -> EndedAll {
        let began = on.now();
        let (running, unidentified) = {
            let mut s = held(&self.state);
            s.closed = true;
            (std::mem::take(&mut s.running), s.unidentified)
        };
        // Only a program still running is looked at: reading the process table to end a tree costs about a second on a loaded machine
        // (measured, lessons.md), and most programs of a phase have ended by the time it is abandoned. `kill_tree` reads the tree and
        // answers every process it ended, so the table is read once per running program.
        let (mut told, mut unread) = (Vec::new(), Vec::new());
        // per-item: the programs of one abandoned phase that still run; each is looked at right before its end, which may have come with the
        // end of the one before
        for id in running.into_iter().filter(|id| on.look(&[*id]) != [Presence::Gone]) {
            let end = on.end(id);
            told.extend(end.programs);
            unread.extend(end.unread);
            // Those of its group too: they were told to end with it. Why others are not known is left out: it is the state of a moment
            // after the end, not of the end of this wait.
            if let Leftover::Programs(ids, _) = end.left {
                told.extend(ids);
            }
        }
        told.sort_unstable();
        told.dedup();
        let all = told.len();
        let left = wait_gone_on(on, &told, say);
        EndedAll {
            ended: all - left.len(),
            took: on.now().saturating_sub(began),
            left,
            unidentified,
            unread,
        }
    }
}

/// Ends what an abandoned phase's programs left running, and says so in the step's log (ER-27: how many, and how long it took).
fn end_abandoned(step: &mut Step<'_>, label: &str, held: &Held) {
    let name = step.name;
    let done = held.end_all(&mut |line| step.say(format!("{name}: {label}: {line}")));
    if done.ended > 0 {
        step.say(format!(
            "{}: {label}: ended {} program(s) of the abandoned phase in {} ms",
            step.name,
            done.ended,
            done.took.as_millis()
        ));
    }
    for warning in warnings(&done) {
        step.warn(format!("{label}: {warning}"));
    }
}

/// What a person has to know of programs that were not seen to end: one line each, with the next step.
fn warnings(done: &EndedAll) -> Vec<String> {
    const HOLDS: &str = "until it ends, it can hold files of the job's folder";
    let secs = done.took.as_secs();
    let mut out = Vec::new();
    for (id, seen) in &done.left {
        out.push(match seen {
            Presence::Running => format!(
                "{id} of the abandoned phase still runs, {secs} s after it was told to end. Next: look on the runner why it does \
                 not end; {HOLDS}"
            ),
            // One whose start time can't be read counts as gone when a tree is ended, and is then told nothing.
            Presence::Unknown | Presence::Gone => format!(
                "{id} of the abandoned phase could not be looked at, so it may not have been ended. Next: look on the runner whether it \
                 still runs; {HOLDS}"
            ),
        });
    }
    for why in &done.unread {
        out.push(format!(
            "it is not known whether the abandoned phase had more programs, and such a one was not told to end: {why}. Next: look on the \
             runner whether one still runs; {HOLDS}"
        ));
    }
    if done.unidentified > 0 {
        out.push(format!(
            "{} program(s) of the abandoned phase have no readable start time and were not ended",
            done.unidentified
        ));
    }
    out
}

/// Why a bounded phase ended without a value.
pub enum Phase {
    /// It did not get on: nothing of it moved for its limit, or a program of it was ended for that.
    Timeout,
    /// It failed with this message.
    Failed(String),
}

/// Whether a phase still gets on. It decides only: the time and the readings are passed in.
struct Quiet {
    limit: Duration,
    /// Up to when time was counted.
    counted: Duration,
    quiet: Duration,
    last: Option<Progress>,
}

impl Quiet {
    /// What a look itself costs this process stays below these: a few reads of `/proc`, well under a millisecond.
    const CPU_MICROS: u64 = 10_000;
    const IO_BYTES: u64 = 64 << 10;

    fn new(limit: Duration) -> Quiet {
        Quiet {
            limit,
            counted: Duration::ZERO,
            quiet: Duration::ZERO,
            last: None,
        }
    }

    /// The gap between two looks.
    fn every(&self) -> Duration {
        (self.limit / 4).clamp(Duration::from_millis(50), Duration::from_secs(10))
    }

    /// One look at the time `now`: whether a program of the phase `runs`, and what this process has used so far. True when nothing moved
    /// for the limit. A machine that stood still between two looks uses up none of it.
    fn has_stopped(&mut self, now: Duration, runs: bool, used: Option<Progress>) -> bool {
        let passed = now.saturating_sub(self.counted).min(self.every() * 2);
        self.counted = now;
        let works = self.last.zip(used).is_some_and(|(before, now)| {
            now.cpu_micros.saturating_sub(before.cpu_micros) > Self::CPU_MICROS
                || now.io_bytes.saturating_sub(before.io_bytes) > Self::IO_BYTES
        });
        self.last = used.or(self.last);
        self.quiet = if runs || works { Duration::ZERO } else { self.quiet + passed };
        self.quiet >= self.limit
    }
}

/// What this process alone has used so far.
fn own_use() -> Option<Progress> {
    let seen = OsSource::default().cpu_sample(std::process::id())?;
    Some(Progress {
        cpu_micros: seen.micros,
        io_bytes: seen.io.map_or(0, |io| io.total()),
    })
}

/// A clock mark (ADR 0103, "Hang-point signal"; for tests): the phase ends `limit` after `file` appears, whatever moves, and until then it
/// is bounded by `wait`.
#[derive(Clone, Copy)]
pub struct ClockMark<'a> {
    /// The file the test's stand-in writes when it enters its hang (removed when the phase starts).
    pub file: &'a std::path::Path,
    /// The bound before the mark appears.
    pub wait: Duration,
}

/// The general limit of a hung-phase test (the one that bounds every other phase, and the hanging one until its mark): only the time after
/// which everything here counts as hung ([`STALL`]), because a slow machine must not turn such a test red. It ends a phase whose git
/// misses its mark. The one value of every hung-phase test (ER-22): the unit tests, `stable_workspace`'s and the parity tests'
/// `kept_hang_env`.
pub const HUNG_TEST_GENERAL_LIMIT: Duration = STALL;

/// How long the hanging stand-in of a hung-phase test sleeps when nobody ends it: far longer than the 1 s that the phase has from the mark,
/// and short enough that a failed test leaves no program for long (`paddock_testkit` refuses more than 120 s). So it can end by itself,
/// when the phase doesn't get its turn for a minute. The step's log then says `done`, not that the phase hung. A test that asks
/// whether a program was ended lets it leave a trace after its sleep ([`assert_nobody_slept_to_the_end`]).
pub const HUNG_TEST_HANG: Duration = Duration::from_secs(60);

/// Fails when a hanging stand-in wrote `trace`, which it does after its [`HUNG_TEST_HANG`]: it ended by itself then, and that it is gone
/// says nothing about whether somebody ended it.
#[cfg(test)]
pub(super) fn assert_nobody_slept_to_the_end(trace: &std::path::Path) {
    assert!(
        matches!(there(trace.metadata()), There::No),
        "a stand-in ended by itself after {HUNG_TEST_HANG:?}, so this run does not show whether the phase ends its programs. Either the \
         phase's limit does not work, or this process did not get its turn for that long: run it again on a quiet machine"
    );
}

/// How often a phase with a clock mark looks for it: the shell's first naps (0.05 s).
const MARK_LOOK: Duration = Duration::from_millis(50);

/// Runs `f` until it ends or doesn't get on for `limit`, logging `label ...` before and `label: done|failed in N s` after. Also returns
/// whether the phase ended before its [`ClockMark`] (so the mark's `wait`, not `limit`, was the bound: the caller's line names it). The
/// `done in` and `failed in` times count from the mark once it was seen.
pub fn bounded_marked<T: Send + 'static>(
    step: &mut Step<'_>,
    label: &str,
    limit: Duration,
    mark: Option<ClockMark<'_>>,
    f: impl FnOnce(Arc<Held>) -> Result<T, String> + Send + 'static,
) -> (Result<T, Phase>, bool) {
    if let Some(mark) = mark {
        match there(std::fs::remove_file(mark.file)) {
            There::Yes(()) | There::No => {}
            There::NotKnown(why) => step.warn(format!(
                "the mark {} of an earlier phase stays ({why}), so the time of '{label}' may count from it",
                mark.file.display()
            )),
        }
    }
    let mut from = Instant::now();
    step.say(format!("{}: {label} ...", step.name));
    let (tx, rx) = mpsc::channel();
    let held = Arc::new(Held::default());
    let mine = held.clone();
    std::thread::spawn(move || {
        if tx.send(f(mine)).is_err() {
            // The phase was given up, and its caller has said so: nobody waits for this answer any more.
        }
    });
    let mut quiet = Quiet::new(limit);
    let mut seen = false;
    let got = loop {
        let slice = match mark {
            None => quiet.every(),
            Some(mark) => {
                // One that cannot be looked at is looked for again; the wait for it ends at `mark.wait` all the same.
                if !seen && matches!(there(mark.file.metadata()), There::Yes(_)) {
                    (from, seen) = (Instant::now(), true);
                }
                let left = if seen { limit } else { mark.wait }.saturating_sub(from.elapsed());
                if left.is_zero() {
                    break None;
                }
                if seen { left } else { left.min(MARK_LOOK) }
            }
        };
        // clock: matter — the next look; with a mark, the time that its test gave
        match rx.recv_timeout(slice) {
            Ok(r) => break Some(r),
            Err(mpsc::RecvTimeoutError::Disconnected) => break Some(Err("the phase's thread ended without a result".into())),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        let runs = held.running.load(Ordering::SeqCst) > 0;
        if mark.is_none() && quiet.has_stopped(from.elapsed(), runs, own_use()) {
            break None;
        }
    };
    let secs = from.elapsed().as_secs();
    let r = match got {
        None => Err(Phase::Timeout),
        // The phase may have gone on without the program that was ended. What it made then is not to be relied on.
        Some(_) if held.hung.load(Ordering::SeqCst) => Err(Phase::Timeout),
        Some(Ok(v)) => {
            step.say(format!("{}: {label}: done in {secs} s", step.name));
            Ok(v)
        }
        Some(Err(e)) => {
            step.say(format!("{}: {label}: failed (exit 1) in {secs} s", step.name));
            Err(Phase::Failed(e))
        }
    };
    if matches!(r, Err(Phase::Timeout)) {
        end_abandoned(step, label, &held);
    }
    (r, mark.is_some() && !seen)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Runs `f` as a phase with a 1 s limit and a clock mark at `file`; returns the result and the step's lines.
    fn marked(
        file: &std::path::Path,
        wait: Duration,
        f: impl FnOnce(Arc<Held>) -> Result<(), String> + Send + 'static,
    ) -> (Result<(), Phase>, bool, String) {
        let env = HashMap::new();
        let mut out = Vec::new();
        let mut step = Step {
            env: &env,
            out: &mut out,
            windows: false,
            name: "t",
        };
        let mark = ClockMark { file, wait };
        let (r, before_mark) = bounded_marked(&mut step, "p", Duration::from_secs(1), Some(mark), f);
        (r, before_mark, String::from_utf8_lossy(&out).into_owned())
    }

    #[cfg(unix)]
    #[test]
    fn a_marked_phase_counts_its_limit_from_the_mark() {
        // Work before the hang (1.5 s, past the 1 s limit), then the mark, then the hang: the phase is ended only after the mark, so
        // it is the hang that meets the limit. A stale mark from before the phase is removed when it starts.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mark");
        std::fs::write(&file, "stale").unwrap();
        let f2 = file.clone();
        let (r, before_mark, _) = marked(&file, HUNG_TEST_GENERAL_LIMIT, move |_| {
            // The phase's slow work before its hang: a program that runs longer than the limit (as a slow `git config` would), waited
            // for as a phase waits for its programs.
            let _ = paddock_proc::command("/bin/sleep").arg("1.5").status();
            std::fs::write(&f2, "hang").unwrap();
            loop {
                std::thread::park(); // the hang: nothing unparks it
            }
        });
        assert!(matches!(r, Err(Phase::Timeout)), "the hang meets the limit");
        assert!(!before_mark, "the limit applied, counted from the mark");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap_or_default(),
            "hang",
            "the phase was ended after its mark, not in its work before the hang"
        );
    }

    /// The result of a phase without a mark, and the step's lines.
    fn unmarked(limit: Duration, f: impl FnOnce(Arc<Held>) -> Result<(), String> + Send + 'static) -> (Result<(), Phase>, String) {
        // conformance: no-clock-mark - no time counts while a program runs, so a slow start can't meet the limit
        let env = HashMap::new();
        let mut out = Vec::new();
        let mut step = Step {
            env: &env,
            out: &mut out,
            windows: false,
            name: "t",
        };
        let (r, _) = bounded_marked(&mut step, "p", limit, None, f);
        (r, String::from_utf8_lossy(&out).into_owned())
    }

    /// A stand-in that prints nothing and sleeps for `time`, as a program of a phase.
    fn silent_program(dir: &std::path::Path, time: Duration) -> crate::ci_tool::ToolCall {
        let program = paddock_testkit::StandIn::new(dir, "silent").sleeps(time).install().unwrap();
        crate::ci_tool::ToolCall::new(program.program().display().to_string())
    }

    #[test]
    fn a_phase_whose_program_takes_longer_than_the_limit_is_done_and_not_hung() {
        let dir = tempfile::tempdir().unwrap();
        let call = silent_program(dir.path(), Duration::from_secs(3));
        let env: HashMap<String, String> = crate::process_env::vars().collect();
        let (r, said) = unmarked(Duration::from_millis(400), move |held| {
            call.held_by(held).run(&env, &mut std::io::sink()).map(|_| ())
        });
        assert!(r.is_ok(), "{said}");
    }

    #[test]
    fn a_phase_whose_program_was_ended_by_its_own_guard_did_not_get_on() {
        let dir = tempfile::tempdir().unwrap();
        let call = silent_program(dir.path(), HUNG_TEST_HANG).stall(Duration::from_secs(1));
        let env: HashMap<String, String> = crate::process_env::vars().collect();
        // The phase makes nothing of the end of its program.
        let (r, said) = unmarked(STALL, move |held| call.held_by(held).run(&env, &mut std::io::sink()).map(|_| ()));
        assert!(matches!(r, Err(Phase::Timeout)), "{said}");
    }

    #[test]
    fn a_phase_ends_only_when_nothing_of_it_moves_for_the_limit() {
        let used = |cpu_micros, io_bytes| Some(Progress { cpu_micros, io_bytes });
        type See = fn(u64) -> (bool, Option<Progress>);
        let table: [(&str, See, Option<u64>); 6] = [
            (
                "nothing moves",
                |_| {
                    (
                        false,
                        Some(Progress {
                            cpu_micros: 7,
                            io_bytes: 7,
                        }),
                    )
                },
                Some(300),
            ),
            // What the looks themselves use.
            (
                "only the looks",
                |n| {
                    (
                        false,
                        Some(Progress {
                            cpu_micros: n * 500,
                            io_bytes: n * 5000,
                        }),
                    )
                },
                Some(300),
            ),
            ("nobody can look", |_| (false, None), Some(300)),
            ("a program runs", |_| (true, None), None),
            (
                "a hundredth of a processor",
                |n| {
                    (
                        false,
                        Some(Progress {
                            cpu_micros: n * 100_000,
                            io_bytes: 0,
                        }),
                    )
                },
                None,
            ),
            (
                "it writes",
                |n| {
                    (
                        false,
                        Some(Progress {
                            cpu_micros: 0,
                            io_bytes: n << 20,
                        }),
                    )
                },
                None,
            ),
        ];
        for (what, see, want) in table {
            let mut quiet = Quiet::new(Duration::from_secs(300));
            let end = (1..=720).find(|n| {
                let (runs, used) = see(*n);
                quiet.has_stopped(Duration::from_secs(n * 10), runs, used)
            });
            assert_eq!(end.map(|n| n * 10), want, "{what}");
        }
        // The machine stood still for an hour: that is two looks, not an hour in which nothing moved.
        let mut quiet = Quiet::new(Duration::from_secs(300));
        assert!(!quiet.has_stopped(Duration::from_secs(10), false, used(7, 7)));
        assert!(!quiet.has_stopped(Duration::from_secs(3610), false, used(7, 7)));
    }

    #[test]
    fn this_process_can_be_looked_at() {
        assert!(own_use().is_some());
    }

    /// A sleeper stand-in ([`HUNG_TEST_HANG`]) started the way a phase's program is: the caller waits for it in a thread, and `held` is told
    /// who it is.
    fn sleeper(dir: &std::path::Path, held: &Held) -> std::thread::JoinHandle<std::process::ExitStatus> {
        let program = paddock_testkit::StandIn::new(dir, "sleeper")
            .sleeps(HUNG_TEST_HANG)
            .install()
            .unwrap();
        let mut cmd = paddock_proc::command(program.program());
        let mut child = cmd.spawn().unwrap();
        held.note(ProcessId::of(child.id()));
        std::thread::spawn(move || child.wait().unwrap())
    }

    #[test]
    fn a_held_set_ends_the_programs_it_was_told_of_and_ends_a_later_one_at_its_start() {
        let dir = tempfile::tempdir().unwrap();
        let held = Held::default();
        let first = sleeper(dir.path(), &held);
        let done = held.end_all(&mut |_| {});
        assert_eq!(
            (done.ended >= 1, done.left.is_empty(), done.unidentified),
            (true, true, 0),
            "{done:?}"
        );
        assert!(!first.join().unwrap().success(), "the first program was ended");
        // The set is closed: a program that starts after it is ended at its start (it would sleep for a minute otherwise).
        let late = sleeper(dir.path(), &held);
        assert!(!late.join().unwrap().success(), "the later program was ended at its start");
    }

    /// A machine without real programs: each program (pid 1, 2, ...) ends when the test's own clock reaches its time (`None`: never), and
    /// until then a look at it says `until`. Every pause moves the clock.
    struct Script {
        clock: std::cell::Cell<Duration>,
        ends_at: Vec<Option<Duration>>,
        until: Presence,
        left: Leftover,
        unread: Option<String>,
    }

    impl Script {
        fn new(ends_at: Vec<Option<Duration>>) -> Script {
            Script {
                clock: std::cell::Cell::default(),
                ends_at,
                until: Presence::Running,
                left: Leftover::Nobody,
                unread: None,
            }
        }

        /// Ends the first program as a phase's, on this machine.
        fn end_the_first(&self) -> EndedAll {
            let held = Held::default();
            held.note(Some(script_id(1)));
            held.end_all_on(self, &mut |_| {})
        }
    }

    fn script_id(pid: u32) -> ProcessId {
        ProcessId::new(pid, paddock_proc::StartTime::from_micros(1))
    }

    impl Machine for Script {
        fn end(&self, id: ProcessId) -> Told {
            Told {
                programs: vec![id],
                left: self.left.clone(),
                unread: self.unread.clone(),
            }
        }
    }

    impl gone::Machine for Script {
        fn look(&self, ids: &[ProcessId]) -> Vec<Presence> {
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
            self.clock.set(self.clock.get() + pause);
        }
    }

    /// The end that CI run 12655 needed; the fixed 10 s did not wait for it.
    const LATE: Duration = Duration::from_millis(13_700);

    #[test]
    fn ending_a_phase_returns_when_its_program_has_ended_however_late() {
        let done = Script::new(vec![Some(LATE)]).end_the_first();
        assert_eq!((done.ended, done.left.len()), (1, 0), "{done:?}");
        assert!(done.took >= LATE && done.took < LATE + Duration::from_secs(1), "{done:?}");
    }

    #[test]
    fn ending_a_phase_names_a_program_that_was_not_seen_to_end_and_what_the_last_look_said() {
        for until in [Presence::Running, Presence::Unknown] {
            let on = Script {
                until,
                ..Script::new(vec![None])
            };
            let done = on.end_the_first();
            assert_eq!((done.ended, &done.left), (0, &vec![(script_id(1), until)]), "{done:?}");
            assert!(done.took >= STALL, "{done:?}");
        }
    }

    #[test]
    fn ending_a_phase_waits_for_the_rest_of_the_group() {
        let on = Script {
            left: Leftover::Programs(vec![script_id(2)], None),
            ..Script::new(vec![Some(Duration::from_secs(1)), Some(LATE)])
        };
        let done = on.end_the_first();
        assert_eq!((done.ended, done.left.len()), (2, 0), "{done:?}");
        assert!(done.took >= LATE, "{done:?}");
    }

    #[test]
    fn a_warning_says_still_runs_only_when_a_look_saw_it() {
        let done = |seen| EndedAll {
            left: vec![(script_id(1), seen)],
            ..EndedAll::default()
        };
        let runs = warnings(&done(Presence::Running));
        assert!(
            runs.len() == 1 && runs[0].contains("still runs, 0 s after it was told to end"),
            "{runs:?}"
        );
        let unknown = warnings(&done(Presence::Unknown));
        assert!(
            unknown.len() == 1 && unknown[0].contains("could not be looked at, so it may not have been ended"),
            "{unknown:?}"
        );
        assert!(warnings(&EndedAll::default()).is_empty());
    }

    /// Who is still on its way out a moment after the end is waited for; only a list that nobody could read becomes a warning.
    #[test]
    fn ending_a_phase_warns_about_a_list_that_could_not_be_read_and_not_about_a_slow_end() {
        let slow = Script {
            left: Leftover::NotKnown("pid 7 is on its way out".into()),
            ..Script::new(vec![Some(LATE)])
        };
        assert_eq!(warnings(&slow.end_the_first()), [""; 0]);
        let blind = Script {
            unread: Some("nobody could list it".into()),
            ..Script::new(vec![Some(LATE)])
        };
        let said = warnings(&blind.end_the_first());
        assert!(
            said.len() == 1
                && said[0].contains("not known whether the abandoned phase had more programs")
                && said[0].contains("nobody could list it"),
            "{said:?}"
        );
    }

    #[test]
    fn a_program_without_a_readable_start_time_is_counted_and_never_ended_by_a_guess() {
        let held = Held::default();
        held.note(None);
        let done = held.end_all(&mut |_| {});
        assert_eq!((done.ended, done.unidentified), (0, 1));
    }

    #[test]
    fn a_marked_phase_that_finishes_before_its_mark_is_done() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mark");
        let (r, before_mark, out) = marked(&file, HUNG_TEST_GENERAL_LIMIT, |_| Ok(()));
        assert!(r.is_ok());
        assert!(before_mark, "it ended before any mark");
        assert!(out.contains("t: p: done in "), "{out}");
    }

    #[test]
    fn a_marked_phase_whose_mark_never_appears_ends_at_the_wait() {
        // A stand-in that hangs without writing its mark (a test whose git misses the mark): the phase ends at the mark's wait, and
        // the caller is told it ended before its mark, so its line names that bound instead of the phase's limit.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mark");
        let (r, before_mark, _) = marked(&file, Duration::from_secs(2), |_| {
            loop {
                std::thread::park(); // the hang, with no mark: nothing unparks it
            }
        });
        assert!(matches!(r, Err(Phase::Timeout)), "the phase ends at its wait");
        assert!(before_mark, "it ended before its mark");
        assert!(!file.try_exists().unwrap(), "no mark was written");
    }

    /// The functions of a test module's text that bound work with a phase (`.phase(`, `bounded_marked`, `run_with`) and neither use a
    /// clock mark (`ClockMark`, `hang_flow(`, `hang_env(`) nor carry the exemption line
    /// `// conformance: no-clock-mark - <reason>`: such a test times its limit from the phase's start, so setup work before its hang
    /// (a stand-in git that is slow to start under load) can meet the limit. The class seen four times (ADR 0103, second amendment).
    /// A function that calls `run_with` (every phase of a whole command: the slot's folder is made on disk for real, so "the operations
    /// are fakes" never holds for all of them, CI runs 9237 and 9238) takes no exemption: it uses a clock mark.
    fn unmarked_phase_tests(text: &str) -> Vec<String> {
        let trigger = regex::Regex::new(concat!(r"\.pha", r"se\(|\bbound", r"ed_marked\(|\brun_", r"with\(")).unwrap();
        let marked = regex::Regex::new(concat!(
            r"Clock",
            r"Mark|hang_",
            r"flow\(|hang_",
            r"env\(|conformance: no-clock",
            r"-mark - \S"
        ))
        .unwrap();
        let real_mark = regex::Regex::new(concat!(r"Clock", r"Mark|hang_", r"flow\(|hang_", r"env\(")).unwrap();
        let tests = crate::check::lex::rust::only_test_items(text);
        let tests = tests.as_str();
        let head = regex::Regex::new(r"(?m)^    (?:async )?fn ([a-z0-9_]+)").unwrap();
        let starts: Vec<(usize, String)> = head
            .captures_iter(tests)
            .map(|c| (c.get(0).unwrap().start(), c[1].to_string()))
            .collect();
        let mut bad = Vec::new();
        for (i, (at, name)) in starts.iter().enumerate() {
            let end = starts.get(i + 1).map_or(tests.len(), |n| n.0);
            let body = &tests[*at..end];
            let whole_command = body.contains(concat!("run_", "with("));
            let uses_mark = if whole_command {
                real_mark.is_match(body)
            } else {
                marked.is_match(body)
            };
            if trigger.is_match(body) && !uses_mark {
                bad.push(name.clone());
            }
        }
        bad
    }

    #[test]
    fn the_audit_of_unmarked_phase_tests_sees_one_and_accepts_a_mark_or_a_reason() {
        // The positive control (ER-33): the audit finds a test that times a phase from its start, and passes the same test once it
        // uses a mark or carries its reason.
        let plain = "#[cfg(test)]\nmod tests {\n    fn slow_git() {\n        flow.phase(step, id, \"x\", f);\n    }\n}\n";
        assert_eq!(unmarked_phase_tests(plain), ["slow_git"]);
        let marked = plain.replace("flow.phase", "let flow = hang_flow(&bin, &mark);\n        flow.phase");
        assert!(unmarked_phase_tests(&marked).is_empty());
        let exempt = plain.replace(
            "flow.phase",
            "// conformance: no-clock-mark - fake operations, no program\n        flow.phase",
        );
        assert!(unmarked_phase_tests(&exempt).is_empty());
        let bare = plain.replace("flow.phase", "// conformance: no-clock-mark -\n        flow.phase");
        assert_eq!(unmarked_phase_tests(&bare), ["slow_git"], "an exemption names its reason");
        // A whole command (`run_with`) takes no exemption, only a mark: the class of runs 9237 and 9238.
        let whole = "#[cfg(test)]\nmod tests {\n    fn whole() {\n        // conformance: no-clock-mark - fake operations, no program\n        run_with(a, b);\n    }\n}\n";
        assert_eq!(
            unmarked_phase_tests(whole),
            ["whole"],
            "an exemption does not cover a whole command"
        );
        let whole_marked = whole.replace("run_with(a, b)", "run_with(a, Some(ClockMark { file, wait }))");
        assert!(unmarked_phase_tests(&whole_marked).is_empty());
        // The tests are read item by item (rule 131): a test module of another name, one after a `#[cfg(test)] use`
        // and a production fn that merely mentions a phase are told apart.
        let other = "#[cfg(test)]\nuse x::y;\nfn prod() { flow.phase(step, id, \"x\", f); }\n#[cfg(test)]\nmod more {\n    fn slow_git() {\n        flow.phase(step, id, \"x\", f);\n    }\n}\n";
        assert_eq!(unmarked_phase_tests(other), ["slow_git"]);
    }

    /// The top-level functions of an integration test file that set a kept-clone phase limit (`PADDOCK_KEPT_CLONE_TIMEOUT...`) and use
    /// neither the clock mark (`PADDOCK_KEPT_CLONE_CLOCK_MARK`, `kept_hang_env(`, or `kept_phase_is_bounded_by_its_own_limit(`, which
    /// sets it) nor the exemption line `// conformance: no-clock-mark - <reason>`: a short limit counted from the phase's start can be
    /// met by a stand-in that is slow to start (ADR 0103, second amendment). A function ends at its closing brace in column 0.
    fn unmarked_kept_timeout_fns(text: &str) -> Vec<String> {
        let limit = regex::Regex::new(concat!(r#""PADDOCK_"#, r#"KEPT_CLONE_TIME"#, "OUT")).unwrap();
        let marked = regex::Regex::new(concat!(
            r"CLOCK_",
            r"MARK|kept_hang_",
            r"env\(|kept_phase_is_bounded_by_its_own_",
            r"limit\(|conformance: no-clock",
            r"-mark - \S"
        ))
        .unwrap();
        let head = regex::Regex::new(r"(?m)^(?:pub )?fn ([a-z0-9_]+)[^\n]*\n(?:.*\n)*?\}$").unwrap();
        head.captures_iter(text)
            .filter(|c| limit.is_match(&c[0]) && !marked.is_match(&c[0]))
            .map(|c| c[1].to_string())
            .collect()
    }

    #[test]
    fn the_audit_of_kept_timeout_tests_sees_one_and_accepts_a_mark_or_a_reason() {
        // The positive control (ER-33), on synthetic text: a test that sets a phase limit without a mark is found; with the mark,
        // through the helper that sets it, or with a reasoned exemption it is not; the list of names outside any function is not read.
        let plain = "const IDS: [&str; 1] = [\"PADDOCK_KEPT_CLONE_TIMEOUT_FETCH\"];\n\nfn slow() {\n    let e = (\"PADDOCK_KEPT_CLONE_TIMEOUT_FETCH\", \"1\");\n}\n\nfn other() {\n}\n";
        assert_eq!(unmarked_kept_timeout_fns(plain), ["slow"]);
        let marked = plain.replace("let e =", "let m = \"PADDOCK_KEPT_CLONE_CLOCK_MARK\";\n    let e =");
        assert!(unmarked_kept_timeout_fns(&marked).is_empty());
        let helper = plain.replace("let e =", "let e = kept_hang_env(x); let _ =");
        assert!(unmarked_kept_timeout_fns(&helper).is_empty());
        let exempt = plain.replace(
            "let e =",
            "// conformance: no-clock-mark - the limit is on the reads outside any phase\n    let e =",
        );
        assert!(unmarked_kept_timeout_fns(&exempt).is_empty());
        let bare = plain.replace("let e =", "// conformance: no-clock-mark -\n    let e =");
        assert_eq!(unmarked_kept_timeout_fns(&bare), ["slow"], "an exemption names its reason");
    }

    /// The integration tests that set a kept-clone phase limit use the clock mark or say why they need not (ADR 0103, second amendment).
    #[test]
    fn no_source_file_sets_a_kept_clone_phase_limit_in_a_test_without_a_clock_mark_or_a_reason() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/it");
        let mut bad = Vec::new();
        let mut helper_seen = false;
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|x| x != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            helper_seen |= text.contains("fn kept_phase_is_bounded_by_its_own_limit(");
            for name in unmarked_kept_timeout_fns(&text) {
                bad.push(format!("{}::{name}", path.file_name().unwrap().to_string_lossy()));
            }
        }
        assert!(helper_seen, "the scan read {}: the hung-phase helper is not there", dir.display());
        assert!(
            bad.is_empty(),
            "these tests set a PADDOCK_KEPT_CLONE_TIMEOUT limit without PADDOCK_KEPT_CLONE_CLOCK_MARK (use `kept_hang_env`): the limit would count from the phase's start, \
             so a slow-starting stand-in could meet it; or add `// conformance: no-clock-mark - <reason>` inside the test: {bad:?}"
        );
    }

    /// Every test of the phase machinery (the files that use `ci_host::phase`) that bounds work with a phase uses a clock mark or says
    /// why it need not (the class "work before the hang point of a hung-phase test meets its limit under load", ADR 0103).
    #[test]
    fn no_source_file_times_a_phase_test_from_its_start_without_a_clock_mark_or_a_reason() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ci_host");
        let mut seen = Vec::new();
        let mut bad = Vec::new();
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|x| x != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            if !text.contains("phase::{")
                && !text.contains("use super::phase")
                && !text.contains("mod phase_tests")
                && !path.ends_with("phase.rs")
            {
                continue;
            }
            seen.push(path.file_name().unwrap().to_string_lossy().into_owned());
            for name in unmarked_phase_tests(&text) {
                bad.push(format!("{}::{name}", path.file_name().unwrap().to_string_lossy()));
            }
        }
        assert!(
            ["kept_clone.rs", "stable_workspace.rs", "phase.rs"]
                .iter()
                .all(|f| seen.iter().any(|s| s == f)),
            "the scan read {seen:?}: wrong folder?"
        );
        assert!(
            bad.is_empty(),
            "these tests bound work with a phase from its start: use `bounded_marked` with a ClockMark (`hang_flow` in kept_clone.rs) so a \
             slow-starting stand-in cannot meet the limit, or add `// conformance: no-clock-mark - <reason>` inside the test: {bad:?}"
        );
    }

    /// A folder stands in the mark's place: it can't be removed as a file.
    #[test]
    fn a_mark_that_stays_is_said() {
        let dir = tempfile::tempdir().unwrap();
        let (r, _, said) = marked(dir.path(), HUNG_TEST_GENERAL_LIMIT, |_| Ok(()));
        assert!(r.is_ok() && said.contains("of an earlier phase stays"), "{said}");
    }
}
