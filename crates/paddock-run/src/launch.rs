//! The launcher: it runs one step and writes down what the step and every program below it did ([`crate::programs`]).
//!
//! **It never decides about the step,** with one exception: where the settings let the judge end a stuck one ([`Limits::ends`]). The step's exit code, its signal, its output and its time are those it has without the launcher.
//! Whatever the launcher itself cannot do costs the record and nothing else:
//!
//! | what goes wrong | what happens |
//! |---|---|
//! | the record cannot be opened | the step runs as if nobody recorded it; one line says why |
//! | the command cannot start | 126 or 127, as from a shell |
//! | the record's first lines, a look, a sample or its thread fails or never comes back | the step goes on, its limit too; the record is not whole, and its reader sees that |
//! | there is no room for a pipe or a thread | the step runs as if nobody recorded it; this is known before it starts |
//! | who reads the output is slow | the step waits for it, as the command itself would |
//! | nobody reads the output any more | the pipe closes, and the command ends or goes on as if it wrote there itself |
//! | the step's own log file takes no more | the log ends there and says why ([`LogFile::fault`]); the step goes on |
//! | the disk is slow or full | the record stops; the end of the step waits a few seconds for it at most |
//! | the disk does not answer the test of its speed (`launch/disk.rs`) | nobody waits for that test, nor for the free room of the disk: neither the readings nor a stop nor the step's end; not tried: the system itself may keep this process until the disk answers |
//! | the launcher's own loop fails | it waits for the command and passes its result on |
//! | the launcher is told to stop | it passes the signal on and gives the command and the programs below it the same time to end; then it ends what still runs, by identity and wherever it went, one started during the stop included but not one whose parent ends before the next look (every 50 ms and a look's own time), and gives the step's result; after a second it says what it waits for, and a signal after that line ends the wait (one before it is the first one again, passed on by a parent as well) |
//! | a program is still there when the step's end is over (`launch/outlast.rs`) | it is told to end once more, and its end is waited for; lines say what the system answered, and after how long it ended or that it is still there. A stop ends this wait |
//! | the launcher is killed | the step's programs are ended (the job object on Windows, [`paddock_proc::guardian`] on Unix, not as root) |
//!
//! **What the step leaves running.** After a good step it is let go: a compiler cache's server is meant to stay. After a failed or cancelled
//! step it is ended. Both are written down. One that is let go and still holds the step's output has no reader there any more: on Unix it
//! ends by its next line (`SIGPIPE`) unless it handles that, so what is meant to stay writes to a file or to nothing.
//!
//! **Its own cost.** One look at the step's processes a second, and no more than a hundredth of the time as long as a look takes less than
//! 0.1 s; a slower one comes every ten seconds. A look is as long as the tree is large. The record is written on a thread of its own.

mod builds;
mod disk;
mod judge;
mod local;
mod machine;
mod outlast;
mod output;
mod record;
mod tree;

use crate::clock::{Clock, SystemClock};
use crate::exit;
use crate::hang::{HangWatch, Verdict};
use crate::mask::Secrets;
use crate::programs::{
    About, AnswerWord, Cut, End, Event, FACTS_FILE_VAR, Fact, Id, Judge, Left, Line, Looks,
    MAX_BYTES, Made, Outcome, PARENT_ID_VAR, Place, Program, RECORD_VAR, RUN_ID_VAR, Reuse,
    Service, Span, Start, StillRuns, Title, Unread, Used, Work, file_of, read,
};
use disk::Disk;
pub use judge::{Finding, Limits};
use judge::{Since, Wait};
use local::Local;
#[cfg(all(test, unix))]
pub(crate) use local::faults;
pub use local::{LocalCommand, LocalFacts, local_file_of, read_local, write_command};
use machine::Machine;
pub(crate) use output::cut_by;
use output::{Ends, Output, say_to};
pub use output::{LogFile, Own, Target, is_reason, say};
use paddock_env::{There, there};
use paddock_proc::{
    FailedStart, Leftover, Looker, Presence, ProcessId, RunState, Supervised, TreeRow, TreeTotals,
    kill_tree, pass_on, program_name, run_state, tree_progress,
};
use record::Writer;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};
use tree::{Look, Rest, Said, Tree};

/// How often the end of the command is looked for.
pub const TURN: Duration = Duration::from_millis(5);
/// The time a command has after a stop before its programs are ended.
const GRACE: Duration = Duration::from_secs(10);
/// How long a wait for a stop is before it is said what it waits for.
const NOTICED: Duration = Duration::from_secs(1);
/// How often the programs below a stopped command are looked for.
const LOOK_BELOW: Duration = Duration::from_millis(50);
/// What the end of a step may wait for its record, and the end of a typed command for its record and the lines about it.
const LAST_LINES: Duration = Duration::from_secs(5);

/// [`LAST_LINES`], or longer under test: a test reads the record right after the end, and on a machine that stands still the short wait is
/// over first. One that starts the program asks for it by the variable, which only a build for tests reads; the tests of this crate, which run
/// steps in their own process, have it. A test about the short wait hands it to [`run_waiting`], or asks for it by `wait_as_a_person` when the
/// step is started by other code.
pub(crate) fn last_lines() -> Duration {
    #[cfg(test)]
    if !AS_A_PERSON.get() {
        return crate::disk::LONGEST;
    }
    static LINES: OnceLock<Duration> = OnceLock::new();
    *LINES.get_or_init(|| {
        let asked = crate::boot::env_get(crate::disk::WAIT_VAR);
        match crate::disk::wait(cfg!(feature = "test-support"), asked.as_deref()) {
            Ok(asked) => asked.max(LAST_LINES),
            Err(why) => {
                // Not every program that runs steps reads the settings, which say it too.
                say(&format!(
                    "{}: {why}; the usual wait for a step's record applies",
                    crate::disk::WAIT_VAR
                ));
                LAST_LINES
            }
        }
    })
}
/// How long a disk that was silent before is waited for again.
const AGAIN: Duration = Duration::from_secs(2);
/// What measuring the files that a step made may take, after the step's end is written.
pub const MADE_TIME: Duration = Duration::from_secs(60);

/// A step to run.
pub struct Step {
    /// The command with its arguments, folder and environment.
    pub command: Command,
    /// Where its output goes, and the launcher's lines about it.
    pub target: Arc<dyn Target>,
    /// The command's name as it was typed.
    pub program: String,
    /// The step's title.
    pub title: Title,
    /// What it is for.
    pub work: Work,
    /// Its programs are ended after this long, not counted what its target made it wait ([`Target::held`]).
    pub limit: Option<Duration>,
    /// What a time without any sign of life means.
    pub still: Still,
    /// It runs at a lower priority. On Windows the command itself asks for it ([`paddock_proc::lower_priority`]).
    pub low: bool,
    /// It reads from this process's terminal ([`Supervised::spawn_at_terminal`]).
    pub at_terminal: bool,
    /// Told who the command is as soon as it has started.
    pub started: Option<Started>,
    /// What its caller knows of it, for the record.
    pub facts: Vec<Fact>,
}

/// Who is told the command's identity; `None` when the system does not give it.
pub type Started = Box<dyn FnOnce(Option<ProcessId>) + Send>;

/// What is made of a time in which the step prints nothing and its programs use no processor and read and write nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Still {
    /// Nobody asks.
    NotRead,
    /// The longest one is told ([`Ended::quiet`]).
    Measured,
    /// One of this length ends the step.
    Ends(Duration),
}

impl Step {
    /// A step whose output is this process's own, without limits.
    pub fn new(command: Command, program: impl Into<String>, title: Title, work: Work) -> Step {
        Step {
            command,
            target: Arc::new(Own),
            program: program.into(),
            title,
            work,
            limit: None,
            still: Still::NotRead,
            low: false,
            at_terminal: false,
            started: None,
            facts: Vec::new(),
        }
    }
}

