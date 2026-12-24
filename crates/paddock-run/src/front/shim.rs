//! One typed command: find the real tool, run it through the launcher ([`crate::launch`]) with the same arguments and streams, and record it
//! beside.

use crate::boot::{self, env_get};
use crate::clock::SystemClock;
use crate::exit;
use crate::front::project;
use crate::front::record::{self, Beside, Ended, Typed};
use crate::front::resolve::{Own, PASSED_VAR, find_real};
use crate::front::settings;
use crate::launch::{self, By, NotRun, Step};
use crate::mask::Secrets;
use crate::procs::OsProcs;
use crate::program::Signals;
use crate::programs::{RUN_ID_VAR, Title, Work};
use crate::runner::{HELD_VAR, begin, each_once, held_by_procs, held_value};
use paddock_proc::command;
use std::ffi::{OsStr, OsString};
use std::io::{IsTerminal, Write as _};
use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(not(unix))]
use std::process::Stdio;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Instant;

/// The tools that have a shim. Adding one is adding its name here (open/closed).
pub const FRONTED: &[&str] = &["cargo", "npm", "npx", "node", "git", "playwright", "ng"];

/// The one argument with which an install starts a new copy under a tool's name, to see that it starts. An argument and not a
/// variable: a variable that stayed in an environment would turn every tool into nothing.
pub const CHECK_ARG: &str = "--devkit-front-check";
/// What it answers.
pub const CHECK_SAID: &str = "front: ok";

/// The tool a program was called as (`/x/shims/cargo`, `cargo.exe`, `cargo`), when it is one that has a shim.
pub fn called_as(argv0: Option<&OsStr>) -> Option<&'static str> {
    let stem = Path::new(argv0?).file_stem()?.to_str()?;
    FRONTED
        .iter()
        .copied()
        .find(|n| n.eq_ignore_ascii_case(stem))
}

/// The folder a program was started from when its path was explicit (a bare name came through `PATH`: unknown).
fn explicit_dir(argv0: &OsStr) -> Option<PathBuf> {
    let p = Path::new(argv0);
    let parent = p.parent().filter(|d| !d.as_os_str().is_empty())?;
    std::path::absolute(parent).ok()
}

fn off(get: &dyn Fn(&str) -> Option<String>) -> bool {
    get("DEVKIT_FRONT").is_some_and(|v| {
        matches!(
            v.to_ascii_lowercase().as_str(),
            "off" | "0" | "false" | "no"
        )
    })
}

/// What the run does about the shim itself.
#[derive(Debug, PartialEq, Eq)]
enum Plan {
    /// Run the real tool at once: nothing is taken or recorded.
    Straight,
    /// Run it through the launcher and record it.
    Record,
}

fn plan(opted_out: bool, switched_off: bool, nested: Option<&str>) -> Plan {
    // Three reasons, one outcome: the real tool runs at once with nothing taken or recorded.
    if switched_off || opted_out || nested.is_some() {
        Plan::Straight
    } else {
        Plan::Record
    }
}

/// Runs the shim for `tool` (called as `argv0`) with `args`: the exit code to leave with.
pub fn run(tool: &'static str, argv0: &OsStr, args: &[OsString]) -> i32 {
    if args == [OsStr::new(CHECK_ARG)] {
        println!("{CHECK_SAID}");
        return 0;
    }
    let own = Own::new(
        &std::env::current_exe().unwrap_or_default(),
        explicit_dir(argv0),
        std::env::var_os(PASSED_VAR).as_deref(),
    );
    let path = std::env::var_os("PATH").unwrap_or_default();
    let Some(real) = find_real(tool, &path, &own) else {
        let looked: Vec<String> = std::env::split_paths(&path)
            .map(|d| d.display().to_string())
            .collect();
        let why = format!(
            "front: no real `{tool}` found on PATH, only fronts of it or nothing in: {}. Next: install {tool}, or put its folder on PATH after the shims folder",
            looked.join(", ")
        );
        eprintln!("{}", Secrets::of(paddock_env::vars()).own(&why));
        return exit::NOT_FOUND;
    };
    let cwd = std::env::current_dir().unwrap_or_default();
    let opted_out = project::opted_out(&cwd, &|p| p.exists());
    let nested = held_by_procs(&OsProcs, held_value(&env_get).as_deref());
    let real = real_command(&real, args, &own);
    // A rule that refuses a command (part 6b) is asked here, before anything starts. A refusal is an answer and ends the front with its own
    // code and a next step. A rule that cannot be asked is a fault of ours like one of the record, and lets the command run.
    match plan(opted_out, off(&env_get), nested.as_deref()) {
        Plan::Straight => straight(real),
        Plan::Record => {
            let typed = args.iter().map(|a| a.to_string_lossy().into_owned());
            let run_id = boot::run_id(&env_get, &SystemClock, std::process::id());
            let record = record_of(tool, typed.collect(), cwd, run_id.clone());
            let (code, recorded) = recorded(tool, real, &run_id, record, &Signals::hear());
            // Only to a person: a program that reads the errors finds what the tool wrote and nothing else.
            if let Err(why) = recorded
                && std::io::stderr().is_terminal()
            {
                // One that cannot be written is no reason to fail either.
                let _ = writeln!(std::io::stderr(), "{}", record::unrecorded(tool, &why));
            }
            code
        }
    }
}

