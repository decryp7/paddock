//! A CI step through the launcher ([`paddock_run::launch`]): `dev ci step -- <command>`, and every line of `dev ci run`.
//!
//! [`Recorder::here`] is the one place that says where a step's record goes and under which run. Without the switch, without a CI job
//! around it or with settings that cannot be read, a step runs exactly as a shell would run it.

use crate::ci_run::Records;
use crate::run_settings::Settings;
use crate::stop_signals::Told;
use clap::Args;
use paddock_run::boot;
use paddock_run::clock::{Clock, SystemClock};
use paddock_run::history::History;
use paddock_run::launch::{self, By, Ended, NotRun, Record, Step, Stop};
use paddock_run::mask::Secrets;
use paddock_run::program::Around;
use paddock_run::programs::{About, FileName, Id, Key, Made, MissReason, Reuse, ReuseAnswer, Slug, Span, Title, Unread, Version, Work};
use paddock_run::room::{self, Room};
use paddock_run::runner::room_for;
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
    /// The command and its arguments, as they are: no shell reads them.
    #[arg(last = true, required = true)]
    pub command: Vec<String>,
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
    fn here(get: &dyn Fn(&str) -> Option<String>, root: Option<&Path>) -> Option<Recorder> {
        if !launch::is_on(get) {
            return None;
        }
        match Recorder::of(get, root) {
            Ok(found) => found,
            Err(why) => {
                launch::say(&format!("this step is not recorded: {why}"));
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
                let (cfg, wrong) = boot::config_of(&Around::default(), get);
                let id = boot::run_id(get, &SystemClock, std::process::id());
                boot::session(cfg, &wrong, &id, "run")
            }),
            shared: var(get, "DEVKIT_RUN_DIR").is_ok(),
        }))
    }

    /// Waits for room before the job's first compile or test step. Each step is a process of its own, so a file beside the records says that
    /// one has waited. `None`: this one does not wait.
    fn room(&self, step: &str, work: Work, words: &[String], stopped: &dyn Fn() -> bool) -> Option<&'static Room> {
        let run = self.run.as_ref().filter(|r| !r.cfg.waited)?;
        let done = self.folder.with_extension(format!("{}.room", self.trace.as_str()));
        // The kind, or the command's own words: a whole-workspace Clippy step is of the kind `check`.
        if !(matches!(work, Work::Compile | Work::Test) || room::is_heavy(words)) || done.exists() {
            return None;
        }
        if !self.shared {
            launch::say("other jobs of this runner are seen only when they share a folder: none is named in DEVKIT_RUN_DIR");
        }
        let need = History::of_memory(&run.cfg.root).highest(&self.key(step));
        let room = room::once(|| room_for(run, step, need, stopped));
        if let Err(e) = std::fs::write(&done, "") {
            launch::say(&format!("the next step of this job looks for room again: {}: {e}", done.display()));
        }
        Some(room)
    }

    /// The name under which a step's memory is known on this runner.
    fn key(&self, step: &str) -> String {
        format!("{} / {step}", self.job.as_ref().map_or("", Title::as_str))
    }

    /// Keeps what a good compile or test step needed of the memory for its next run on this machine.
    fn learn(&self, step: &str, work: Work, ended: &Ended) {
        let good =
            matches!(work, Work::Compile | Work::Test | Work::Check) && ended.by == By::Itself && ended.status.is_some_and(|s| s.success());
        if let (Some(run), Some(bytes), true) = (&self.run, ended.peak.filter(|b| *b > 0), good)
            && let Err(e) = History::of_memory(&run.cfg.root).add(&self.key(step), bytes, SystemClock.now_secs())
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
    /// Runs `step` once there is room for it.
    fn waited(&self, mut step: Step, record: Record, stop: Stop<'_>) -> Result<Ended, NotRun> {
        let (title, work) = (step.title.as_str().to_string(), step.work);
        // A stop is told once, so one that comes during the wait is kept for the command.
        let (kept, asked) = (Cell::new(None), RefCell::new(stop));
        let next = || kept.take().or_else(|| (asked.borrow_mut())());
        if step.waited.is_none() {
            step.waited = self.room(&title, step.work, &[], &|| {
                kept.set(next());
                kept.get().is_some()
            });
            // A line of `ci run` is a shell's: no number of threads is put into it.
            if step.waited.is_some_and(|r| r.late.is_some()) {
                launch::say("threads unchanged: the command takes no number, or an unknown one");
            }
        }
        if step.waited.is_some() {
            step.command.env(room::PASSED_VAR, "1");
        }
        let ended = recorded(step, record, &mut || next())?;
        self.learn(&title, work, &ended);
        Ok(ended)
    }
}

