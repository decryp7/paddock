//! The launcher: it runs one step and writes down what the step and every program below it did ([`crate::programs`]).
//!
//! **It never decides about the step.** The step's exit code, its signal, its output and its time are those it has without the launcher.
//! Whatever the launcher itself cannot do costs the record and nothing else:
//!
//! | what goes wrong | what happens |
//! |---|---|
//! | the record cannot be opened | the step runs as if nobody recorded it; one line says why |
//! | the command cannot start | 126 or 127, as from a shell |
//! | a look, a sample or the record's thread fails | the step goes on; the record is not whole, and its reader sees that |
//! | the disk is slow or full | the record stops; the end of the step waits a few seconds for it at most |
//! | the launcher's own loop fails | it waits for the command and passes its result on |
//! | the launcher is told to stop | it passes the signal on, waits, and gives the step's result |
//! | the launcher is killed | the step's programs are ended (the job object on Windows, [`paddock_proc::guardian`] on Unix, not as root) |
//!
//! **What the step leaves running.** After a good step it is let go: a compiler cache's server is meant to stay. After a failed or cancelled
//! step it is ended. Both are written down.
//!
//! **Its own cost.** One look at the step's processes a second, and never more than a hundredth of the time; a look is as long as the
//! tree is large. The record is written on a thread of its own.

mod builds;
mod machine;
mod record;
mod tree;

use crate::clock::{Clock, SystemClock};
use crate::exit;
use crate::programs::{
    End, Event, FACTS_FILE_VAR, Fact, Id, Judge, Left, Line, Looks, MAX_BYTES, Outcome,
    PARENT_ID_VAR, Place, Program, RECORD_VAR, RUN_ID_VAR, Reuse, Start, Title, Unread, Used, Work,
    file_of, read,
};
use builds::{Builds, Watched};
use machine::Machine;
use paddock_proc::{Looker, ProcessId, Supervised, TreeTotals, kill_tree, pass_on, program_name};
use record::Writer;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tree::{Look, Rest, Said, Tree};

/// Between two looks, unless a look takes so long that it needs more time between.
const LOOK: Duration = Duration::from_secs(1);
/// A look takes at most this part of the time.
const LOOK_PART: u32 = 100;
/// How often the end of the command is looked for.
const TURN: Duration = Duration::from_millis(5);
/// Output that comes after the command's end is waited for this long at a time, and [`LAST_OUTPUT`] in all: a helper that keeps the pipe
/// open does not hold the step.
const QUIET_OUTPUT: Duration = Duration::from_millis(500);
const LAST_OUTPUT: Duration = Duration::from_secs(10);
/// The time a command has after a stop before its programs are ended.
const GRACE: Duration = Duration::from_secs(10);
/// What the end of a step may wait for its record.
const LAST_LINES: Duration = Duration::from_secs(5);

/// A step to run.
pub struct Step {
    /// The command with its arguments, folder and environment. Its output goes to this process's own.
    pub command: Command,
    /// The command's name as it was typed.
    pub program: String,
    /// The step's title.
    pub title: Title,
    /// What it is for.
    pub work: Work,
    /// Its programs are ended after this long.
    pub limit: Option<Duration>,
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
    pub parent: Option<Id>,
    /// The CI job.
    pub job: Option<Title>,
    /// How often the machine is looked at.
    pub sample: Duration,
    /// Whether a program may be named.
    pub listed: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    /// The key of the step's result.
    pub key: Option<KeyOf>,
}

/// How a step ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ended {
    /// The command's own status; `None` when the system did not say.
    pub status: Option<ExitStatus>,
    /// Why it did not end by itself.
    pub by: By,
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

/// The span that started this program ([`PARENT_ID_VAR`]).
pub fn parent(get: impl Fn(&str) -> Option<String>) -> Option<Id> {
    Id::new(&get(PARENT_ID_VAR)?)
}

/// The code a shell gives for a command that could not be started, and why.
pub fn no_start(program: &str, e: &std::io::Error) -> (i32, String) {
    let code = match e.kind() {
        std::io::ErrorKind::NotFound => exit::NOT_FOUND,
        _ => exit::NOT_RUNNABLE,
    };
    (code, format!("cannot run `{program}`: {e}"))
}

