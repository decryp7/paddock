//! A CI step through the launcher ([`paddock_run::launch`]): `dev ci step -- <command>`, and every line of `dev ci run`.
//!
//! [`Recorder::here`] is the one place that says where a step's record goes and under which run. Without the switch, without a CI job
//! around it or with settings that cannot be read, a step runs exactly as a shell would run it.

mod beside;
pub(crate) mod looks;

use crate::child_env::Tell;
use crate::ci_run::Records;
use crate::run_settings::Settings;
use crate::stop_signals::Told;
pub use beside::Beside;
use clap::Args;
use looks::Looks;
use paddock_env::{There, there};
use paddock_run::boot;
use paddock_run::clock::SystemClock;
use paddock_run::launch::{self, By, Ended, NotRun, Record, Step, Stop};
use paddock_run::mask::Secrets;
use paddock_run::program::Around;
use paddock_run::programs::{
    About, Asked, FileName, Id, Key, Made, MissReason, Missing, Reuse, ReuseAnswer, Slug, Span, Title, Unread, Version, Work,
};
use paddock_run::room::{self, Admission, Asks};
use paddock_run::session::Session;
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;

/// `dev ci step`.
#[derive(Args, Debug)]
pub struct StepArgs {
    /// The step's name in the record; without one the record says that it has none. The command never stands in its place.
    #[arg(long)]
    pub name: Option<String>,
    /// What the step is for: setup, compile, test, check, installer or other.
    #[arg(long, value_parser = crate::ci_run::work, default_value = "other")]
    pub kind: Work,
    /// A file the command makes for others (an installer, a package), as a pattern from the repository's root: its name, size and SHA-256 go
    /// into the record once the command has ended well. May be given more than once.
    #[arg(long)]
    pub made: Vec<String>,
    /// Every test of the step must have looked at what it checks: when one could not, or nobody can tell, a success ends with 6 (not
    /// measured). Without it a step of the kind test only names them.
    #[arg(long)]
    pub must_look: bool,
    /// As --must-look, but this test (its name as nextest prints it inside the package) may say that it could not look, and why the machine
    /// can't show what it checks. The step then passes whatever reason the test gives: the page of the run is what shows a new one. When it
    /// doesn't say so, a note names it, so that it can leave the list. May be given more than once.
    #[arg(long, value_name = "TEST=WHY", value_parser = looks::MayNot::read)]
    pub may_not_look: Vec<looks::MayNot>,
    /// The system refuses the command what the rights of a file forbid, also where the job is root on Linux, which else may read and write every
    /// file. The tests of a lost right need it. The files stay root's. For a user, and on another system, it changes nothing.
    #[arg(long)]
    pub obey_file_rights: bool,
    /// A second command that runs at the same time as the first, as `<name>=<command>`: its words are parted at spaces, and no shell reads them.
    /// Both results count, each has a record of its own, a stop ends both, and what the second one prints comes after the first one's.
    #[arg(long, value_name = "NAME=COMMAND", value_parser = Beside::read, conflicts_with_all = ["made", "must_look", "may_not_look", "obey_file_rights"])]
    pub beside: Option<Beside>,
    /// The command and its arguments, as they are: no shell reads them.
    #[arg(last = true, required = true)]
    pub command: Vec<String>,
}

impl StepArgs {
    /// Whether a success counts only when the tests looked.
    fn must(&self) -> bool {
        self.must_look || !self.may_not_look.is_empty()
    }
}

/// Whether the steps of a job with this role wait for room. A run that goes first (a landing's, rule 54's) does not: it holds a runner
/// already, and full processors are usual there.
fn waits(role: super::role::Role) -> bool {
    !role.goes_first()
}

/// Where this job's steps are recorded.
struct Recorder {
    settings: Arc<Settings>,
    root: PathBuf,
    folder: PathBuf,
    trace: Id,
    parent: Option<Span>,
    job: Option<Title>,
    about: About,
    /// `run` of this machine, for the wait before the job's first compile or test step; `None`: a job that does not wait.
    run: Option<Session>,
    /// Whether the runner's settings name the folder in which its jobs wait in one line.
    shared: bool,
}