/// Works out the key of a step's result, on a thread of its own.
pub type KeyOf = Box<dyn FnOnce() -> Option<Reuse> + Send>;

/// Where and as what a step is written down.
pub struct Record {
    /// The folder of all records; each launcher has a file of its own in it.
    pub folder: PathBuf,
    /// The run.
    pub trace: Id,
    /// The span that started this launcher.
    pub parent: Option<Span>,
    /// The CI job.
    pub job: Option<Title>,
    /// How often the machine is looked at.
    pub sample: Duration,
    /// When the step counts as stuck; `None`: nobody judges it.
    pub judge: Option<Limits>,
    /// Whether a program may be named.
    pub listed: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    /// The key of the step's result.
    pub key: Option<KeyOf>,
    /// The command, masked, for the file that stays on this machine ([`local_file_of`]). `None` in CI, and for every record that is sent.
    pub local: Option<LocalCommand>,
    /// What the caller says of the run. The machine is added here.
    pub about: About,
    /// Asked once, after the command has ended well: the files it made.
    pub made: Option<Box<dyn FnOnce(Instant) -> Vec<Made> + Send>>,
}

/// How a step ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ended {
    /// The command's own status; `None` when the system did not say.
    pub status: Option<ExitStatus>,
    /// Why it did not end by itself.
    pub by: By,
    /// From its start to its own end: without the wait for the rest of its output, for the last look and for its record.
    pub took: Duration,
    /// The longest time without a sign of life; `None` when nobody asked or it could not be read.
    pub quiet: Option<Duration>,
    /// The most memory it and its programs used at once, in bytes, as far as the looks saw; `None` without a record.
    pub peak: Option<u64>,
    /// The end of its record was given up because its disk did not answer: whoever waits for the same disk has had its time.
    pub silent: bool,
}

/// Who ended a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    /// The command itself.
    Itself,
    /// This signal, passed on.
    Stop(i32),
    /// [`Step::limit`].
    Limit,
    /// [`Still::Ends`].
    Still,
    /// The judge, for this finding ([`Limits::ends`]).
    Judge(Finding),
}

/// Why a step did not run through the launcher.
pub enum NotRun {
    /// It cannot be recorded, and why. The step is given back to be run without.
    Unrecorded(Box<Step>, String),
    /// The command could not be started: the code a shell gives, and why.
    NoStart(i32, String),
}

/// The next stop request, each once: the number of its signal.
pub type Stop<'a> = &'a mut dyn FnMut() -> Option<i32>;

/// Whether steps are recorded here: the one reader of the switch.
pub fn is_on(get: impl Fn(&str) -> Option<String>) -> bool {
    get(RECORD_VAR).as_deref() == Some("1")
}

/// The step this program runs in ([`PARENT_ID_VAR`]); `None` when there is none, or something that is no step.
pub fn parent(get: impl Fn(&str) -> Option<String>) -> Option<Span> {
    Span::read(&get(PARENT_ID_VAR)?).filter(|s| !s.is_program())
}

/// The code a shell gives for a command that could not be started, and why.
pub fn no_start(program: &str, e: &std::io::Error) -> (i32, String) {
    let code = match e.kind() {
        std::io::ErrorKind::NotFound => exit::NOT_FOUND,
        _ => exit::NOT_RUNNABLE,
    };
    (code, format!("{}{program}`: {e}", output::CANNOT_RUN))
}

/// Leaves beside the records of the run `trace` that the step `step` has none, and why, so that whoever reads them sees "not measured"
/// and not nothing (ER-33). The values of `secrets` are taken out of it.
///
/// # Errors
///
/// When it cannot be written: a sentence for the caller to say, because nothing else tells of it then.
pub fn not_recorded(
    folder: &Path,
    trace: &Id,
    step: &str,
    why: &str,
    secrets: &Secrets,
) -> Result<(), String> {
    let dir = folder.join(trace.as_str());
    let name = format!(
        "{}{}-{}.txt",
        read::UNRECORDED,
        std::process::id(),
        SystemClock.now_micros()
    );
    let text = secrets.own(&format!("{step}: {why}")).to_string();
    // The note goes where the record goes, which never holds a path: of each word only what follows its last separator stays.
    let text = text
        .split(' ')
        .map(|w| w.rsplit(['/', '\\']).next().unwrap_or(w))
        .collect::<Vec<_>>()
        .join(" ");
    std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(dir.join(name), text))
        .map_err(|e| format!("nothing beside the records says so either: {e}"))
}

/// [`run`], for a step that runs without its record when that cannot be made: `said` hears why, and a note where the records would be
/// keeps it for whoever reads them.
///
/// # Errors
///
/// As [`run`], [`NotRun::Unrecorded`] only when it cannot run even without a record.
pub fn run_or_unrecorded(
    step: Step,
    record: Option<Record>,
    stop: Stop<'_>,
    said: &dyn Fn(&str),
    secrets: &Secrets,
) -> Result<Ended, NotRun> {
    let at = record.as_ref().map(|r| (r.folder.clone(), r.trace.clone()));
    run(step, record, stop).or_else(|e| match e {
        NotRun::Unrecorded(step, why) => {
            said(&why);
            if let Some((folder, trace)) = &at
                && let Err(why) = not_recorded(folder, trace, &step.program, &why, secrets)
            {
                said(&why);
            }
            run(*step, None, stop)
        }
        no_start => Err(no_start),
    })
}

/// Runs `step` and writes it into `record`, when there is one.
pub fn run(step: Step, record: Option<Record>, stop: Stop<'_>) -> Result<Ended, NotRun> {
    run_waiting(step, record, stop, last_lines())
}