/// Runs `step` and writes it into `record`.
pub fn run(step: Step, record: Record, stop: Stop<'_>) -> Result<Ended, NotRun> {
    let own = ProcessId::of(std::process::id());
    let span = own.map(next_span);
    let ready = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        prepare(&record, &step.program, span.as_ref())
    }));
    let ready = match ready.unwrap_or_else(|_| Err("the launcher failed before it began".into())) {
        Ok(ready) => ready,
        Err(why) => return Err(NotRun::Unrecorded(Box::new(step), why)),
    };
    let Step {
        mut command,
        program,
        title,
        work,
        limit,
    } = step;
    let Ready {
        mut writer,
        pipes,
        named,
        facts,
    } = ready;
    let clock = SystemClock;
    let output = Arc::new(Output::default());
    let readers = pipes.give(&mut command);
    command.env(RUN_ID_VAR, record.trace.as_str());
    if let Some(span) = &span {
        command.env(PARENT_ID_VAR, span.as_str());
    }
    command.env(FACTS_FILE_VAR, &facts);
    let begun = Instant::now();
    let mut child = match Supervised::spawn(command) {
        Ok(child) => child,
        Err(e) => {
            let (code, why) = no_start(&program, &e);
            return Err(NotRun::NoStart(code, why));
        }
    };
    readers.start(&output);
    let place = |span: Id| Place {
        trace: record.trace.clone(),
        span,
        parent: record.parent.clone(),
        job: record.job.clone(),
        step: title.clone(),
    };
    let eyes = child.looker().zip(span).map(|(looker, span)| {
        let root = looker.root();
        writer.line(&Line {
            at: clock.now_micros(),
            place: place(span.clone()),
            event: Event::StepStart(
                Start {
                    program: named.clone(),
                    pid: root.pid(),
                },
                work,
            ),
        });
        Watcher {
            looker,
            program: named,
            place: place(span),
            sample: record.sample,
            listed: Arc::clone(&record.listed),
            output: Arc::clone(&output),
            facts,
            key: record.key,
            writer,
        }
        .start()
    });
    let mut turn = Turn {
        child: &mut child,
        stop,
        limit: limit.map(|l| begun + l),
        by: By::Itself,
        kill_at: None,
    };
    let looped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| turn.wait()));
    let by = turn.by;
    let peeked = looped.ok().flatten();
    let took = begun.elapsed();
    let well = peeked.is_some_and(|s| s.success()) && by == By::Itself;
    let watched = eyes.as_ref().and_then(Watch::last_look);
    let mut left: Vec<ProcessId> = Vec::new();
    let status = if peeked.is_none() {
        // The launcher's own part failed; the step did not. Wait for it as a shell would.
        child.wait()
    } else {
        left = child.left_behind();
        let seen = watched.as_ref().map_or(&[][..], |w| &w.known);
        let root = child.process();
        for id in seen {
            if Some(*id) != root && !left.contains(id) && id.confirmed_running() {
                left.push(*id);
            }
        }
        tell_left(&left, well);
        if well {
            child.let_go();
        } else {
            child.kill();
            // One that left the step's group is ended by itself.
            for id in left.iter().filter(|id| id.confirmed_running()) {
                kill_tree(*id);
            }
        }
        peeked
    };
    output.drain();
    if let Some(eyes) = eyes {
        let end = Finish {
            end: end_of(status, by, took),
            left,
            left_as: match (well, by) {
                (true, _) => Outcome::Released,
                (false, By::Itself) => Outcome::SteppedDown,
                (false, _) => Outcome::Cancelled,
            },
            totals: watched.and_then(|w| w.totals),
        };
        if let Err(why) = eyes.finish(end) {
            say(&format!("the record of this step is not whole: {why}"));
        }
    } else {
        say("this step is not recorded: its process could not be looked at");
    }
    Ok(Ended { status, by })
}

/// One line of the launcher's own, beside the step's output.
pub fn say(what: &str) {
    eprintln!("launcher: {what}");
}

/// Names what a step left running, once: a reader of the log sees why a program is there, or is gone.
fn tell_left(left: &[ProcessId], well: bool) {
    if left.is_empty() {
        return;
    }
    let names: Vec<String> = left
        .iter()
        .map(|id| {
            let name = program_name(*id).unwrap_or_else(|| "?".into());
            format!("{name} ({})", id.pid())
        })
        .collect();
    let what = if well { "goes on" } else { "is ended" };
    say(&format!(
        "the step left {} that {what}: {}",
        left.len(),
        names.join(", ")
    ));
}