impl Recorder {
    /// The recorder of the job `get` describes, for the checkout at `root`. `None`: its steps are not recorded, and one line says why
    /// when the switch asked for it.
    fn here(get: &dyn Fn(&str) -> Option<String>, root: Option<&Path>, step: &str) -> Option<Recorder> {
        if !launch::is_on(get) {
            return None;
        }
        match Recorder::of(get, root) {
            Ok(found) => found,
            Err(why) => {
                launch::say(&format!("this step is not recorded: {why}"));
                // Also where the records are read, when the job says where that is.
                // conformance: dropped-error — it doesn't, and the line above has said why there is no record
                if let (Ok(temp), Ok(trace)) = (var(get, "RUNNER_TEMP"), trace(get)) {
                    let folder = Path::new(&temp).join(super::job_record::ARTIFACT_PREFIX);
                    if let Err(why) = launch::not_recorded(&folder, &trace, step, &why, &secrets()) {
                        launch::say(&why);
                    }
                }
                None
            }
        }
    }

    fn of(get: &dyn Fn(&str) -> Option<String>, root: Option<&Path>) -> Result<Option<Recorder>, String> {
        let root = root.ok_or("it runs outside a checkout")?;
        let settings = Settings::read(root)?;
        if !settings.enabled {
            return Ok(None);
        }
        Ok(Some(Recorder {
            settings: Arc::new(settings),
            root: root.to_path_buf(),
            folder: Path::new(&var(get, "RUNNER_TEMP")?).join(super::job_record::ARTIFACT_PREFIX),
            trace: trace(get)?,
            parent: launch::parent(get),
            job: Some(Title::given(Some(&var(get, "GITHUB_JOB")?))),
            about: about(get),
            run: waits(super::role::of_env(get)).then(|| {
                let (cfg, wrong) = boot::config_of(&Around::default(), get, secrets());
                let id = boot::run_id(get, &SystemClock, std::process::id());
                boot::session(cfg, &wrong, &id, "run")
            }),
            shared: var(get, "DEVKIT_RUN_DIR").is_ok(),
        }))
    }

    /// How the step `name` starts: the job's first compile or test step waits for room. Each step is a process of its own, so a file beside the
    /// records says that one has waited. `words` is its command; empty for a line of a shell, whose number of threads nobody changes.
    fn admit(&self, name: &str, work: Work, words: &[String], stopped: &dyn Fn() -> bool) -> Admission {
        let done = self.folder.with_extension(format!("{}.room", self.trace.as_str()));
        let asks = Asks {
            name,
            key: Some(&self.key(name)),
            work: Some(work),
            words,
            threads: None,
            // One that cannot be looked at costs one more look for room, never a step.
            settled: matches!(there(done.metadata()), There::Yes(_)),
            alone: (!self.shared).then_some("this runner's settings name no folder for its jobs in DEVKIT_RUN_DIR"),
        };
        let admission = Admission::of(self.run.as_ref(), &asks, stopped);
        if admission.has_looked()
            && let Err(e) = std::fs::write(&done, "")
        {
            launch::say(&format!("the next step of this job looks for room again: {}: {e}", done.display()));
        }
        if let Some(said) = admission.text() {
            launch::say(&said);
        }
        admission
    }

    /// The name under which a step's memory is known on this runner.
    fn key(&self, step: &str) -> String {
        format!("{} / {step}", self.job.as_ref().map_or("", Title::as_str))
    }

    /// Keeps what a good compile or test step needed of the memory for its next run on this machine.
    fn learn(&self, step: &str, work: Work, ended: &Ended) {
        let good =
            matches!(work, Work::Compile | Work::Test | Work::Check) && ended.by == By::Itself && ended.status.is_some_and(|s| s.success());
        if let (Some(run), true) = (&self.run, good)
            && let Err(e) = room::learn(run, &self.key(step), ended.peak)
        {
            launch::say(&format!("the memory this step needed is not kept: {e}"));
        }
    }

    /// The record of one step: `argv` runs in `dir`.
    fn record(&self, title: &Title, argv: Vec<String>, dir: &Path) -> Record {
        let settings = Arc::clone(&self.settings);
        let (root, title, dir) = (self.root.clone(), title.clone(), dir.to_path_buf());
        Record {
            folder: self.folder.clone(),
            trace: self.trace.clone(),
            parent: self.parent.clone(),
            job: self.job.clone(),
            sample: self.settings.sample,
            judge: Some(crate::run_step::limits(&self.settings)),
            listed: Arc::new(move |program| settings.kind_of(program).is_some()),
            key: Some(Box::new(move || tree_key(&root, &title, &argv, &dir))),
            // This record is sent to the server: it never has the command line (decision 1677 of 2026-12-23).
            local: None,
            about: self.about.clone(),
            made: None,
        }
    }
}