impl Records for Recorder {
    fn run(&self, step: Step, argv: &[String], dir: &Path, stop: Stop<'_>) -> Result<Ended, NotRun> {
        let record = self.record(&step.title, argv.to_vec(), dir);
        self.waited(step, record, stop)
    }
}

fn recorded(step: Step, record: Record, stop: Stop<'_>) -> Result<Ended, NotRun> {
    #[expect(
        clippy::disallowed_methods,
        reason = "a step of a CI job: its record is sent, and the job log is its log"
    )]
    launch::run(step, Some(record), stop)
}

/// The files below `root` that `patterns` name, each with its size and checksum, or without them when they were not measured by `until`.
fn made(root: &Path, patterns: &[String], until: Instant) -> Vec<Made> {
    let mut files = Vec::new();
    for pattern in patterns {
        let found = crate::ci_host::kept_clone::glob_expand(root, pattern);
        if found.is_empty() {
            launch::say(&format!("this step made no file {pattern}"));
        }
        files.extend(found);
    }
    let sum = |file: &Path| -> Result<(u64, String), String> {
        let sha = crate::release_isolation::crates::sha256_file(file).map_err(|e| e.to_string())?;
        Ok((file.metadata().map_err(|e| e.to_string())?.len(), sha))
    };
    measured(files, sum, until)
}

/// Each of `files` with what `sum` says of it by `until`. A file that `sum` could not read, or has not read by then, is not measured.
fn measured(files: Vec<PathBuf>, sum: impl Fn(&Path) -> Result<(u64, String), String> + Send + 'static, until: Instant) -> Vec<Made> {
    let (say, answers) = std::sync::mpsc::channel();
    let asked = files.clone();
    // Left behind when a read takes too long: the process ends soon after.
    std::thread::spawn(move || {
        // per-item: each file is read once for its checksum
        for file in &asked {
            if say.send(sum(file)).is_err() {
                return;
            }
        }
    });
    let mut out = Vec::new();
    for file in &files {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let answer = answers.recv_timeout(until.saturating_duration_since(Instant::now()));
        let why = match &answer {
            Ok(Ok(_)) => None,
            Ok(Err(why)) => Some(why.clone()),
            Err(_) => Some("it was not read in time".into()),
        };
        if let Some(why) = why {
            launch::say(&format!("{} is not measured: {why}", file.display()));
        }
        let Some(name) = FileName::new(&name) else {
            launch::say(&format!("{} is not in the record: its name cannot stand in one", file.display()));
            continue;
        };
        let answer = answer.ok().and_then(Result::ok);
        out.push(Made {
            file: name,
            bytes: answer.as_ref().map(|(bytes, _)| *bytes).ok_or(Unread::Failed),
            sha256: answer.and_then(|(_, sha)| Key::new(&sha)).ok_or(Unread::Failed),
        });
    }
    out
}

/// [`Recorder::here`] for `ci run`, which finds its checkout itself.
pub fn records(get: &dyn Fn(&str) -> Option<String>, root: &Path) -> Option<Box<dyn Records>> {
    Some(Box::new(Recorder::here(get, Some(root))?))
}

