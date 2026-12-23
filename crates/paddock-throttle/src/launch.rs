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
//! | there is no room for a pipe or a thread | the step runs as if nobody recorded it; this is known before it starts |
//! | who reads the output is slow | the step waits for it, as the command itself would |
//! | nobody reads the output any more | the pipe closes, and the command ends or goes on as if it wrote there itself |
//! | the disk is slow or full | the record stops; the end of the step waits a few seconds for it at most |
//! | the launcher's own loop fails | it waits for the command and passes its result on |
//! | the launcher is told to stop | it passes the signal on, waits, and gives the step's result |
//! | the launcher is killed | the step's programs are ended (the job object on Windows, [`paddock_proc::guardian`] on Unix, not as root) |
//!
//! **What the step leaves running.** After a good step it is let go: a compiler cache's server is meant to stay. After a failed or cancelled
//! step it is ended. Both are written down. One that is let go and still holds the step's output has no reader there any more: on Unix it
//! ends by its next line (`SIGPIPE`) unless it handles that, so what is meant to stay writes to a file or to nothing.
//!
//! **Its own cost.** One look at the step's processes a second, and never more than a hundredth of the time; a look is as long as the
//! tree is large. The record is written on a thread of its own.

mod builds;
mod local;
mod machine;
mod observe;
mod output;
mod record;
mod tree;

use crate::clock::{Clock, SystemClock};
use crate::exit;
use crate::programs::{
    End, Event, FACTS_FILE_VAR, Fact, Id, Judge, Left, Line, Looks, MAX_BYTES, Outcome,
    PARENT_ID_VAR, Place, Program, RECORD_VAR, RUN_ID_VAR, Reuse, Span, Start, Title, Unread, Used,
    Work, file_of, read,
};
use local::Local;
pub use local::{LocalFacts, local_file_of, read_local};
use machine::Machine;
pub use observe::{Observer, Observing};
pub use output::say;
use output::{Ends, Output};
use paddock_proc::{Looker, ProcessId, Supervised, TreeTotals, kill_tree, pass_on, program_name};
use record::Writer;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicU32, Ordering};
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
    pub parent: Option<Span>,
    /// The CI job.
    pub job: Option<Title>,
    /// How often the machine is looked at.
    pub sample: Duration,
    /// Whether a program may be named.
    pub listed: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    /// The key of the step's result.
    pub key: Option<KeyOf>,
    /// The command line, masked, for the file that stays on this machine ([`local_file_of`]). `None` in CI, and for every record that is sent.
    pub local: Option<String>,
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
    (code, format!("cannot run `{program}`: {e}"))
}

/// Measurement only.
pub fn mark(what: &str) {
    if std::env::var_os("LAUNCH_MARKS").is_some() {
        let now = SystemClock.now_micros();
        let from = ProcessId::of(std::process::id()).map_or(0, |p| p.started().as_micros());
        eprintln!("MARK {what} {}", now.saturating_sub(from) / 1000);
        if what == "finished" {
            use paddock_proc::usage::ProcessSource;
            let own = paddock_proc::usage::OsSource::default().cpu_sample(std::process::id());
            eprintln!("MARK own-cpu {}", own.map_or(0, |s| s.micros / 1000));
        }
    }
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
        output,
        ends,
        named,
        path,
        facts,
        local,
    } = ready;
    let clock = SystemClock;
    ends.give(&mut command);
    mark("prepared");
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
            writer.discard(&path);
            return Err(NotRun::NoStart(code, why));
        }
    };
    let place = |span: Span| Place {
        trace: record.trace.clone(),
        span,
        parent: record.parent.clone(),
        job: record.job.clone(),
        step: title.clone(),
    };
    let eyes = child.looker().zip(span).map(|(looker, span)| {
        let root = looker.root();
        writer.line(&first(place(span.clone()), named.clone(), root, work));
        Watcher {
            looker,
            program: named,
            place: place(span),
            sample: record.sample,
            listed: Arc::clone(&record.listed),
            printed: Arc::clone(&output) as Arc<dyn Printed>,
            facts,
            key: record.key,
            writer,
            local: record
                .local
                .and_then(|c| Local::start(&local, &c, clock.now_micros())),
        }
        .start()
    });
    mark("started");
    let mut turn = Turn {
        child: &mut child,
        stop: &mut *stop,
        limit: limit.map(|l| begun + l),
        by: By::Itself,
        kill_at: None,
    };
    let looped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| turn.wait()));
    let mut by = turn.by;
    let peeked = looped.ok().flatten();
    let took = begun.elapsed();
    mark("ended");
    let well = peeked.is_some_and(|s| s.success()) && by == By::Itself;
    let watched = eyes.as_ref().and_then(Watch::last_look);
    mark("last-look");
    let mut left: Vec<ProcessId> = Vec::new();
    let mut names = None;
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
        names = names_of(&left, well);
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
    // Whatever fails here, the output still has to come through.
    mark("let-go");
    let drained = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        output.drain(&mut by, &mut *stop)
    }));
    let through = drained.unwrap_or_else(|_| output.drain(&mut by, &mut || None));
    mark("drained");
    // While the step's own lines are stuck, one more would hold this process too.
    let tell = |what: &str| {
        if through {
            say(what);
        }
    };
    if let Some(names) = names {
        tell(&names);
    }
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
            tell(&format!("the record of this step is not whole: {why}"));
        }
    } else {
        tell("this step is not recorded: its process could not be looked at");
    }
    mark("finished");
    Ok(Ended { status, by })
}