impl Recorder {
    /// Runs `step`, which may start now.
    fn admitted(&self, room: &Admission, mut step: Step, record: Record, stop: Stop<'_>) -> Result<Ended, NotRun> {
        let (title, work) = (step.title.as_str().to_string(), step.work);
        room.hand_on(&mut step.command);
        step.facts = room.facts();
        let ended = launched(step, Some(record), stop).map_err(|e| match e {
            // The step runs without a record: its reader is told so beside the records of the others. Where that fails too, the one
            // line in the step's log says both.
            NotRun::Unrecorded(step, why) => {
                let said = match launch::not_recorded(&self.folder, &self.trace, &title, &why, &secrets()) {
                    Ok(()) => why,
                    Err(also) => format!("{why}; {also}"),
                };
                NotRun::Unrecorded(step, said)
            }
            no_start => no_start,
        })?;
        self.learn(&title, work, &ended);
        Ok(ended)
    }
}

impl Records for Recorder {
    fn run(&self, step: Step, argv: &[String], dir: &Path, stop: Stop<'_>) -> Result<Ended, NotRun> {
        let record = self.record(&step.title, argv.to_vec(), dir);
        // A stop is told once, so one that comes during the wait is kept for the command.
        let (kept, asked) = (Cell::new(None), RefCell::new(stop));
        let next = || kept.take().or_else(|| (asked.borrow_mut())());
        let room = self.admit(step.title.as_str(), step.work, &[], &|| {
            kept.set(next());
            kept.get().is_some()
        });
        self.admitted(&room, step, record, &mut || next())
    }
}

/// Runs a step of a CI job through the launcher, without a record when it has none.
fn launched(step: Step, record: Option<Record>, stop: Stop<'_>) -> Result<Ended, NotRun> {
    #[expect(
        clippy::disallowed_methods,
        reason = "a step of a CI job: its record is sent, and the job log is its log"
    )]
    launch::run(step, record, stop)
}

/// The files below `root` that `patterns` name, each with its size and checksum, or without them when they were not measured by `until`; and
/// each pattern that names none. What a log says of it, the record says too (ER-33).
fn made(root: &Path, patterns: &[String], until: Instant) -> Vec<Made> {
    let (mut files, mut out) = (Vec::new(), Vec::new());
    for (n, pattern) in patterns.iter().enumerate() {
        // One that cannot stand in a record is named by its place among the patterns.
        let Some(asked) = Asked::new(pattern).or_else(|| Asked::new(&format!("pattern {}", n + 1))) else {
            continue;
        };
        let (found, unread) = crate::ci_host::kept_clone::glob_look(root, pattern);
        let why = if !unread.is_empty() {
            let unread = unread.join("; ");
            launch::say(&format!("whether this step made more of {pattern} is not measured: {unread}"));
            Some(Missing::Unread)
        } else if found.is_empty() {
            launch::say(&format!("this step made no file {pattern}"));
            Some(Missing::NotThere)
        } else {
            None
        };
        out.extend(why.map(|why| Made::Missed { asked: asked.clone(), why }));
        files.extend(found.into_iter().map(|file| (asked.clone(), file)));
    }
    let sum = |file: &Path| -> Sum {
        let sha = crate::release_isolation::crates::sha256_file(file).map_err(|e| e.to_string())?;
        Ok((file.metadata().map_err(|e| e.to_string())?.len(), sha))
    };
    out.extend(measured(files, sum, until));
    out
}

/// What `sum` said of one file.
type Sum = Result<(u64, String), String>;

/// The answer for each of `count` files, from `next`, which gives the place of a file with what was said of it, or `None` when it waited
/// long enough. A file without an answer stays `None`. The place goes with the answer: one that comes just after the wait for its file
/// still lands there, never at the next one.
fn gather(count: usize, mut next: impl FnMut() -> Option<(usize, Sum)>) -> Vec<Option<Sum>> {
    let mut got: Vec<Option<Sum>> = (0..count).map(|_| None).collect();
    while got.iter().any(Option::is_none) {
        let Some((place, sum)) = next() else { break };
        if let Some(slot) = got.get_mut(place) {
            *slot = Some(sum);
        }
    }
    got
}