/// [`run`], whose end waits for its record as `lines` says ([`LAST_LINES`]).
fn run_waiting(
    step: Step,
    record: Option<Record>,
    stop: Stop<'_>,
    lines: Duration,
) -> Result<Ended, NotRun> {
    let ready = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| prepare(record, &step)));
    let ready = match ready.unwrap_or_else(|_| Err("the launcher failed before it began".into())) {
        Ok(ready) => ready,
        Err(why) => return Err(NotRun::Unrecorded(Box::new(step), why)),
    };
    let Step {
        mut command,
        target,
        program,
        title,
        work,
        limit,
        still,
        low,
        at_terminal,
        started,
        mut facts,
    } = step;
    let step_name = title.as_str().to_string();
    let Ready {
        output,
        ends,
        record,
    } = ready;
    ends.give(&mut command);
    let folder = command.get_current_dir().map(PathBuf::from);
    let folder = folder.unwrap_or_else(crate::boot::here);
    if let Some((record, files)) = &record {
        command.env(RUN_ID_VAR, record.trace.as_str());
        command.env(PARENT_ID_VAR, files.span.as_str());
        command.env(FACTS_FILE_VAR, &files.facts);
    }
    let begun = Instant::now();
    let spawned = if at_terminal {
        Supervised::spawn_at_terminal(command)
    } else {
        Supervised::spawn(command)
    };
    let mut child = match spawned {
        Ok(child) => child,
        Err(e) => {
            let (code, why) = no_start(&program, &e);
            if let Some((_, files)) = record {
                files.writer.discard(&files.path);
            }
            return Err(NotRun::NoStart(code, why));
        }
    };
    if low {
        child.lower_priority();
    }
    if let Some(started) = started {
        started(child.process());
    }
    let recorded = record.is_some();
    let said_at = record
        .as_ref()
        .map(|(r, _)| (r.folder.clone(), r.trace.clone(), step_name.clone()));
    let judged = Arc::new(OnceLock::new());
    let eyes = child
        .looker()
        .zip(record)
        .map(|(looker, (mut record, files))| {
            let printed = Arc::clone(&output);
            let judged = Arc::clone(&judged);
            if let Some(limits) = &mut record.judge {
                // At a terminal it may wait for a person, who can end it.
                limits.ends &= !at_terminal;
            }
            // On its own thread from here on: the command, its limit and a stop never wait for the record's disk.
            let watcher = move || Watcher {
                judged,
                lines,
                ..Watcher::of(looker, record, files, title, work, printed, folder)
            };
            Watch::start(lines, watcher)
        });
    // Now: it is not to be had any more once the command has been reaped.
    let root = child.process();
    let mut turn = Turn {
        child: &mut child,
        stop: &mut *stop,
        output: &output,
        target: &*target,
        begun,
        limit,
        still: match still {
            Still::NotRead => None,
            Still::Measured => Some(HangWatch::measuring(0)),
            Still::Ends(after) => Some(HangWatch::new(after, 0)),
        },
        told: still == Still::Measured,
        judged: &judged,
        by: By::Itself,
        kill_at: None,
        below: Vec::new(),
        below_unread: false,
        unread: None,
        killed: false,
        gave_up: false,
        stopped_at: None,
        said_waiting: false,
        looked: None,
        looked_at_end: false,
    };
    let looped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| turn.wait()));
    // The launcher's own part failed; the step did not.
    let fault = looped.is_err();
    let status = looped.unwrap_or_else(|_| turn.wait_plainly());
    let mut by = turn.by;
    let gave_up = turn.gave_up;
    let (unread, below_unread) = (turn.unread.take(), turn.below_unread);
    let below = std::mem::take(&mut turn.below);
    let quiet = turn.still.map(|s| s.longest_quiet(since(begun)));
    let took = begun.elapsed();
    let well = status.is_some_and(|s| s.success()) && by == By::Itself;
    let watched = eyes.as_ref().map(Watch::last_look);
    let mut silent = matches!(watched, Some(Err(RecvTimeoutError::Timeout)));
    // conformance: dropped-error — `silent` keeps a look that came too late, and `finish` says why the record is not whole
    let watched = watched.and_then(Result::ok);
    let peak = watched.as_ref().and_then(|w| w.peak);
    let behind = child.left_behind();
    #[cfg(test)]
    let behind = BEHIND.take().unwrap_or(behind);
    let (mut left, group) = match behind {
        Leftover::Programs(ids, others) => {
            (ids, others.map_or(Leftover::Nobody, Leftover::NotKnown))
        }
        other => (Vec::new(), other),
    };
    let seen = watched.as_ref().map_or(&[][..], |w| &w.known);
    let mut blind: Vec<ProcessId> = Vec::new();
    for id in seen.iter().chain(&below) {
        if Some(*id) != root && !left.contains(id) && !blind.contains(id) {
            match presence_of(*id) {
                Presence::Gone => {}
                Presence::Running => left.push(*id),
                Presence::Unknown => blind.push(*id),
            }
        }
    }
    let names = names_of(&left, well);
    let leftover = if well {
        child.let_go();
        group.and(unseen(&blind))
    } else {
        // The end of the group is a newer answer than the look at it.
        blind.extend(&left);
        let table = below_unread.then(|| Leftover::NotKnown(BELOW_UNREAD.into()));
        end_all(&mut child, &blind).and(table.unwrap_or(Leftover::Nobody))
    };
    // Whatever fails here, the output still has to come through.
    let drained = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        output.drain(&mut by, &mut *stop)
    }));
    let through = drained.unwrap_or_else(|_| output.drain(&mut by, &mut || None));
    let held = output.is_held_open().then_some(HELD_OPEN);
    // While the step's own lines are stuck, one more would hold this process too.
    let tell = |what: &str| {
        if through {
            say_to(&*target, what);
        }
    };
    if fault {
        tell(
            "the launcher's own watch over this step failed (its message is above); until the step's end only its limit, a stop and the judge were still seen to",
        );
    }
    if let Some(why) = unread {
        tell(&format!(
            "the system did not say whether the command had ended: {why}"
        ));
    }
    let lost = output.cut();
    if let Some(why) = &lost {
        tell(&format!(
            "a part of what this step printed is lost, and its own result says nothing of it: {why}"
        ));
    }
    // Who holds the output is most often who was left: one line for both.
    if names.is_some() || held.is_some() {
        let both: Vec<&str> = names.as_deref().into_iter().chain(held).collect();
        tell(&both.join(". "));
    }
    // Nobody could be told while the step's own lines are stuck, so then nobody waits either.
    let leftover = if through {
        let on = outlast::ThisStep::now(stop, &tell);
        outlast::waited_for(&on, leftover, root.filter(|_| gave_up), &mut |line| {
            tell(line)
        })
    } else {
        leftover
    };
    if let Some(told) = told_of(&leftover) {
        tell(&told);
    }
    if let Some(eyes) = eyes {
        facts.extend(Service::waited_for(LOG, target.held(), AnswerWord::Ok).map(Fact::Service));
        let (fact, still) = recorded_of(leftover);
        facts.extend(fact);
        facts.extend(cut_of(lost.is_some(), held.is_some()).map(Fact::Cut));
        let end = Finish {
            end: end_of(status, by, took),
            left,
            left_as: match (well, by) {
                (true, _) => Outcome::Released,
                (false, By::Itself | By::Judge(_)) => Outcome::SteppedDown,
                (false, _) => Outcome::Cancelled,
            },
            still,
            totals: watched.and_then(|w| w.totals),
            facts,
        };
        let (whole, late) = eyes.finish(end, silent);
        silent |= late;
        if let Err(why) = whole {
            tell(&format!("the record of this step is not whole: {why}"));
        }
    } else if recorded {
        // No test reaches this: a process this launcher has just started cannot be made unreadable to it.
        let why = "its process could not be looked at";
        tell(&format!("this step is not recorded: {why}"));
        // Words of this file alone: nothing in them can be a secret.
        if let Some((folder, trace, step)) = &said_at
            && let Err(why) = not_recorded(folder, trace, step, why, &Secrets::default())
        {
            tell(&why);
        }
    }
    Ok(Ended {
        status,
        by,
        took,
        quiet,
        peak,
        silent,
    })
}

/// The service a step waited for while its log's disk was behind.
const LOG: &str = "run-log";

/// Somebody held the pipe of the step's output when the launcher stopped reading it. On Windows that can also be a helper whose own output is
/// closed: it inherits the command's output with the other handles.
const HELD_OPEN: &str = "The step's output was still held open when the step was over, so its last lines may be missing here";

/// What the record says of the output that is not there: a loss that is known counts more than one that may be.
fn cut_of(lost: bool, held: bool) -> Option<Cut> {
    match (lost, held) {
        (true, _) => Some(Cut::Lost),
        (false, true) => Some(Cut::MayMissLast),
        (false, false) => None,
    }
}

/// Ends the step's tree and what it left outside of it (`left`), and says who still runs.
fn end_all(child: &mut Supervised, left: &[ProcessId]) -> Leftover {
    let mut leftover = child.kill();
    // One that left the step's group is ended by itself.
    for id in left.iter().filter(|id| may_run(**id)) {
        leftover = leftover.and(kill_tree(*id).left());
    }
    #[cfg(test)]
    if let Some(told) = LEFTOVER.take() {
        return told;
    }
    leftover
}

/// Why it is not known who ran below a command that was stopped.
const BELOW_UNREAD: &str =
    "who ran below the command when it was stopped could not be read from the list of processes";

/// What is known of `id`: the one question of this file about a program that may have ended.
fn presence_of(id: ProcessId) -> Presence {
    #[cfg(test)]
    if UNREAD.with_borrow(|ids| ids.contains(&id)) {
        return Presence::Unknown;
    }
    #[cfg(test)]
    if LOOKS_GONE.get() {
        return Presence::Gone;
    }
    id.presence()
}