fn file_name(program: &str) -> &str {
    program.rsplit(['/', '\\']).next().unwrap_or(program)
}

/// What a recorded step needs before anything of it is touched.
struct Ready {
    writer: Writer,
    pipes: Pipes,
    /// The command's name as the record may write it.
    named: Program,
    /// The file the step's tools write their facts to: beside the record.
    facts: PathBuf,
}

fn prepare(record: &Record, program: &str, span: Option<&Id>) -> Result<Ready, String> {
    let span = span.ok_or("this process cannot read its own start")?;
    let path = file_of(&record.folder, &record.trace, span);
    let pipes = Pipes::make().map_err(|e| format!("no pipe for its output: {e}"))?;
    let named = Program::of(file_name(program), |p| (record.listed)(p));
    // Last, so that a step that is not recorded leaves no file behind.
    let writer = Writer::start(record::make(&path)?)
        .map_err(|e| format!("no thread for its record: {e}"))?;
    Ok(Ready {
        writer,
        pipes,
        named,
        facts: path.with_file_name(format!("facts-{}.clef", span.as_str())),
    })
}

/// The span of this launcher's next step. A launcher may run several steps, and another one may see it as a program: so it is neither a
/// program's span nor the span of the step before.
fn next_span(own: ProcessId) -> Id {
    static STEPS: AtomicU64 = AtomicU64::new(0);
    let n = STEPS.fetch_add(1, Ordering::SeqCst) + 1;
    let text = format!("{}-{n}", tree::span_of(own).as_str());
    Id::new(&text).unwrap_or_else(|| unreachable!("digits and dashes make an id"))
}

/// The pipes between the step and this process's output: one when both streams go to the same place, so that their order stays.
struct Pipes {
    out: (std::io::PipeReader, std::io::PipeWriter),
    err: Option<(std::io::PipeReader, std::io::PipeWriter)>,
}

/// The ends this process reads.
struct Readers(std::io::PipeReader, Option<std::io::PipeReader>);

impl Pipes {
    fn make() -> std::io::Result<Pipes> {
        Ok(Pipes {
            out: std::io::pipe()?,
            err: if one_place() {
                None
            } else {
                Some(std::io::pipe()?)
            },
        })
    }

    /// Gives `command` the ends it writes to. They close with the command, so nothing here keeps the pipe open.
    fn give(self, command: &mut Command) -> Readers {
        let (out, to_out) = self.out;
        let (err, to_err) = self.err.map_or((None, None), |(r, w)| (Some(r), Some(w)));
        match to_err.map(Ok).unwrap_or_else(|| to_out.try_clone()) {
            Ok(to_err) => command.stderr(to_err),
            // No second handle: the errors go where this process's own go.
            Err(_) => command.stderr(std::process::Stdio::inherit()),
        };
        command.stdout(to_out);
        Readers(out, err)
    }
}

impl Readers {
    fn start(self, output: &Arc<Output>) {
        let Readers(out, err) = self;
        output
            .open
            .fetch_add(1 + usize::from(err.is_some()), Ordering::SeqCst);
        let bytes = || Arc::clone(&output.bytes);
        let open = || Arc::clone(&output.open);
        // Not waited for: a helper may hold the pipe for longer than the step lives ([`Output::drain`]).
        drop(crate::runner::pump(
            Watched::new(out, &output.builds),
            false,
            None,
            bytes(),
            None,
            open(),
        ));
        if let Some(err) = err {
            drop(crate::runner::pump(
                Watched::new(err, &output.builds),
                true,
                None,
                bytes(),
                None,
                open(),
            ));
        }
    }
}

/// Whether this process's output and errors go to the same file, pipe or terminal.
#[cfg(unix)]
fn one_place() -> bool {
    use std::os::fd::AsFd;
    use std::os::unix::fs::MetadataExt;
    let of = |fd: std::os::fd::BorrowedFd<'_>| {
        let file = std::fs::File::from(fd.try_clone_to_owned().ok()?);
        let m = file.metadata().ok()?;
        Some((m.dev(), m.ino()))
    };
    let (out, err) = (std::io::stdout(), std::io::stderr());
    of(out.as_fd()).is_some_and(|o| Some(o) == of(err.as_fd()))
}