/// Each of `files`, under the pattern that named it, with what `sum` says of it by `until`. A file that `sum` could not read, or has not
/// read by then, is not measured.
fn measured(files: Vec<(Asked, PathBuf)>, sum: impl Fn(&Path) -> Sum + Send + 'static, until: Instant) -> Vec<Made> {
    let (say, answers) = std::sync::mpsc::channel();
    let paths: Vec<PathBuf> = files.iter().map(|(_, file)| file.clone()).collect();
    // Left behind when a read takes too long: the process ends soon after.
    std::thread::spawn(move || {
        // per-item: each file is read once for its checksum
        for (place, file) in paths.iter().enumerate() {
            if say.send((place, sum(file))).is_err() {
                return;
            }
        }
    });
    let got = gather(files.len(), || {
        // clock: matter — checksums must not hold the job; one that is missing is said
        // conformance: dropped-error — "it was not read in time" below is this error
        answers.recv_timeout(until.saturating_duration_since(Instant::now())).ok()
    });
    let mut out = Vec::new();
    for ((asked, file), answer) in files.into_iter().zip(got) {
        let why = match &answer {
            Some(Ok(_)) => None,
            Some(Err(why)) => Some(why.clone()),
            None => Some("it was not read in time".into()),
        };
        if let Some(why) = why {
            launch::say(&format!("{} is not measured: {why}", file.display()));
        }
        let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let Some(name) = FileName::new(&name) else {
            launch::say(&format!("{} is not in the record: its name cannot stand in one", file.display()));
            out.push(Made::Missed {
                asked,
                why: Missing::NameRefused,
            });
            continue;
        };
        // conformance: dropped-error — said above
        let answer = answer.and_then(Result::ok);
        out.push(Made::File {
            file: name,
            bytes: answer.as_ref().map(|(bytes, _)| *bytes).ok_or(Unread::Failed),
            sha256: answer.and_then(|(_, sha)| Key::new(&sha)).ok_or(Unread::Failed),
        });
    }
    out
}

/// [`Recorder::here`] for `ci run`, which finds its checkout itself.
pub fn records(get: &dyn Fn(&str) -> Option<String>, root: &Path) -> Option<Box<dyn Records>> {
    Some(Box::new(Recorder::here(get, Some(root), "the lines of ci run")?))
}