/// Whether `id` may still run: one that cannot be looked at has not ended.
fn may_run(id: ProcessId) -> bool {
    presence_of(id) != Presence::Gone
}

/// Those that could not be looked at.
fn unseen(blind: &[ProcessId]) -> Leftover {
    if blind.is_empty() {
        return Leftover::Nobody;
    }
    let names: Vec<String> = blind.iter().map(|id| named(*id)).collect();
    Leftover::NotKnown(format!("{} could not be looked at", names.join(", ")))
}

/// The line for the person when a step's end did not end everybody, or may not have.
fn told_of(leftover: &Leftover) -> Option<String> {
    const NEXT: &str = "Look at the machine's list of programs before you start the step again";
    match leftover {
        Leftover::Nobody => None,
        Leftover::Programs(ids, others) => {
            let names: Vec<String> = ids.iter().map(|id| named(*id)).collect();
            let others = others
                .as_ref()
                .map(|why| format!(" Of others it is not known: {why}."));
            Some(format!(
                "{} of the step's programs did not end and may still use its files: {}.{} {NEXT}",
                ids.len(),
                names.join(", "),
                others.unwrap_or_default()
            ))
        }
        Leftover::NotKnown(why) => Some(format!(
            "whether a program of the step still runs is not known: {why}. {NEXT}"
        )),
    }
}

/// The same for the record: the fact, and whose end says that they still run.
fn recorded_of(leftover: Leftover) -> (Option<Fact>, Vec<ProcessId>) {
    match leftover {
        Leftover::Nobody => (None, Vec::new()),
        Leftover::Programs(ids, others) => {
            let still = StillRuns {
                programs: u64::try_from(ids.len()).unwrap_or(u64::MAX),
                others_unknown: others.is_some(),
            };
            (Some(Fact::Leftover(Ok(still))), ids)
        }
        Leftover::NotKnown(_) => (Some(Fact::Leftover(Err(Unread::Failed))), Vec::new()),
    }
}

/// What a step left running, for one line of the log: a reader sees why a program is there, or is gone.
fn names_of(left: &[ProcessId], well: bool) -> Option<String> {
    if left.is_empty() {
        return None;
    }
    let names: Vec<String> = left.iter().map(|id| named(*id)).collect();
    let what = if well {
        "goes on, but can no longer print into this log"
    } else {
        "is ended"
    };
    Some(format!(
        "the step left {} that {what}: {}",
        left.len(),
        names.join(", ")
    ))
}

/// A program for a line to a person: its name and number.
fn named(id: ProcessId) -> String {
    let name = program_name(id).unwrap_or_else(|| "?".into());
    format!("{name} ({})", id.pid())
}

#[cfg(test)]
thread_local! {
    /// Whether the launcher on this thread waits for a record as long as a person does, and not as long as a test.
    static AS_A_PERSON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// What the next [`end_all`] on this thread says: no test can make a program that the system does not end.
    static LEFTOVER: std::cell::Cell<Option<Leftover>> = const { std::cell::Cell::new(None) };
    /// Whether the system refuses every order to end a program that the step's end has left, and nobody waits for one: no test can make such
    /// a program.
    static KEPT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Who is still there when the command of the next step on this thread has ended: no test can make a member of its group unreadable.
    static BEHIND: std::cell::Cell<Option<Leftover>> = const { std::cell::Cell::new(None) };
    /// Programs that the launcher on this thread cannot look at.
    static UNREAD: std::cell::RefCell<Vec<ProcessId>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Whether everybody looks gone to the launcher on this thread: what Linux says of a program whose first thread has ended before the others.
    static LOOKS_GONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether the next look below the command of the launcher on this thread finds the list of processes unreadable.
    static BLIND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether the system says nothing of the command to the launcher on this thread.
    static SILENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether the launcher on this thread gives up on a command that it told to end: no test can make one that the system does not end.
    static STAYS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Each look below a stopped command that the step on this thread took: when, and whether the command had ended.
    static LOOKS: std::cell::RefCell<Vec<(Instant, bool)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// From now on the steps that this thread starts wait for their record as long as a person's do ([`LAST_LINES`]).
#[cfg(all(test, unix))]
pub(crate) fn wait_as_a_person() {
    AS_A_PERSON.set(true);
}

/// Whether the programs below a stopped command are to be looked for again: each look reads every process of the machine, so it is taken
/// seldom, and once more when the command has ended.
fn look_due(since_last: Option<Duration>, ended: bool, looked_at_end: bool) -> bool {
    since_last.is_none_or(|passed| passed >= LOOK_BELOW) || (ended && !looked_at_end)
}

fn file_name(program: &str) -> &str {
    program.rsplit(['/', '\\']).next().unwrap_or(program)
}

/// The step's first line.
fn first(place: Place, program: Program, process: ProcessId, work: Work, about: About) -> Line {
    let event = Event::StepStart(Start { program, process }, work, about);
    Line {
        at: SystemClock.now_micros(),
        place,
        event,
    }
}

/// What a step needs of the disk to be recorded.
struct Files {
    span: Span,
    writer: Writer,
    /// The command's name as the record may write it.
    named: Program,
    /// The step's record.
    path: PathBuf,
    /// The file the step's tools write their facts to: beside the record.
    facts: PathBuf,
    /// The file that stays on this machine.
    local: PathBuf,
}

fn files(record: &Record, program: &str) -> Result<Files, String> {
    let own = ProcessId::of(std::process::id()).ok_or("this process cannot read its own start")?;
    let span = next_span(own);
    let path = file_of(&record.folder, &record.trace, &span);
    Ok(Files {
        writer: Writer::start(record::make(&path)?)
            .map_err(|e| format!("no thread for its record: {e}"))?,
        named: Program::of(file_name(program), |p| (record.listed)(p)),
        facts: path.with_file_name(format!("facts-{}.clef", span.as_str())),
        local: local_file_of(&record.folder, &record.trace, &span),
        path,
        span,
    })
}

/// What a step needs before anything of it is touched.
struct Ready {
    output: Arc<Output>,
    ends: Ends,
    record: Option<(Record, Files)>,
}

fn prepare(record: Option<Record>, step: &Step) -> Result<Ready, String> {
    let (output, ends) = Output::start(&step.target)
        .map_err(|e| format!("no pipe or thread for its output: {e}"))?;
    // Last, so that a step that is not recorded leaves no file behind.
    let with_files = |record: Record| Ok::<_, String>((files(&record, &step.program)?, record));
    let record = record.map(with_files).transpose()?;
    Ok(Ready {
        output: Arc::new(output),
        ends,
        record: record.map(|(files, record)| (record, files)),
    })
}

/// The span of this launcher's next step.
fn next_span(own: ProcessId) -> Span {
    static STEPS: AtomicU32 = AtomicU32::new(0);
    Span::step(own, STEPS.fetch_add(1, Ordering::SeqCst) + 1)
}

/// What the line of a missed program says of the read of its start: `failed` are the failed reads of this look, `kept` whether this
/// system keeps them at all.
fn start_read(failed: &[FailedStart], pid: u32, kept: bool) -> String {
    match failed.iter().find(|f| f.pid == pid) {
        Some(f) => format!(
            "the read of its start failed with error {} and length {}",
            f.errno, f.len
        ),
        // A full list may have left it out.
        None if kept && failed.len() < paddock_proc::FAILED_STARTS => {
            "no read of its start failed".into()
        }
        None => "whether the read of its start failed is not known".into(),
    }
}

/// One look at `rows` now, over what the system says of the programs it does not hold.
fn one_look(rows: &[TreeRow]) -> Look<'_> {
    Look {
        at: SystemClock.now_micros(),
        since: Since {
            elapsed: Duration::ZERO,
            wait: Wait::NONE,
        },
        over: false,
        rows,
        output: 0,
        waits: false,
        held: false,
        gone: &paddock_proc::ended_among,
    }
}