/// See the Unix version.
#[cfg(windows)]
fn one_place() -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::CompareObjectHandles;
    let (out, err) = (std::io::stdout(), std::io::stderr());
    // SAFETY: two handles of this process that are open as long as it runs.
    unsafe { CompareObjectHandles(out.as_raw_handle(), err.as_raw_handle()) != 0 }
}

/// What the step printed: passed on and counted.
#[derive(Default)]
struct Output {
    bytes: Arc<AtomicU64>,
    open: Arc<AtomicUsize>,
    builds: Arc<Builds>,
}

impl Output {
    /// Waits for the rest of the output after the command's end.
    fn drain(&self) {
        let until = Instant::now() + LAST_OUTPUT;
        let (mut seen, mut since) = (self.bytes.load(Ordering::SeqCst), Instant::now());
        while self.open.load(Ordering::SeqCst) > 0
            && since.elapsed() < QUIET_OUTPUT
            && Instant::now() < until
        {
            std::thread::sleep(TURN);
            let now = self.bytes.load(Ordering::SeqCst);
            if now != seen {
                (seen, since) = (now, Instant::now());
            }
        }
    }
}

/// The wait for the command.
struct Turn<'a, 'b> {
    child: &'a mut Supervised,
    stop: Stop<'b>,
    limit: Option<Instant>,
    by: By,
    /// When the step's programs are ended after a stop.
    kill_at: Option<Instant>,
}

impl Turn<'_, '_> {
    /// The command's status once it has ended, before it is reaped; `None` when the system does not say.
    fn wait(&mut self) -> Option<ExitStatus> {
        loop {
            if let Some(status) = self.child.peek().ok()? {
                return Some(status);
            }
            if let Some(signal) = (self.stop)() {
                // A second one, or one that cannot be passed on, ends it at once.
                let first = self.by == By::Itself;
                self.by = By::Stop(signal);
                let passed = first && self.child.process().is_some_and(|id| pass_on(id, signal));
                self.kill_at = Some(Instant::now() + if passed { GRACE } else { Duration::ZERO });
            }
            let now = Instant::now();
            if self.by == By::Itself && self.limit.is_some_and(|l| now >= l) {
                self.by = By::Limit;
                self.kill_at = Some(now);
            }
            if self.kill_at.is_some_and(|k| now >= k) {
                self.kill_at = None;
                kill_tree(self.child.process()?);
            }
            std::thread::sleep(TURN);
        }
    }
}