/// Runs `phase`, the lines of a `ci run`, and then prints which of its tests could not look, as [`run`] does it for one command; the exit code
/// stays the phase's own. `phase` calls what it is given on the command of each line. Every phase of a CI job is asked, whatever its caller
/// says it is for (roadmap 1849). One without tests says nothing, unless the file can't be made: then it, too, says that the answer is not
/// known. `RUNNER_TEMP` tells a job; without it only a phase of the kind test is asked.
pub fn asking(kind: Work, get: &dyn Fn(&str) -> Option<String>, phase: &mut dyn FnMut(Tell<'_>) -> i32) -> i32 {
    let in_job = var(get, "RUNNER_TEMP").is_ok();
    let asked = StepArgs {
        name: None,
        kind: if in_job { Work::Test } else { kind },
        made: Vec::new(),
        must_look: false,
        may_not_look: Vec::new(),
        obey_file_rights: false,
        beside: None,
        command: Vec::new(),
    };
    let looks = Looks::of(&asked, get).unwrap_or_else(|why| {
        // It gives a code only to a step that must look.
        looks::cannot_ask(&why, asked.must());
        None
    });
    let code = phase(&|command| {
        if let Some(looks) = &looks {
            looks.tell(command);
        }
    });
    looks.map_or(code, |looks| looks.after(code))
}

/// What no line of a record may hold: a step of a job is a process of its own, whose environment is the job's.
fn secrets() -> Secrets {
    Secrets::of_process()
}

/// What the job's environment says of the run: its commit, and what it is for when nobody said so (a landing, a trial, the nightly).
fn about(get: &dyn Fn(&str) -> Option<String>) -> About {
    let said = About::of(get, None, &secrets());
    About {
        purpose: said.purpose.or_else(|| Title::new(super::role::of_env(get).name())),
        commit: get("GITHUB_SHA").and_then(|sha| Version::new(&sha)),
        ..said
    }
}

fn var(get: &dyn Fn(&str) -> Option<String>, name: &str) -> Result<String, String> {
    get(name).filter(|v| !v.is_empty()).ok_or_else(|| format!("{name} is not set"))
}

/// The id of a CI job's records, the same for every step of it.
pub fn trace(get: &dyn Fn(&str) -> Option<String>) -> Result<Id, String> {
    let (run, job) = (var(get, "GITHUB_RUN_ID")?, var(get, "GITHUB_JOB")?);
    // A server that numbers no attempts has one.
    let attempt = var(get, "GITHUB_RUN_ATTEMPT").unwrap_or_else(|_| "1".into());
    let text = format!("ci-{run}-{attempt}-{}", super::job_record::slug(&job));
    Id::new(&text).ok_or_else(|| format!("{text:?} is no id"))
}

/// What a step's result would be kept under if whole steps were reused: the checked out tree, the step, its command, its folder and the
/// system. Nothing is reused by it; two runs with one key say what a reuse would have saved.
fn tree_key(root: &Path, title: &Title, argv: &[String], dir: &Path) -> Option<Reuse> {
    let tree = match crate::git::Git::new(root).object_id("HEAD^{tree}") {
        Ok(tree) => tree?,
        Err(why) => {
            crate::log_text::eline(&format!("::warning::the tree this step ran on is not known: {why}"));
            return None;
        }
    };
    let mut h = Sha256::new();
    let folder = dir.strip_prefix(root).unwrap_or(dir).to_string_lossy();
    let system = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let parts = [tree.as_str(), title.as_str(), &system, &folder];
    // Each part with its length, so that two lists never read as one.
    for part in parts.into_iter().chain(argv.iter().map(String::as_str)) {
        h.update(part.len().to_le_bytes());
        h.update(part.as_bytes());
    }
    Some(Reuse {
        key: Key::new(&crate::input_hash::hex(&h.finalize()))?,
        kind: Slug::new("tree")?,
        answer: ReuseAnswer::Miss(MissReason::NoRecord),
    })
}

/// `dev ci step`: the exit code of the command, whatever became of its record. Without a record this process becomes the command.
pub fn run(args: &StepArgs) -> i32 {
    match &args.beside {
        Some(beside) => beside::run(args, beside),
        None => step(args, args.must()),
    }
}

/// The recorder of the step `name`, which runs in `dir`.
fn find_recorder(get: &dyn Fn(&str) -> Option<String>, dir: &Path, name: &str) -> Option<Recorder> {
    Recorder::here(get, crate::ci_run::find_root(dir).as_deref(), name)
}

/// Waits until the step may start; the signal that came meanwhile is the error.
fn room_or_stop(recorder: &Recorder, args: &StepArgs, title: &Title, told: &Told) -> Result<Admission, i32> {
    let stopped = Cell::new(None);
    let room = recorder.admit(title.as_str(), args.kind, &args.command, &|| {
        stopped.set(stopped.get().or_else(|| told.next()));
        stopped.get().is_some()
    });
    stopped.get().map_or(Ok(room), Err)
}

/// The same for a caller that goes on after the command: it gets the exit code in every case.
pub fn run_and_return(args: &StepArgs) -> i32 {
    step(args, true)
}

/// Runs the step; `wait` says whether this process has to be there after a command without a record.
fn step(args: &StepArgs, wait: bool) -> i32 {
    let get = crate::process_env::var;
    let dir = crate::log_text::or_warn(std::env::current_dir(), "the folder of this step is not known").unwrap_or_default();
    let held = |argv: &[String]| {
        if args.obey_file_rights {
            crate::child_env::obeying_file_rights(argv)
        } else {
            argv.to_vec()
        }
    };
    let program = held(&args.command).first().cloned().unwrap_or_default();
    let title = Title::given(args.name.as_deref());
    let looks = match Looks::of(args, &get) {
        Ok(looks) => looks,
        Err(why) => match looks::cannot_ask(&why, args.must()) {
            Some(code) => return code,
            None => None,
        },
    };
    let command = |argv: &[String]| {
        let mut command = command_of(&held(argv));
        if let Some(looks) = &looks {
            looks.tell(&mut command);
        }
        command
    };
    let after = |code| looks.as_ref().map_or(code, |looks| looks.after(code));
    let unrecorded = |command, told| unrecorded(command, &program, told, wait, &after);
    let Some(recorder) = find_recorder(&get, &dir, title.as_str()) else {
        return unrecorded(command(&args.command), None);
    };
    let told = Told::listen();
    let room = match room_or_stop(&recorder, args, &title, &told) {
        Ok(room) => room,
        Err(signal) => {
            Told::end_by(signal);
            return paddock_run::exit::SIGNAL + signal;
        }
    };
    let argv = room.words().unwrap_or(&args.command);
    let step = Step::new(command(argv), program.clone(), title, args.kind);
    let mut record = recorder.record(&step.title, args.command.clone(), &dir);
    if !args.made.is_empty() {
        let (root, patterns) = (recorder.root.clone(), args.made.clone());
        record.made = Some(Box::new(move |until| made(&root, &patterns, until)));
    }
    match recorder.admitted(&room, step, record, &mut || told.next()) {
        Ok(ended) => {
            if let By::Stop(signal) = ended.by {
                Told::end_by(signal);
            }
            after(code_of(&ended))
        }
        Err(NotRun::Unrecorded(step, why)) => {
            launch::say(&format!("this step is not recorded: {why}"));
            unrecorded(step.command, Some(told))
        }
        Err(NotRun::NoStart(code, why)) => {
            launch::say(&why);
            code
        }
    }
}

/// Runs a command that has no record. This process becomes it, and nobody is left to read which tests could not look: only a step that needs
/// the answer (`wait`) stays for the command's end, and `after` turns its code into the step's.
#[cfg_attr(not(unix), expect(unused_variables, reason = "only a Unix process can become its command"))]
fn unrecorded(command: Command, program: &str, told: Option<Told>, wait: bool, after: &dyn Fn(i32) -> i32) -> i32 {
    // One that came while the record was tried: the command has not started, so it never does.
    if let Some(signal) = told.as_ref().and_then(Told::next) {
        Told::end_by(signal);
        return paddock_run::exit::SIGNAL + signal;
    }
    #[cfg(unix)]
    if !wait {
        return bare(command, program);
    }
    after(waited(command, program, &told.unwrap_or_else(Told::listen)))
}

/// The code a shell reports for how a step ended; a step that the judge ended is hung, whatever its command left behind.
fn code_of(ended: &Ended) -> i32 {
    match ended.by {
        By::Judge(_) => paddock_run::exit::HUNG,
        _ => paddock_run::exit::describe_status(ended.status).0,
    }
}

/// The command of `argv`. On Windows a bare name is looked up as the shell does it: `npm` is `npm.cmd`, which the system alone does not find.
fn command_of(argv: &[String]) -> Command {
    let (program, args) = argv.split_first().map_or(("", argv), |(p, a)| (p.as_str(), a));
    let found = cfg!(windows).then(|| {
        let env = crate::process_env::var;
        let extensions = crate::pathfind::extensions(env("PATHEXT").as_deref());
        let bare = Path::new(program).extension().is_none() && !program.contains(['/', '\\']);
        bare.then(|| crate::pathfind::find_program(&env("PATH")?, program, true, &extensions))?
    });
    let mut command = match found.flatten() {
        Some(path) => paddock_proc::attached_command(path),
        None => paddock_proc::attached_command(program),
    };
    command.args(args);
    command
}

/// Runs the command with nothing around it: this process becomes it, so its signals, its output and its exit code are its own.
#[cfg(unix)]
fn bare(mut command: Command, program: &str) -> i32 {
    use std::os::unix::process::CommandExt;
    crate::tool_cache::release_self();
    let (code, why) = launch::no_start(program, &command.exec());
    launch::say(&why);
    code
}

/// Runs the command with nothing around it, and waits for its end. A stop is passed on to it, and then ends this process too; on Windows a
/// Ctrl+C reaches both and is left to the command. Windows can't replace a process, so there this is the way of every step without a record.
fn waited(mut command: Command, program: &str, told: &Told) -> i32 {
    let mut stopped = None;
    let ended = command.spawn().and_then(|mut child| {
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(status);
            }
            if let Some(signal) = told.next()
                && cfg!(unix)
            {
                stopped = stopped.or(Some(signal));
                pass_on(&child, signal);
            }
            std::thread::sleep(launch::TURN);
        }
    });
    if let Some(signal) = stopped {
        Told::end_by(signal);
    }
    match ended {
        Ok(status) => paddock_run::exit::describe_status(Some(status)).0,
        Err(e) => {
            let (code, why) = launch::no_start(program, &e);
            launch::say(&why);
            code
        }
    }
}