/// The wait for the command.
struct Turn<'a, 'b> {
    child: &'a mut Supervised,
    stop: Stop<'b>,
    output: &'a Output,
    target: &'a dyn Target,
    begun: Instant,
    limit: Option<Duration>,
    /// The watch over the times without a sign of life.
    still: Option<HangWatch>,
    /// It was said that they cannot be read, or nobody waits for it.
    told: bool,
    /// What the watcher found that ends the step.
    judged: &'a OnceLock<Finding>,
    by: By,
    /// When the step's programs are ended after a stop.
    kill_at: Option<Instant>,
    /// The programs below the command when it was stopped, and whether a look for them failed.
    below: Vec<ProcessId>,
    below_unread: bool,
    /// Why the system did not say whether the command had ended, the first time.
    unread: Option<String>,
    /// It was told to end, and whether nobody waits any more for one that hasn't.
    killed: bool,
    gave_up: bool,
    /// When it was told to stop, and whether it has been said since what that waits for.
    stopped_at: Option<Instant>,
    said_waiting: bool,
    /// When the programs below were looked for last, and whether that was after the command had ended.
    looked: Option<Instant>,
    looked_at_end: bool,
}

impl Turn<'_, '_> {
    /// The command's status once it has ended, before it is reaped; `None` when the system does not say which, or when it was told to end and
    /// the wait gave up on it.
    fn wait(&mut self) -> Option<ExitStatus> {
        loop {
            if self.gave_up {
                return None;
            }
            let ended = self.ended();
            if let Some(status) = ended.filter(|_| !self.stop_waits()) {
                return status;
            }
            // A further signal is a second stop only once it has been said how to ask for one: before that it is the first one again,
            // sent by a parent that passes on what the terminal or another parent has sent as well.
            let heard = (self.stop)();
            if let Some(signal) = heard.filter(|_| !self.stop_waits() || self.said_waiting) {
                // A second one, or one that cannot be passed on, ends it at once.
                let first = self.by == By::Itself;
                if first {
                    self.stopped_at = Some(Instant::now());
                } else if self.stop_waits() {
                    self.tell("stopped again: ending what still runs now");
                }
                self.by = By::Stop(signal);
                let told = self.child.process().filter(|_| first);
                let passed = told.is_some_and(|id| {
                    let told = pass_on(id, signal);
                    self.take_below(told.below);
                    told.root
                });
                // clock: matter — the time to end after the stop, and then it is ended
                self.kill_at = Some(Instant::now() + if passed { GRACE } else { Duration::ZERO });
                self.target.let_go();
            }
            let now = Instant::now();
            // clock: matter — whoever started the step asked for this limit
            let over = |l: Duration| self.begun.elapsed() >= l + self.target.held();
            if self.by == By::Itself {
                if self.limit.is_some_and(over) {
                    self.by = By::Limit;
                } else if let Some(found) = self.judged.get() {
                    self.by = By::Judge(*found);
                } else if self.is_still() {
                    self.by = By::Still;
                }
                if self.by != By::Itself {
                    self.kill_at = Some(now);
                    self.target.let_go();
                }
            }
            // While a stop waits, the programs below are looked for again: one that is started now is ended with the rest.
            if self.stop_waits() {
                let since = self.looked.map(|at| at.elapsed());
                if look_due(since, ended.is_some(), self.looked_at_end) {
                    #[cfg(test)]
                    LOOKS.with_borrow_mut(|looks| looks.push((Instant::now(), ended.is_some())));
                    self.look_below();
                    (self.looked, self.looked_at_end) = (Some(Instant::now()), ended.is_some());
                }
                self.say_what_it_waits_for(ended.is_none());
            }
            // The command has ended, and no program below it runs any more.
            if let Some(status) = ended.filter(|_| !self.below.iter().any(|id| may_run(*id))) {
                return status;
            }
            if self.kill_at.is_some_and(|k| now >= k) {
                self.end();
            }
            std::thread::sleep(TURN);
        }
    }

    /// The wait after a fault of this launcher's own: the command still runs, and what ends a step still ends it. A stop that fails again
    /// is not asked for any more.
    fn wait_plainly(&mut self) -> Option<ExitStatus> {
        let mut hears = true;
        loop {
            if self.gave_up {
                return None;
            }
            if let Some(status) = self.ended() {
                return status;
            }
            if self.killed {
                self.wait_told();
            }
            let stop = std::panic::AssertUnwindSafe(|| (self.stop)());
            let stop = if hears {
                std::panic::catch_unwind(stop)
            } else {
                Ok(None)
            };
            hears &= stop.is_ok();
            let due = match stop {
                Ok(Some(signal)) => Some(By::Stop(signal)),
                // clock: matter — whoever started the step asked for this limit
                // conformance: dropped-error — a question that panicked is not asked again (`hears`), and the limit still holds
                _ if self.limit.is_some_and(|l| self.begun.elapsed() >= l) => Some(By::Limit),
                _ => self.judged.get().map(|found| By::Judge(*found)),
            };
            let waited = self.kill_at.is_some_and(|k| Instant::now() >= k);
            if !self.killed && (due.is_some() || waited) {
                if let Some(by) = due.filter(|_| self.by == By::Itself) {
                    self.by = by;
                }
                self.end();
            }
            std::thread::sleep(TURN);
        }
    }

    /// Whether the command has ended, and its status when that can be read. When the system does not say, it is asked in other ways, and the
    /// step stays watched: one that is not known to have ended still has its limit.
    ///
    /// The word of the system on its own child comes first. That a program looks gone counts only without it: Linux shows a program whose
    /// first thread has ended as gone while its other threads still run, and it has no status until they have ended too.
    fn ended(&mut self) -> Option<Option<ExitStatus>> {
        let why = match self.peek() {
            Ok(status) => return status.map(Some),
            Err(why) => why,
        };
        self.unread.get_or_insert_with(|| why.to_string());
        match self.child.try_exit_status() {
            Ok(status) => status.map(Some),
            // conformance: dropped-error — why it is not known stands in `unread` already
            Err(_) => {
                let gone = |id| presence_of(id) == Presence::Gone;
                // Told to end, and nobody can be asked: the end of the step waits for it.
                let gone = self.child.process().map_or(self.killed, gone);
                gone.then_some(None)
            }
        }
    }

    fn peek(&mut self) -> std::io::Result<Option<ExitStatus>> {
        #[cfg(test)]
        if SILENT.get() {
            return Err(std::io::Error::other("no word"));
        }
        self.child.peek()
    }

    /// Ends the command and what is below it now, and waits for the command's end.
    fn end(&mut self) {
        self.kill_at = None;
        self.killed = true;
        let target = self.target;
        #[expect(
            clippy::let_underscore_must_use,
            reason = "who is left is asked at the end of the step"
        )]
        let _ = match self.child.process() {
            Some(id) => kill_tree(id).left(),
            None => self.child.kill_saying(&mut |line| say_to(target, line)),
        };
        self.wait_told();
    }

    /// Waits for the end of the command that was told to end: the person hears after 10 s whom the step waits for, and the wait gives up when
    /// nothing has moved for 5 minutes ([`Supervised::wait_told`]).
    fn wait_told(&mut self) {
        let root = self.child.process();
        let name = root.map_or_else(|| "?".into(), named);
        let (output, target) = (self.output, self.target);
        let mut say = |line: &str| {
            if !output.is_writing() {
                say_to(target, &format!("{name}: {line}"));
            }
        };
        self.gave_up = !self.child.wait_told(&mut say);
        #[cfg(test)]
        if STAYS.get() {
            say("a line about the wait");
            self.gave_up = true;
            // The step's end then finds the command itself, unless the test says whom.
            let told = LEFTOVER.take();
            LEFTOVER.set(told.or(root.map(|id| Leftover::Programs(vec![id], None))));
        }
    }
}