fn end_of(status: Option<ExitStatus>, by: By, took: Duration) -> End {
    let left = status.map_or(Left::Unread(Unread::Failed), left_of);
    let outcome = match (by, left) {
        (By::Stop(_) | By::Limit, _) => Outcome::Cancelled,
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
    listed: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    output: Arc<Output>,
    facts: PathBuf,
    key: Option<KeyOf>,
    writer: Writer,
}

/// What the watcher is asked for.
enum Ask {
    /// The command has ended and is not reaped yet: look once more.
    Last(Sender<Last>),
    /// Write the end.
    Finish(Box<Finish>, Sender<Result<(), String>>),
}

/// The last look at a step.
struct Last {
    known: Vec<ProcessId>,
    totals: Option<TreeTotals>,
}

/// The end of a step.
struct Finish {
    end: End,
    left: Vec<ProcessId>,
    left_as: Outcome,
    totals: Option<TreeTotals>,
}

/// The way to the watcher.
struct Watch(Mutex<Sender<Ask>>);

impl Watch {
    fn ask<T>(&self, question: impl FnOnce(Sender<T>) -> Ask) -> Option<T> {
        let (say, answer) = channel();
        self.0.lock().ok()?.send(question(say)).ok()?;
        // Longer than the writer's own limit, so that its reason arrives.
        answer.recv_timeout(LAST_LINES * 2).ok()
    }

    fn last_look(&self) -> Option<Last> {
        self.ask(Ask::Last)
    }

    fn finish(self, end: Finish) -> Result<(), String> {
        self.ask(|say| Ask::Finish(Box::new(end), say))
            .unwrap_or_else(|| Err("the part that writes it has stopped".into()))
    }
}

impl Watcher {
    fn start(self) -> Watch {
        let (ask, asked) = channel();
        // Without the thread nobody answers, and the end says so.
        let thread = std::thread::Builder::new().name("launch-look".into());
        drop(thread.spawn(move || self.watch(&asked)));
        Watch(Mutex::new(ask))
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
                place: Place {
                    span: s.span,
                    parent: Some(s.parent),
                    ..self.place.clone()
                },
                event: s.event,
            });
        }
    }

    fn watch(mut self, asked: &Receiver<Ask>) {
        let key = self.key.take().map(|of| {
            let (say, answer) = channel();
            drop(std::thread::spawn(move || say.send(of())));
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
        );
        let mut machine = Machine::new();
        let mut sampled = Instant::now();
        let mut looked = Instant::now();
        let mut wait = Duration::ZERO;
        let finish = loop {
            match asked.recv_timeout(wait) {
                Err(RecvTimeoutError::Timeout) => {}
                Ok(Ask::Last(say)) => {
                    self.look(&mut tree, &mut looked, wait);
                    // The launcher that asked may have given up.
                    let _ = say.send(Last {
                        known: tree.known(),
                        totals: self.looker.totals(),
                    });
                    continue;
                }
                Ok(Ask::Finish(end, say)) => break (end, say),
                Err(RecvTimeoutError::Disconnected) => return,
            }
            let begun = Instant::now();
            self.look(&mut tree, &mut looked, wait);
            if sampled.elapsed() >= self.sample {
                sampled = Instant::now();
                let sample = machine.sample(tree.cpu_micros());
                self.line(SystemClock.now_micros(), Event::Sample(sample));
            }
            wait = LOOK.max(begun.elapsed() * LOOK_PART);
        };
        let (end, say) = finish;
        if let Some(key) = key.and_then(|k| k.recv_timeout(LAST_LINES / 2).ok().flatten()) {
            self.line(SystemClock.now_micros(), Event::Fact(Fact::Reuse(key)));
        }
        self.take_facts();
        if let Some(build) = self.output.builds.fact(|p| (self.listed)(p)) {
            self.line(SystemClock.now_micros(), Event::Fact(Fact::Build(build)));
        }
        let at = SystemClock.now_micros();
        let output = self.output.bytes.load(Ordering::SeqCst);
        let rest = Rest {
            left: &end.left,
            outcome: end.left_as,
        };
        let (step, said) = tree.finish(at, output, end.totals, &end.end, &rest);
        self.write(said);
        let last = Line {
            at,
            place: self.place,
            event: Event::StepEnd(step),
        };
        // As above.
        let _ = say.send(self.writer.end(last, LAST_LINES));
    }

    fn look(&mut self, tree: &mut Tree<'_>, looked: &mut Instant, wait: Duration) {
        let rows = self.looker.look(&tree.known());
        // A machine that slept, or was too busy to look, was not quiet for that long.
        let passed = looked.elapsed().min(wait.max(LOOK) * 2);
        *looked = Instant::now();
        let said = tree.look(&Look {
            at: SystemClock.now_micros(),
            passed_ms: ms(passed),
            rows: &rows,
            output: self.output.bytes.load(Ordering::SeqCst),
        });
        self.write(said);
    }

    /// The facts of the step's tools, and their file away.
    fn take_facts(&mut self) {
        let mut bytes = Vec::new();
        let most = u64::try_from(MAX_BYTES)
            .unwrap_or(u64::MAX)
            .saturating_mul(2);
        let Ok(file) = std::fs::File::open(&self.facts) else {
            return;
        };
        if let Err(e) = file.take(most).read_to_end(&mut bytes) {
            say(&format!(
                "the facts of this step's tools cannot be read: {e}"
            ));
        }
        let facts = read::read_facts(&bytes);
        self.writer.lost(facts.lost);
        for f in facts.facts {
            self.line(f.at, Event::Fact(f.fact));
        }
        // It lies beside the record in the job's own folder; one that stays is cleared with it.
        let _ = std::fs::remove_file(&self.facts);
    }
}

#[cfg(test)]
mod tests;