/// Passes `signal` on to a child that was not waited for yet, so that its number is still its own.
fn pass_on(child: &std::process::Child, signal: i32) {
    let reached = paddock_proc::ProcessId::of(child.id()).is_some_and(|id| paddock_proc::pass_on(id, signal).root);
    if !reached {
        launch::say(&format!("the stop {signal} did not reach the command of this step"));
    }
}

#[cfg(test)]
mod tests {
    use super::super::role::Role;
    use super::*;
    use std::time::Duration;

    /// The file that the command of [`unrecorded_child`] writes; set for that process alone.
    #[cfg(unix)]
    const RAN: &str = "PADDOCK_STEP_CHILD_RAN";
    /// Set when it stops itself before the command starts.
    #[cfg(unix)]
    const STOPPED: &str = "PADDOCK_STEP_CHILD_STOPPED";
    /// Set when its step has to look.
    #[cfg(unix)]
    const LOOKS: &str = "PADDOCK_STEP_CHILD_LOOKS";

    /// The child half of `a_step_stopped_before_it_starts_never_starts`: a process of its own, so the stop it raises reaches nobody else.
    #[cfg(unix)]
    #[test]
    fn unrecorded_child() {
        let Ok(ran) = std::env::var(RAN) else {
            return;
        };
        let told = Told::listen();
        if std::env::var_os(STOPPED).is_some() {
            // In this process alone, and it has come before this returns.
            signal_hook::low_level::raise(signal_hook::consts::SIGTERM).unwrap();
        }
        let command = command_of(&["sh", "-c", "echo ran > \"$0\"", &ran].map(String::from));
        let code = unrecorded(command, "sh", Some(told), std::env::var_os(LOOKS).is_some(), &|code| code);
        std::process::exit(code);
    }