/// What a step left running, for one line of the log: a reader sees why a program is there, or is gone.
fn names_of(left: &[ProcessId], well: bool) -> Option<String> {
    if left.is_empty() {
        return None;
    }
    let names: Vec<String> = left
        .iter()
        .map(|id| {
            let name = program_name(*id).unwrap_or_else(|| "?".into());
            format!("{name} ({})", id.pid())
        })
        .collect();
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

fn file_name(program: &str) -> &str {
    program.rsplit(['/', '\\']).next().unwrap_or(program)
}

/// The step's first line.
fn first(place: Place, program: Program, process: ProcessId, work: Work) -> Line {
    let event = Event::StepStart(Start { program, process }, work);
    Line {
        at: SystemClock.now_micros(),
        place,
        event,
    }
}

/// What a step needs of the disk to be recorded.
struct Files {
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

fn files(record: &Record, program: &str, span: &Span) -> Result<Files, String> {
    let path = file_of(&record.folder, &record.trace, span);
    Ok(Files {
        writer: Writer::start(record::make(&path)?)
            .map_err(|e| format!("no thread for its record: {e}"))?,
        named: Program::of(file_name(program), |p| (record.listed)(p)),
        facts: path.with_file_name(format!("facts-{}.clef", span.as_str())),
        local: local_file_of(&record.folder, &record.trace, span),
        path,
    })
}

/// What a recorded step needs before anything of it is touched.
struct Ready {
    writer: Writer,
    output: Arc<Output>,
    ends: Ends,
    named: Program,
    path: PathBuf,
    facts: PathBuf,
    local: PathBuf,
}

fn prepare(record: &Record, program: &str, span: Option<&Span>) -> Result<Ready, String> {
    let span = span.ok_or("this process cannot read its own start")?;
    let (output, ends) =
        Output::start().map_err(|e| format!("no pipe or thread for its output: {e}"))?;
    // Last, so that a step that is not recorded leaves no file behind.
    let f = files(record, program, span)?;
    Ok(Ready {
        writer: f.writer,
        output: Arc::new(output),
        ends,
        named: f.named,
        path: f.path,
        facts: f.facts,
        local: f.local,
    })
}

/// The span of this launcher's next step.
fn next_span(own: ProcessId) -> Span {
    static STEPS: AtomicU32 = AtomicU32::new(0);
    Span::step(own, STEPS.fetch_add(1, Ordering::SeqCst) + 1)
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

/// What a step has printed so far, as far as the looks need it.
trait Printed: Send + Sync {
    /// The bytes.
    fn bytes(&self) -> u64;
    /// What its lines say about a build.
    fn build(&self, listed: &dyn Fn(&str) -> bool) -> Option<crate::programs::Build>;
}

impl Printed for Output {
    fn bytes(&self) -> u64 {
        Output::bytes(self)
    }
    fn build(&self, listed: &dyn Fn(&str) -> bool) -> Option<crate::programs::Build> {
        self.builds.fact(listed)
    }
}

/// The thread that looks at the step's processes.
struct Watcher {
    looker: Looker,
    program: Program,
    /// The step's own place.
    place: Place,
    sample: Duration,
    listed: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    printed: Arc<dyn Printed>,
    facts: PathBuf,
    key: Option<KeyOf>,
    writer: Writer,
    local: Option<Local>,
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
                place: self.place.program(s.id, &s.parent),
                event: s.event,
            });
        }
    }

    fn watch(mut self, asked: &Receiver<Ask>) {
        let key = self.key.take().map(|of| {
            let (say, answer) = channel();
            // Without the thread there is no key.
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
            if let Some(local) = &mut self.local {
                local.look(SystemClock.now_micros(), &tree.known());
            }
            wait = LOOK.max(begun.elapsed() * LOOK_PART);
        };
        let (end, say) = finish;
        if let Some(key) = key.and_then(|k| k.recv_timeout(LAST_LINES / 2).ok().flatten()) {
            self.line(SystemClock.now_micros(), Event::Fact(Fact::Reuse(key)));
        }
        mark("key-there");
        self.take_facts();
        if let Some(build) = self.printed.build(&*self.listed) {
            self.line(SystemClock.now_micros(), Event::Fact(Fact::Build(build)));
        }
        let at = SystemClock.now_micros();
        let output = self.printed.bytes();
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
            output: self.printed.bytes(),
        });
        self.write(said);
    }

    /// The facts of the step's tools, and their file away.
    fn take_facts(&mut self) {
        let mut bytes = Vec::new();
        let most = u64::try_from(MAX_BYTES)
            .unwrap_or(u64::MAX)
            .saturating_add(1);
        let Ok(file) = std::fs::File::open(&self.facts) else {
            return;
        };
        if let Err(e) = file.take(most).read_to_end(&mut bytes) {
            say(&format!(
                "the facts of this step's tools cannot be read: {e}"
            ));
        }
        if bytes.len() > MAX_BYTES {
            say(&format!(
                "a tool wrote more than {MAX_BYTES} bytes of facts; what comes after them is not in the record"
            ));
        }
        let facts = read::read_facts(&bytes);
        self.writer.lost(facts.lost);
        let until = Instant::now() + LAST_LINES;
        for f in facts.facts {
            let line = f.at_place(self.place.clone());
            self.writer.fact(&line, until);
        }
        // It lies beside the record in the job's own folder; one that stays is cleared with it.
        let _ = std::fs::remove_file(&self.facts);
    }
}

#[cfg(test)]
mod tests;