impl Turn<'_, '_> {
    /// Whether the command was told to stop and the time it has for that is not over. The programs below it have the same time.
    fn stop_waits(&self) -> bool {
        matches!(self.by, By::Stop(_)) && self.kill_at.is_some()
    }

    /// One line, once the wait for a stop is long enough to be noticed: which programs, for how long still, and what ends it.
    fn say_what_it_waits_for(&mut self, command_runs: bool) {
        // clock: matter — when a person is told; it ends nothing
        let noticed = self.stopped_at.is_some_and(|at| at.elapsed() >= NOTICED);
        let Some(until) = self.kill_at.filter(|_| noticed && !self.said_waiting) else {
            return;
        };
        let root = self.child.process().filter(|_| command_runs);
        let below = self
            .below
            .iter()
            .filter(|id| Some(**id) != root && may_run(**id));
        let names: Vec<String> = root.iter().chain(below).map(|id| named(*id)).collect();
        if names.is_empty() {
            return;
        }
        self.said_waiting = true;
        let left = until
            .saturating_duration_since(Instant::now())
            .as_secs_f64()
            .ceil();
        self.tell(&format!(
            "waiting for {}, told to stop; ended in {left} s at the latest. Stop again to end them now.",
            names.join(", ")
        ));
    }

    /// A line beside the step's output; not while nobody takes that, because the line would hold the stop up too.
    fn tell(&self, what: &str) {
        if !self.output.is_writing() {
            say_to(self.target, what);
        }
    }

    /// Takes in what runs below the command and below the programs known there. A program whose parent ends within [`LOOK_BELOW`] and a
    /// look of having started it may be in none of these trees any more, and is not found.
    fn look_below(&mut self) {
        let mut above: Vec<ProcessId> = self.child.process().into_iter().collect();
        above.extend(self.below.iter().filter(|id| may_run(**id)));
        let found = paddock_proc::descendants_of_all(&above);
        #[cfg(test)]
        let found = found.filter(|_| !BLIND.take());
        self.take_below(found);
    }

    /// Takes in who was found below the command; `None`: they could not be read.
    fn take_below(&mut self, found: Option<Vec<ProcessId>>) {
        // Whom a failed look missed, no later one has to find.
        self.below_unread |= found.is_none();
        for id in found.unwrap_or_default() {
            if !self.below.contains(&id) {
                self.below.push(id);
            }
        }
    }

    /// Whether nothing of the step has moved for as long as it may.
    fn is_still(&mut self) -> bool {
        let now = since(self.begun);
        let Some(watch) = &mut self.still else {
            return false;
        };
        let Some(id) = self.child.process() else {
            // Without an identity there is no processor time: not measured, and never idle.
            self.still = None;
            self.cannot_look("the command's start time cannot be read");
            return false;
        };
        if self.output.is_writing() {
            // It may stand still because of us.
            watch.touch(now);
            return false;
        }
        match watch.observe(now, self.output.bytes(), || tree_progress(id)) {
            // No spin is asked for here, so none is found.
            Verdict::Alive | Verdict::Spinning(_) => false,
            Verdict::NotMeasured => {
                self.cannot_look("the processor time of the command's programs cannot be read now");
                false
            }
            #[expect(
                clippy::disallowed_methods,
                reason = "a read after the event that settles it: the whole window passed without a sign of life, and a pause lasts until the command is resumed; it only excuses a paused command and any other state ends it"
            )]
            Verdict::Hung(_) if run_state(id) == RunState::Stopped => {
                // Paused by a signal or the system: not stuck, it goes on when resumed.
                watch.touch(now);
                false
            }
            Verdict::Hung(_) => true,
        }
    }

    fn cannot_look(&mut self, why: &str) {
        if !std::mem::replace(&mut self.told, true) {
            let what = format!(
                "{why}: until it can, a stuck command is not ended (unknown is never idle)"
            );
            say_to(self.target, &what);
        }
    }
}

/// Microseconds since `begun`.
fn since(begun: Instant) -> u64 {
    u64::try_from(begun.elapsed().as_micros()).unwrap_or(u64::MAX)
}

fn end_of(status: Option<ExitStatus>, by: By, took: Duration) -> End {
    let left = status.map_or(Left::Unread(Unread::Failed), left_of);
    let outcome = match (by, left) {
        (By::Stop(_) | By::Limit | By::Still, _) => Outcome::Cancelled,
        (By::Judge(_), _) => Outcome::EndedByJudge,
        (_, Left::Code(0)) => Outcome::Ok,
        (_, Left::Unread(_)) => Outcome::NotKnown,
        _ => Outcome::Failed,
    };
    let none = || Err(Unread::Gone);
    End {
        left,
        outcome,
        duration_ms: ms(took),
        used: Used {
            cpu_ms: none(),
            idle_ms: none(),
            peak_bytes: none(),
            read_bytes: none(),
            written_bytes: none(),
            output_bytes: none(),
            longest_quiet_ms: none(),
            last_sign: Err(Unread::Gone),
        },
        looks: Looks {
            taken: 0,
            not_measured: 0,
        },
        judge: Judge {
            found: Err(Unread::SwitchedOff),
            due: 0,
            looks: 0,
            not_measured: 0,
        },
    }
}

fn left_of(status: ExitStatus) -> Left {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return Left::Signal(signal);
        }
    }
    status
        .code()
        .map_or(Left::Unread(Unread::Failed), Left::Code)
}

fn ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// The thread that looks at the step's processes.
struct Watcher {
    looker: Looker,
    program: Program,
    /// The step's own place.
    place: Place,
    sample: Duration,
    judge: Option<Limits>,
    /// Where the launcher reads what ends the step.
    judged: Arc<OnceLock<Finding>>,
    listed: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    printed: Arc<Output>,
    facts: PathBuf,
    key: Option<KeyOf>,
    writer: Writer,
    local: Option<Local>,
    /// Where the command runs.
    folder: PathBuf,
    made: Option<Box<dyn FnOnce(Instant) -> Vec<Made> + Send>>,
    /// As in [`Watch`].
    lines: Duration,
}

/// What the watcher is asked for.
enum Ask {
    /// The command has ended and is not reaped yet: look once more.
    Last(Sender<Last>),
    /// Write the end.
    /// Answered with nothing when the end is told and what the step made is measured, and then with the record's end.
    Finish(Box<Finish>, EndTimes, Sender<Option<Result<(), String>>>),
}

/// Until when the watcher waits for one thing at the step's end, and how long that is from the launcher's question on.
#[derive(Debug, Clone, Copy)]
struct Until {
    at: Instant,
    most: Duration,
}

impl Until {
    /// How long that still is.
    fn left(self) -> Duration {
        self.at.saturating_duration_since(Instant::now())
    }

    /// What comes through `from` by then.
    fn recv<T>(self, from: &Receiver<T>) -> Result<T, RecvTimeoutError> {
        // clock: matter — what is written about a step that is over goes without it; what comes too late is said
        from.recv_timeout(self.left())
    }
}

/// The watcher's waits at the step's end, one after the other. They share the time that the launcher waits for the answer: what one of them
/// does not need is there for the next, and the last one is over before the launcher stops waiting.
#[derive(Debug, Clone, Copy)]
struct EndTimes {
    /// For the key of the step's result.
    key: Until,
    /// For room for the facts of its tools.
    facts: Until,
    /// For the step's own file of what else was busy.
    local: Until,
    /// For the record's last line.
    record: Until,
}