    #[cfg(unix)]
    #[test]
    fn a_step_stopped_before_it_starts_never_starts() {
        use std::os::unix::process::ExitStatusExt;
        for (looks, stopped) in [(false, false), (false, true), (true, false), (true, true)] {
            let folder = tempfile::tempdir().unwrap();
            let ran = folder.path().join("ran");
            let mut child = crate::test_sleeper::this_test_alone_as_a_command("ci_runs::step::tests::unrecorded_child");
            child.env(RAN, &ran);
            if looks {
                child.env(LOOKS, "1");
            }
            if stopped {
                child.env(STOPPED, "1");
            }
            let out = child.output().unwrap();
            let when = format!("looks {looks}, stopped {stopped}: {out:?}");
            let written = std::fs::read_to_string(&ran).map_err(|e| e.kind());
            let wanted = if stopped {
                Err(std::io::ErrorKind::NotFound)
            } else {
                Ok("ran\n".into())
            };
            assert_eq!(written, wanted, "{when}");
            assert_eq!(out.status.signal(), stopped.then_some(signal_hook::consts::SIGTERM), "{when}");
        }
    }

    /// What its command left behind can look like a success; the step was hung.
    #[test]
    fn a_step_that_the_judge_ended_has_the_code_of_a_hung_one() {
        let ended = |by, status| {
            code_of(&Ended {
                status,
                by,
                quiet: None,
                peak: None,
                silent: false,
                took: Duration::ZERO,
            })
        };
        let well = Some(std::process::ExitStatus::default());
        let found = paddock_run::launch::Finding {
            what: Ok(paddock_run::programs::Judged::Silence),
            after: Duration::from_secs(1800),
        };
        assert_eq!(ended(By::Judge(found), well), paddock_run::exit::HUNG);
        assert_eq!(ended(By::Itself, well), 0);
    }

    /// A file whose checksum is not there in time is named, with no size and no checksum (ER-33).
    #[test]
    fn a_file_that_is_not_measured_in_time_says_so() {
        let (hold, held) = std::sync::mpsc::channel::<()>();
        let held = std::sync::Mutex::new(held);
        let asked = Asked::new("out/*.bin").unwrap();
        let files = ["out/quick.bin", "out/slow.bin"]
            .map(|f| (asked.clone(), PathBuf::from(f)))
            .to_vec();
        let got = measured(
            files,
            move |file| {
                if file.ends_with("slow.bin") {
                    // Until the test is over.
                    let _ = held.lock().map(|h| h.recv());
                }
                Ok((3, "ab".repeat(32)))
            },
            Instant::now() + paddock_testkit::HANG_GUARD.min(Duration::from_millis(200)),
        );
        drop(hold);
        let shown: Vec<_> = got
            .iter()
            .map(|m| match m {
                Made::File { file, bytes, sha256 } => (file.as_str(), bytes.is_ok(), sha256.is_ok()),
                Made::Missed { .. } => ("missed", false, false),
            })
            .collect();
        assert_eq!(shown, [("quick.bin", true, true), ("slow.bin", false, false)]);
    }