/// What the job's environment says of the run: its commit, and what it is for when nobody said so (a landing, a trial, the nightly).
fn about(get: &dyn Fn(&str) -> Option<String>) -> About {
    let said = About::of(get, None, &Secrets::of(paddock_env::vars()));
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
    let out = crate::git_env::git()
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--verify", "HEAD^{tree}"])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let mut h = Sha256::new();
    let folder = dir.strip_prefix(root).unwrap_or(dir).to_string_lossy();
    let system = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let tree = String::from_utf8_lossy(&out.stdout);
    let parts = [tree.trim(), title.as_str(), &system, &folder];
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

/// `dev ci step`: the exit code of the command, whatever became of its record.
pub fn run(args: &StepArgs) -> i32 {
    let get = |name: &str| std::env::var(name).ok();
    let dir = std::env::current_dir().unwrap_or_default();
    let program = args.command.first().cloned().unwrap_or_default();
    let Some(recorder) = Recorder::here(&get, crate::ci_run::find_root(&dir).as_deref()) else {
        return bare(command_of(&args.command), &program);
    };
    let told = Told::listen();
    let title = Title::given(args.name.as_deref());
    let stopped = Cell::new(None);
    let room = recorder.room(title.as_str(), args.kind, &args.command, &|| {
        stopped.set(stopped.get().or_else(|| told.next()));
        stopped.get().is_some()
    });
    if let Some(signal) = stopped.get() {
        Told::end_by(signal);
        return paddock_run::exit::SIGNAL + signal;
    }
    let late = room.is_some_and(|r| r.late.is_some());
    let one = late.then(|| room::with_threads(&args.command, 1));
    if let Some(None) = one {
        launch::say("threads unchanged: the command takes no number, or an unknown one");
    }
    let argv = one.flatten().unwrap_or_else(|| args.command.clone());
    let mut step = Step::new(command_of(&argv), program.clone(), title, args.kind);
    step.waited = room;
    let mut record = recorder.record(&step.title, args.command.clone(), &dir);
    if !args.made.is_empty() {
        let (root, patterns) = (recorder.root.clone(), args.made.clone());
        record.made = Some(Box::new(move |until| made(&root, &patterns, until)));
    }
    match recorder.waited(step, record, &mut || told.next()) {
        Ok(ended) => {
            if let By::Stop(signal) = ended.by {
                Told::end_by(signal);
            }
            code_of(&ended)
        }
        Err(NotRun::Unrecorded(step, why)) => {
            launch::say(&format!("this step is not recorded: {why}"));
            bare(step.command, &program)
        }
        Err(NotRun::NoStart(code, why)) => {
            launch::say(&why);
            code
        }
    }
}

/// The code a shell reports for how a step ended.
fn code_of(ended: &Ended) -> i32 {
    let Some(status) = ended.status else { return 1 };
    #[cfg(unix)]
    let signal = std::os::unix::process::ExitStatusExt::signal(&status);
    #[cfg(not(unix))]
    let signal = None;
    paddock_run::exit::describe_exit(status.code(), signal).0
}

/// The command of `argv`. On Windows a bare name is looked up as the shell does it: `npm` is `npm.cmd`, which the system alone does not find.
fn command_of(argv: &[String]) -> Command {
    let (program, args) = argv.split_first().map_or(("", argv), |(p, a)| (p.as_str(), a));
    let found = cfg!(windows).then(|| {
        let env = |name: &str| std::env::var(name).ok();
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

/// See the Unix version. Windows cannot replace a process: this one waits, and leaves a Ctrl+C, which reaches both, to the command.
#[cfg(windows)]
fn bare(mut command: Command, program: &str) -> i32 {
    let _told = Told::listen();
    match command.status() {
        Ok(status) => status.code().unwrap_or(1),
        Err(e) => {
            let (code, why) = launch::no_start(program, &e);
            launch::say(&why);
            code
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::role::Role;
    use std::time::Duration;
    use super::*;

    /// A file whose checksum is not there in time is named, with no size and no checksum (ER-33).
    #[test]
    fn a_file_that_is_not_measured_in_time_says_so() {
        let (hold, held) = std::sync::mpsc::channel::<()>();
        let held = std::sync::Mutex::new(held);
        let files = vec![PathBuf::from("out/quick.bin"), PathBuf::from("out/slow.bin")];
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
        let shown: Vec<_> = got.iter().map(|m| (m.file.as_str(), m.bytes.is_ok(), m.sha256.is_ok())).collect();
        assert_eq!(shown, [("quick.bin", true, true), ("slow.bin", false, false)]);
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