impl EndTimes {
    /// For a launcher that waits for `most` from now on.
    fn of(most: Duration) -> EndTimes {
        // clock: matter — what is written about a step that is over; what comes too late is said
        EndTimes::from(Instant::now(), most)
    }

    fn from(now: Instant, most: Duration) -> EndTimes {
        let turn = |tenths: u32| Until {
            at: now + most * tenths / 10,
            most: most * tenths / 10,
        };
        EndTimes {
            key: turn(3),
            facts: turn(5),
            local: turn(6),
            record: turn(9),
        }
    }
}

/// The last look at a step.
struct Last {
    known: Vec<ProcessId>,
    totals: Option<TreeTotals>,
    peak: Option<u64>,
}

/// The end of a step.
struct Finish {
    end: End,
    left: Vec<ProcessId>,
    left_as: Outcome,
    /// Those that were told to end and still run.
    still: Vec<ProcessId>,
    totals: Option<TreeTotals>,
    /// What the step's caller and the launcher know of it.
    facts: Vec<Fact>,
}

/// The way to the watcher.
struct Watch {
    /// What the end of the step may wait for its record ([`LAST_LINES`]).
    lines: Duration,
    ask: Mutex<Sender<Ask>>,
    /// Set once the watcher has written its first lines and looks.
    looks: Arc<AtomicBool>,
    /// Why the system gave it no thread.
    no_thread: Option<String>,
}

/// What was not done within `most`. Whether the disk or the machine was slow, nobody can see from here.
fn late(what: &str, most: Duration) -> String {
    format!(
        "{what} within {} s (a slow disk or a busy machine)",
        (most.as_secs_f64() * 10.0).round() / 10.0
    )
}

impl Watch {
    /// Makes the watcher on a thread of its own and lets it look.
    fn start(lines: Duration, watcher: impl FnOnce() -> Watcher + Send + 'static) -> Watch {
        let (ask, asked) = channel();
        let looks = Arc::new(AtomicBool::new(false));
        let begun = Arc::clone(&looks);
        // Without the thread nobody answers, and the end says so.
        let thread = std::thread::Builder::new().name("launch-look".into());
        let thread = thread.spawn(move || {
            let watcher = watcher();
            begun.store(true, Ordering::SeqCst);
            watcher.watch(&asked);
        });
        Watch {
            lines,
            ask: Mutex::new(ask),
            looks,
            no_thread: thread.err().map(|e| e.to_string()),
        }
    }

    fn ask<T>(
        &self,
        most: Duration,
        question: impl FnOnce(Sender<T>) -> Ask,
    ) -> Result<T, RecvTimeoutError> {
        let (say, answer) = channel();
        // Without a watcher there is no answer either.
        let ask = self.ask.lock().unwrap_or_else(PoisonError::into_inner);
        paddock_env::nobody_waits(ask.send(question(say)));
        // Longer than the writer's own limit, so that its reason arrives.
        // clock: matter — the record must not hold the step; no answer in time is said as such
        answer.recv_timeout(most)
    }

    fn last_look(&self) -> Result<Last, RecvTimeoutError> {
        self.ask(self.lines * 2, Ask::Last)
    }

    /// Why the record is not whole, and whether that was given up because its disk does not answer; `silent`: it was known not to.
    /// [`Watch::last_look`] came before this, so a watcher that does not look yet has had that long for its first lines.
    fn finish(self, end: Finish, silent: bool) -> (Result<(), String>, bool) {
        if !self.looks.load(Ordering::SeqCst) {
            // Asked for what it would answer anyway: one that is still there would hear it.
            let there = self.ask.lock().unwrap_or_else(PoisonError::into_inner);
            let there = there.send(Ask::Last(channel().0)).is_ok();
            return match self.no_thread {
                Some(why) => (
                    Err(format!("there is no thread that could write it: {why}")),
                    false,
                ),
                None if there => (
                    Err(late("its first lines were not written", self.lines * 2)),
                    true,
                ),
                None => (
                    Err("the part that writes it stopped before its first line".into()),
                    false,
                ),
            };
        }
        let (say, answer) = channel();
        let ask = self.ask.lock().unwrap_or_else(PoisonError::into_inner);
        // One that is gone gives no answer, and that is said below.
        let most = if silent { AGAIN } else { self.lines * 2 };
        paddock_env::nobody_waits(ask.send(Ask::Finish(Box::new(end), EndTimes::of(most), say)));
        // clock: matter — the record must not hold the step's end; what is missing is said
        let mut said = answer.recv_timeout(most);
        // Nobody measures files on a disk that is silent for the end.
        // conformance: dropped-error — it stays in `said`, and the match below says it
        if let Ok(None) = said {
            // No test holds `self.lines` here: it matters only when the measuring and the disk together take longer than 65 s.
            // clock: matter — the same, with the time to measure what the step made
            said = answer.recv_timeout(self.lines + MADE_TIME);
        }
        match said {
            Ok(whole) => (whole.unwrap_or(Ok(())), false),
            Err(RecvTimeoutError::Timeout) => (Err(late("its end was not written", most)), true),
            // conformance: dropped-error — the reader has gone, and the text says so
            Err(_) => (Err("the part that writes it has stopped".into()), false),
        }
    }
}

impl Watcher {
    /// The watcher of a step that has started; the record's first line is written.
    fn of(
        looker: Looker,
        record: Record,
        files: Files,
        step: Title,
        work: Work,
        printed: Arc<Output>,
        folder: PathBuf,
    ) -> Watcher {
        let at = SystemClock.now_micros();
        let place = Place {
            trace: record.trace,
            span: files.span,
            parent: record.parent,
            job: record.job,
            step,
        };
        let mut writer = files.writer;
        writer.line(&first(
            place.clone(),
            files.named.clone(),
            looker.root(),
            work,
            About {
                host: Some(machine::host()),
                ..record.about
            },
        ));
        let local = record
            .local
            .and_then(|c| match Local::start(&files.local, &c, &folder, at) {
                Ok(local) => Some(local),
                Err(e) => {
                    let what =
                        "this step has no file of its command line and of what else was busy";
                    say_to(&*printed.target, &format!("{what}: {e}"));
                    None
                }
            });
        Watcher {
            looker,
            program: files.named,
            place,
            sample: record.sample,
            judge: record.judge,
            judged: Arc::default(),
            listed: record.listed,
            printed,
            facts: files.facts,
            key: record.key,
            writer,
            local,
            folder,
            made: record.made,
            lines: last_lines(),
        }
    }

    fn line(&mut self, at: u64, event: Event) {
        self.writer.line(&Line {
            at,
            place: self.place.clone(),
            event,
        });
    }

    fn write(&mut self, said: Vec<Said>) {
        for s in said {
            self.writer.line(&Line {
                at: s.at,
                place: self.place.program(s.id, &s.parent),
                event: s.event,
            });
        }
    }