    /// A step whose record cannot be made runs without one, and is named beside the records of the others.
    #[test]
    fn a_step_whose_record_cannot_be_made_is_named_beside_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(
            root.join("docs/runs.toml"),
            include_str!("../../tests/fixtures/sample-repo/docs/runs.toml"),
        )
        .unwrap();
        let temp = dir.path().to_string_lossy().into_owned();
        let home = paddock_testkit::home_env(&dir.path().join("home"));
        let get = move |name: &str| match name {
            "RUNNER_TEMP" => Some(temp.clone()),
            "GITHUB_RUN_ID" => Some("3".to_string()),
            "GITHUB_JOB" => Some("parts".to_string()),
            _ => home.get(name).cloned(),
        };
        let mut recorder = Recorder::of(&get, Some(&root)).unwrap().unwrap();
        recorder.run = None;
        let title = Title::given(Some("Test the parts"));
        let mut record = recorder.record(&title, Vec::new(), &root);
        std::fs::write(dir.path().join("taken"), "").unwrap();
        record.folder = dir.path().join("taken/records");
        let mut command = crate::git_env::git();
        command.arg("--version");
        let step = Step::new(command, "git", title, Work::Test);
        let room = Admission::default();
        assert!(matches!(
            recorder.admitted(&room, step, record, &mut || None),
            Err(NotRun::Unrecorded(..))
        ));
        let run = paddock_run::programs::read::read_folder(&recorder.folder, &recorder.trace).unwrap();
        let missing = run.parts().1;
        assert!(missing.len() == 1 && missing[0].contains("Test the parts"), "{missing:?}");
    }

    /// An answer lands at the file it is for, also when the one before it never came; after a wait that ran out, nothing is taken.
    #[test]
    fn an_answer_lands_at_its_own_file_and_at_no_other() {
        let got = |said: Vec<Option<(usize, Sum)>>| -> Vec<Option<u64>> {
            let mut said = said.into_iter();
            let got = gather(3, move || said.next().flatten());
            got.into_iter().map(|a| a.and_then(Result::ok).map(|s| s.0)).collect()
        };
        let sum = |place: usize, size| Some((place, Ok((size, "ab".repeat(32)))));
        assert_eq!(got(vec![sum(1, 2), None]), [None, Some(2), None], "file 0 never answered");
        assert_eq!(
            got(vec![None, sum(0, 1), sum(1, 2)]),
            [None, None, None],
            "what comes after the limit"
        );
        assert_eq!(got(vec![sum(2, 3), sum(0, 1), sum(1, 2)]), [Some(1), Some(2), Some(3)]);
    }

    /// What was asked for and is not in the record leaves a fact that says so, not only a line in the log.
    #[cfg(unix)]
    #[test]
    fn a_pattern_without_a_file_and_a_refused_name_are_in_the_record() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("out")).unwrap();
        std::fs::write(dir.path().join("out/a#b.bin"), "x").unwrap();
        std::fs::write(dir.path().join("out/plain"), "x").unwrap();
        // A path that no system can look at, and a file where a folder would have to be.
        let patterns = ["out/*.bin", "out/none-*", "out/\0/*", "out/plain/*"].map(String::from);
        let got = made(dir.path(), &patterns, Instant::now() + paddock_testkit::HANG_GUARD);
        let missed = |asked: &str, why| Made::Missed {
            asked: Asked::new(asked).unwrap(),
            why,
        };
        assert_eq!(
            got,
            [
                missed("out/none-*", Missing::NotThere),
                missed("pattern 3", Missing::Unread),
                missed("out/plain/*", Missing::NotThere),
                missed("out/*.bin", Missing::NameRefused)
            ]
        );
    }

    /// One folder that cannot be read costs what is in it, and not the files that were found beside it.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_read_costs_no_file_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("a")).unwrap();
        std::fs::write(dir.path().join("a/x.bin"), "x").unwrap();
        // A link to itself: nobody can look below it, root neither.
        std::os::unix::fs::symlink("b", dir.path().join("b")).unwrap();
        let until = Instant::now() + paddock_testkit::HANG_GUARD;
        for pattern in ["*/*.bin", "*/x.bin"] {
            let got = made(dir.path(), &[pattern.to_string()], until);
            assert_eq!(got.len(), 2, "{got:?}");
            assert!(matches!(&got[0], Made::Missed { why: Missing::Unread, .. }), "{got:?}");
            assert!(!matches!(&got[1], Made::Missed { .. }), "{got:?}");
            let why = crate::ci_host::kept_clone::glob_expand(dir.path(), pattern).unwrap_err();
            assert!(why.contains(&dir.path().join("b").display().to_string()), "{why}");
        }
    }

    /// A run that goes before others holds its runners already, and full processors are usual there.
    #[test]
    fn the_runs_that_go_first_do_not_wait() {
        for (role, waits_there) in [
            (Role::Landing, false),
            (Role::Rule54, false),
            (Role::Trial, true),
            (Role::Main, true),
        ] {
            assert_eq!(waits(role), waits_there, "{}", role.name());
        }
    }
}