/// The call of the real tool: the caller's words, and which fronts it came through.
fn real_command(real: &Path, args: &[OsString], own: &Own) -> Command {
    let mut cmd = command(real);
    cmd.args(args).env(PASSED_VAR, own.passed());
    cmd
}

/// The real tool with nothing in between. On Unix the shim becomes the tool (`exec`): the same process, signals and exit status.
fn straight(mut cmd: Command) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let e = cmd.exec();
        eprintln!(
            "front: cannot run {}: {e}. Next: check that the file is executable",
            cmd.get_program().display()
        );
        exit::NOT_RUNNABLE
    }
    #[cfg(not(unix))]
    {
        cmd.stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        match cmd.status() {
            Ok(s) => exit::describe_status(Some(s)).0,
            Err(e) => {
                eprintln!(
                    "front: cannot run {}: {e}. Next: check that the file is executable",
                    cmd.get_program().display()
                );
                exit::NOT_RUNNABLE
            }
        }
    }
}

/// Whether `tool` is a step that others wait for and that is shown while it runs. git is none: what it starts (a hook) waits for room and is
/// recorded as its own.
fn is_step(tool: &str) -> bool {
    tool != "git"
}

/// Everything about the record of `tool args`, for the thread beside the command: the settings, the session, the note that it runs, the
/// record itself.
fn record_of(
    tool: &'static str,
    args: Vec<String>,
    cwd: PathBuf,
    run_id: String,
) -> impl FnOnce(&Receiver<Ended>) -> Result<(), String> + Send + 'static {
    move |ended| {
        // What the program that installed this folder told it of itself.
        let here = std::env::current_exe().map(|e| paddock_env::winpath::real_or_given(&e));
        let around = here
            .ok()
            .and_then(|e| e.parent().map(settings::read))
            .unwrap_or_default();
        let (cfg, warnings) = boot::config(&around);
        // The front is silent: the tool's own output is all there is to see.
        let h = boot::session_with(cfg, &warnings, &run_id, Arc::new(|_: &str| {}));
        let _mark = is_step(tool).then(|| begin(&h, &tool.into()));
        let typed = Typed::begin(&h, tool, &args, &cwd);
        // Nobody sends an end when the front itself fails; then there is none to write.
        let end = ended.recv().map_err(|_| "the front has stopped")?;
        typed?.map_or(Ok(()), |typed| typed.end(&end))
    }
}