    fn watch(mut self, asked: &Receiver<Ask>) {
        let key = self.key.take().map(|of| {
            let (say, answer) = channel();
            // Without the thread nobody answers, and the end says so.
            let thread = std::thread::Builder::new().name("launch-key".into());
            drop(thread.spawn(move || say.send(of())));
            answer
        });
        let listed = Arc::clone(&self.listed);
        let listed = move |p: &str| listed(p);
        let mut tree = Tree::new(
            self.looker.root(),
            self.place.span.clone(),
            self.program.clone(),
            &listed,
            &program_name,
        )
        .judged_by(self.judge);
        let mut machine = Machine::new();
        // Beside the record, in the folder of this run.
        let test = format!("disk-{}.tmp", self.place.span.as_str());
        let disk = Disk::start(
            self.facts.with_file_name(test),
            self.folder.clone(),
            self.sample,
        );
        let mut sampled = Instant::now();
        let mut looked = Instant::now();
        let mut wait = Wait::NONE;
        let finish = loop {
            // clock: matter — the next look, which ends nothing
            match asked.recv_timeout(wait.time()) {
                Err(RecvTimeoutError::Timeout) => {}
                Ok(Ask::Last(say)) => {
                    self.look(&mut tree, &mut looked, wait, true);
                    // The launcher that asked may have given up.
                    paddock_env::nobody_waits(say.send(Last {
                        known: tree.known(),
                        peak: tree.peak(),
                        totals: self.looker.totals(),
                    }));
                    // No look any more: the launcher now ends what the step left, and a look would see its doing. When the launcher is gone,
                    // nobody asks for the end, and the record stays without one.
                    match asked.recv() {
                        Ok(Ask::Finish(end, times, say)) => break (end, times, say),
                        // conformance: dropped-error — the launcher is gone: nobody asks for the end, and the record stays without one
                        Ok(Ask::Last(_)) | Err(_) => return,
                    }
                }
                Ok(Ask::Finish(end, times, say)) => break (end, times, say),
                Err(RecvTimeoutError::Disconnected) => return,
            }
            let begun = Instant::now();
            self.look(&mut tree, &mut looked, wait, false);
            // clock: matter — how often the machine is measured; it ends nothing
            if sampled.elapsed() >= self.sample {
                sampled = Instant::now();
                let sample = machine.sample(tree.cpu_micros(), tree.counts(), disk.read());
                self.line(SystemClock.now_micros(), Event::Sample(sample));
            }
            if let Some(local) = &mut self.local {
                local.look(SystemClock.now_micros(), &tree.known());
            }
            wait = Wait::after(begun.elapsed());
        };
        let (end, times, say) = finish;
        if let Some(why) = disk.end() {
            let what = "how long the disk takes to answer is not known for a part of this step";
            say_to(&*self.printed.target, &format!("{what}: {why}"));
        }
        // clock: matter — a fact for the record, which goes without it
        match key.map(|k| times.key.recv(&k)) {
            Some(Ok(Some(key))) => {
                self.line(SystemClock.now_micros(), Event::Fact(Fact::Reuse(key)));
            }
            // Nobody asked, or there is none: the one who works it out knows why.
            None | Some(Ok(None)) => {}
            Some(Err(why)) => self.missing(&match why {
                RecvTimeoutError::Timeout => {
                    late("the key of its result was not worked out", times.key.most)
                }
                RecvTimeoutError::Disconnected => {
                    "the key of its result was not worked out: its thread stopped".into()
                }
            }),
        }
        self.take_facts(times.facts.at);
        for fact in &end.facts {
            self.line(SystemClock.now_micros(), Event::Fact(fact.clone()));
        }
        if let Some(build) = self.printed.builds.fact(&*self.listed) {
            self.line(SystemClock.now_micros(), Event::Fact(Fact::Build(build)));
        }
        let at = SystemClock.now_micros();
        let output = self.printed.bytes();
        if tree.misses_left_out() > 0 {
            say_to(
                &*self.printed.target,
                &format!(
                    "{} more misses of a program are not said",
                    tree.misses_left_out()
                ),
            );
        }
        let rest = Rest {
            left: &end.left,
            outcome: end.left_as,
            still: &end.still,
        };
        let (step, said) = tree.finish(at, output, end.totals, &end.end, &rest);
        self.write(said);
        if let Some(why) = self.local.take().and_then(|l| l.end(times.local.left())) {
            let what = "lines are missing from this step's own file of what else was busy";
            say_to(&*self.printed.target, &format!("{what}: {why}"));
        }
        let last = Line {
            at,
            place: self.place,
            event: Event::StepEnd(step),
        };
        // The end first: what the step made can take long to measure, and a launcher that is ended meanwhile has said how the step ended.
        self.writer.line(&last);
        let mut most = times.record.left();
        if let Some(made) = self.made.take().filter(|_| end.end.outcome == Outcome::Ok) {
            paddock_env::nobody_waits(say.send(None));
            // clock: matter — numbers for the record, which goes without those that come later
            let until = Instant::now() + MADE_TIME;
            for m in made(until) {
                let line = Line {
                    at: SystemClock.now_micros(),
                    place: last.place.clone(),
                    event: Event::Fact(Fact::Output(m)),
                };
                self.writer.fact(&line, until);
            }
            // The launcher's time began anew with the answer above.
            most = self.lines;
        }
        paddock_env::nobody_waits(say.send(Some(self.writer.close(last, most))));
    }

    /// One look; `ended`: the command runs no more.
    fn look(&mut self, tree: &mut Tree<'_>, looked: &mut Instant, wait: Wait, ended: bool) {
        self.look_with(tree, looked, wait, ended, &Looker::look);
    }

    /// [`Watcher::look`] over what gives the rows.
    fn look_with(
        &mut self,
        tree: &mut Tree<'_>,
        looked: &mut Instant,
        wait: Wait,
        ended: bool,
        rows: &dyn Fn(&Looker, &[ProcessId]) -> Vec<TreeRow>,
    ) {
        // Only the reads of this look say why it missed one.
        let _ = paddock_proc::take_failed_starts();
        let rows = rows(&self.looker, &tree.known());
        let failed = paddock_proc::take_failed_starts();
        let elapsed = looked.elapsed();
        *looked = Instant::now();
        let said = tree.look(&Look {
            since: Since { elapsed, wait },
            over: ended,
            output: self.printed.bytes(),
            waits: self.printed.builds.waits(),
            held: self.printed.is_writing(),
            ..one_look(&rows)
        });
        if let Some(finding) = tree.take_finding() {
            let ends =
                self.judge.is_some_and(|l| l.ends) && finding.can_end(cfg!(target_os = "macos"));
            say_to(&*self.printed.target, &finding.text(ends));
            if ends {
                // Only the first can be set, and it is enough.
                self.judged.get_or_init(|| finding);
            }
        }
        for id in tree.take_missed() {
            // What is needed to find why: the number, the start, and what reads under the number now.
            let now = ProcessId::of(id.pid()).map(ProcessId::started);
            let read = start_read(
                &failed,
                id.pid(),
                cfg!(any(target_os = "linux", target_os = "macos")),
            );
            say_to(
                &*self.printed.target,
                &format!(
                    "a look missed a program that is not confirmed gone: pid {}, started {:?}, {read}, reads {now:?} now",
                    id.pid(),
                    id.started()
                ),
            );
        }
        self.write(said);
    }

    /// A line that the record should have and does not: counted in it, and said why.
    fn missing(&mut self, what: &str) {
        self.writer.lost(1);
        say_to(&*self.printed.target, what);
    }

    /// The facts of the step's tools, and their file away.
    /// Waits for room for them, until `until`.
    fn take_facts(&mut self, until: Instant) {
        let mut bytes = Vec::new();
        let most = u64::try_from(MAX_BYTES)
            .unwrap_or(u64::MAX)
            .saturating_add(1);
        let read = match there(std::fs::File::open(&self.facts)) {
            // No tool wrote one.
            There::No => return,
            There::Yes(file) => file.take(most).read_to_end(&mut bytes),
            There::NotKnown(why) => Err(why),
        };
        if let Err(e) = read {
            self.missing(&format!(
                "the facts of this step's tools could not be read: {e}"
            ));
        }
        if bytes.len() > MAX_BYTES {
            say(&format!(
                "a tool wrote more than {MAX_BYTES} bytes of facts; what comes after them is not in the record"
            ));
        }
        let facts = read::read_facts(&bytes);
        self.writer.lost(facts.lost);
        for f in facts.facts {
            let line = f.at_place(self.place.clone());
            self.writer.fact(&line, until);
        }
        // It lies beside the record in the job's own folder; one that stays is cleared with it.
        paddock_proc::cleanup::remove_file_warn(&self.facts);
    }
}

#[cfg(test)]
mod tests;