/// Runs `command` through the launcher, with `record` beside it: the exit code, and why it is not on record. The command waits for nothing
/// of the record before it starts.
fn recorded(
    tool: &str,
    mut command: Command,
    run_id: &str,
    record: impl FnOnce(&Receiver<Ended>) -> Result<(), String> + Send + 'static,
    signals: &Signals,
) -> (i32, Result<(), String>) {
    record::quiet_panics();
    let beside = Beside::start(record);
    command.env(RUN_ID_VAR, run_id);
    if is_step(tool) {
        command.env(HELD_VAR, format!("{run_id}:{}", std::process::id()));
    }
    let terminal = std::io::stdin().is_terminal();
    let program = command.get_program().display().to_string();
    let step = Step {
        target: None,
        // In the group the terminal talks to when there is one. git always: it is short, and a group of its own costs it more than it gives.
        at_terminal: terminal || !is_step(tool),
        ..Step::new(command, program, Title::given(None), Work::Other)
    };
    // A Ctrl-C at a terminal goes to the tool as well, and what it means is the tool's to say: an editor under `git commit` goes on.
    let stop = || match terminal {
        true => signals.code_but_for_ctrl_c(),
        false => signals.code(),
    };
    let begun = Instant::now();
    let ran = launch::run(
        step,
        None,
        &mut each_once(&stop, || signals.further(), |_| {}),
    );
    let code = match ran {
        Ok(ended) => match ended.by {
            By::Stop(signal) => exit::SIGNAL + signal,
            _ => exit::describe_status(ended.status).0,
        },
        Err(NotRun::NoStart(code, why)) => {
            eprintln!("front: {why}. Next: check that the file is executable");
            code
        }
        // The launcher failed before it began: the tool runs without it.
        Err(NotRun::Unrecorded(step, _)) => straight(step.command),
    };
    let took = begun.elapsed();
    (code, beside.finish(Ended { code, took }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn a_program_is_a_shim_by_the_name_it_was_called_as() {
        assert_eq!(called_as(Some(OsStr::new("/x/shims/cargo"))), Some("cargo"));
        assert_eq!(called_as(Some(OsStr::new("npm.exe"))), Some("npm"));
        assert_eq!(called_as(Some(OsStr::new("NPX.EXE"))), Some("npx"));
        assert_eq!(called_as(Some(OsStr::new("run"))), None);
        assert_eq!(called_as(Some(OsStr::new("cargo-nextest"))), None);
        assert_eq!(called_as(None), None);
    }

    #[test]
    fn the_plan_passes_straight_through_when_off_opted_out_or_nested() {
        assert_eq!(plan(false, false, None), Plan::Record);
        assert!(plan(true, false, None) == Plan::Straight);
        assert!(plan(false, true, None) == Plan::Straight);
        assert!(plan(false, false, Some("r:1")) == Plan::Straight);
    }

    #[test]
    fn the_switch_reads_off_in_any_case() {
        assert!(off(&|_| Some("OFF".into())));
        assert!(!off(&|_| Some("on".into())));
        assert!(!off(&|_| None));
    }

    #[test]
    fn an_explicit_path_names_the_shim_folder_and_a_bare_name_does_not() {
        assert!(explicit_dir(OsStr::new("cargo")).is_none());
        assert!(explicit_dir(OsStr::new("/x/shims/cargo")).is_some_and(|d| d.ends_with("shims")));
    }

    /// Runs `sh -c script` with `record` beside it: the exit code, what it wrote into its file, and why it is not on record.
    #[cfg(unix)]
    fn ran(
        script: &str,
        record: impl FnOnce(&Receiver<Ended>) -> Result<(), String> + Send + 'static,
    ) -> (i32, String, Result<(), String>) {
        let dir = tempfile::tempdir().unwrap();
        let mut real = command("sh");
        real.args(["-c", script]).current_dir(dir.path());
        let (code, why) = recorded("cargo", real, "run-1", record, &Signals::hear());
        let said = std::fs::read_to_string(dir.path().join("said")).unwrap_or_default();
        (code, said, why)
    }

    /// Whatever happens to the record, the command starts, and its own exit code comes back.
    #[cfg(unix)]
    #[test]
    fn a_record_that_panics_or_never_answers_costs_the_command_nothing() {
        static SAID: AtomicBool = AtomicBool::new(false);
        let others = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let here = std::thread::current().name() == Some(record::THREAD);
            SAID.fetch_or(here, Ordering::SeqCst);
            others(info);
        }));
        let script = "echo it ran > said; exit 7";
        let (code, said, why) = ran(script, |_| panic!("the test's own panic"));
        assert_eq!((code, said.as_str()), (7, "it ran\n"));
        assert!(why.unwrap_err().contains("failed"));
        // Only once the command has ended: then the panic is at the end of the record.
        let (code, said, why) = ran(script, |ended| {
            let _ = ended.recv();
            panic!("the test's own panic")
        });
        assert_eq!((code, said.as_str()), (7, "it ran\n"));
        assert!(why.is_err());
        // The words of a panic are for who mends it, not for who reads what the command wrote.
        assert!(!SAID.load(Ordering::SeqCst));
        let (answer, asked) = std::sync::mpsc::channel::<()>();
        let (code, said, why) = ran(script, move |_| {
            let _ = asked.recv();
            Ok(())
        });
        assert_eq!((code, said.as_str()), (7, "it ran\n"));
        assert!(why.unwrap_err().contains("does not answer"));
        drop(answer);
        // The control: a record that is made hears the end.
        let (code, _, why) = ran(script, |ended| match ended.recv() {
            Ok(end) if end.code == 7 => Ok(()),
            _ => Err("another end".into()),
        });
        assert_eq!((code, why), (7, Ok(())));
    }

    #[test]
    fn a_person_reads_what_is_missing_and_what_to_do() {
        let said = record::unrecorded("cargo", "the disk of the run logs does not answer");
        assert!(
            said.contains("`cargo` ran as usual") && said.contains("Next: "),
            "{said}"
        );
    }
}
