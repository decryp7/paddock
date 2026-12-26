//! One typed command: find the real tool, take its place, and have it recorded beside.
//!
//! On Unix the front becomes the tool (`exec`), as rustup's proxies do: the same process, with the caller's group, terminal and signals, and
//! whoever waits for it sees how the tool itself ended. Windows has no such call: there the front waits for the tool in the same console and
//! leaves a Ctrl-C to it, which is what those proxies do there.

use crate::boot::{self, env_get, to_errors};
use crate::clock::SystemClock;
use crate::exit;
use crate::front::judge;
use crate::front::project;
use crate::front::record::{Beside, Ended, Gap, Typed};
use crate::front::resolve::{Own, PASSED_VAR, find_real};
use crate::front::settings;
use crate::log::Field;
use crate::mask::Secrets;
use crate::programs::{RECORD_VAR, RUN_ID_VAR};
use crate::runner::{HELD_VAR, begin, mark, part_of};
use crate::session::Session;
use paddock_env::command::attached_command;
use paddock_proc::ProcessId;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

/// The tools that have a shim. Adding one is adding its name here (open/closed).
pub const FRONTED: &[&str] = &[
    "cargo",
    "npm",
    "npx",
    "node",
    "git",
    "playwright",
    "ng",
    RUSTUP,
];

/// Its front only asks the command rules: a toolchain manager is no work to keep a record of.
const RUSTUP: &str = "rustup";

/// Whether a call of `tool` is put on record where the machine records.
pub fn records(tool: &str) -> bool {
    tool != RUSTUP
}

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
    // conformance: dropped-error — not known is the answer for a bare name too, and the shim is then found by its own file
    std::path::absolute(parent).ok()
}

/// What turns the record of the front off for a command in `cwd`; the front asks it, and so does the view that names the gaps.
pub(super) fn switched_off(
    cwd: &Path,
    get: &dyn Fn(&str) -> Option<String>,
    look: &dyn Fn(&Path) -> std::io::Result<()>,
) -> Option<String> {
    let off = get("DEVKIT_FRONT").is_some_and(|v| {
        matches!(
            v.to_ascii_lowercase().as_str(),
            "off" | "0" | "false" | "no"
        )
    });
    if off {
        return Some("DEVKIT_FRONT is set to off. Next: take that away".into());
    }
    match project::opted_out(cwd, look) {
        Ok(false) => None,
        Ok(true) => {
            Some("a file .devkit-front-off is in this project. Next: take that away".into())
        }
        // Somebody may have switched it off: what they typed is not written down then.
        Err(why) => Some(format!(
            "whether a file .devkit-front-off is in this project is not known: {why}. Next: make that readable"
        )),
    }
}

/// What the run does about the shim itself.
#[derive(Debug, PartialEq, Eq)]
enum Plan {
    /// Run the real tool at once: nothing is taken or recorded.
    Straight,
    /// Run it with a record beside it.
    Record,
}

/// `records` is asked last, and only where the answer counts: it can have something to say.
fn plan(switched_off: bool, nested: bool, records: &dyn Fn() -> bool) -> Plan {
    if switched_off || nested || !records() {
        Plan::Straight
    } else {
        Plan::Record
    }
}

/// `text` without the secrets this machine knows.
fn hidden(text: &str) -> String {
    Secrets::of(paddock_env::vars()).own(text).to_string()
}

/// This front, which must not be taken for the real tool: when it can't be told from it, nothing is started, since the front could start
/// itself again and again.
fn own(exe: std::io::Result<PathBuf>, argv0: &OsStr) -> Result<Own, String> {
    let exe = exe.map_err(|why| {
        format!(
            "this front does not know its own file, so it could start itself instead of the real tool: {why}. Next: run the tool by its full path, and install the front again"
        )
    })?;
    let passed = std::env::var_os(PASSED_VAR);
    Ok(Own::new(&exe, explicit_dir(argv0), passed.as_deref()))
}

/// Runs the shim for `tool` (called as `argv0`) with `args`: the exit code to leave with.
pub fn run(tool: &'static str, argv0: &OsStr, args: &[OsString]) -> i32 {
    if args == [OsStr::new(CHECK_ARG)] {
        println!("{CHECK_SAID}");
        return 0;
    }
    let own = match own(std::env::current_exe(), argv0) {
        Ok(own) => own,
        Err(why) => {
            to_errors(&hidden(&format!("front: `{tool}` was not started: {why}")));
            return exit::NOT_RUNNABLE;
        }
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    let real = match find_real(tool, &path, &own) {
        Ok(real) => real,
        Err(unsure) => {
            let looked: Vec<String> = std::env::split_paths(&path)
                .map(|d| d.display().to_string())
                .collect();
            let unsure: String = unsure.iter().map(|why| format!("; {why}")).collect();
            let why = format!(
                "front: no real `{tool}` found on PATH, only fronts of it or nothing in: {}{unsure}. Next: install {tool}, or put its folder on PATH after the shims folder",
                looked.join(", ")
            );
            to_errors(&hidden(&why));
            return exit::NOT_FOUND;
        }
    };
    let cwd = boot::here();
    // Before the switches below: they are about the record.
    let judged = judge::judge(tool, args, &cwd, &env_get);
    match judged {
        Ok(None) => {}
        Ok(Some(denial)) => {
            to_errors(&judge::refusal(tool, &denial));
            let folder = cwd.display().to_string();
            let what = [("Rule", &*denial.rule), ("Tool", tool), ("Folder", &folder)];
            note("a command rule refused a typed command", &what);
            return exit::NOT_ALLOWED;
        }
        Err(why) => {
            to_errors(&hidden(&judge::unjudged(tool, &why)));
            aside(move || {
                note("no command rule judged a typed command", &[("Error", &why)]);
            });
        }
    }
    let mut real = real_command(&real, argv0, args, &own);
    let unknown = std::cell::Cell::new(false);
    let recorded_here = || {
        boot::records(&env_get).unwrap_or_else(|why| {
            eprintln!(
                "{}",
                hidden(&format!(
                    "front: `{tool}` runs and is not recorded: {why}. Next: put that file right"
                ))
            );
            unknown.set(true);
            aside(move || note("a typed command is not recorded", &[("Error", &why)]));
            false
        })
    };
    let plan = plan(
        switched_off(&cwd, &env_get, &|p| p.metadata().map(drop)).is_some(),
        part_of(&env_get).is_some(),
        &|| records(tool) && recorded_here(),
    );
    if unknown.get() {
        // So nothing below it is recorded either, and no front there has to say it again.
        real.env(RECORD_VAR, "0");
    }
    if plan == Plan::Straight {
        return straight(real);
    }
    let run_id = boot::run_id(&env_get, &SystemClock, std::process::id());
    real.env(RUN_ID_VAR, &run_id);
    if let Some(mark) = is_step(tool).then(|| mark(&run_id)).flatten() {
        real.env(HELD_VAR, mark);
    }
    let typed = args.iter().map(|a| a.to_string_lossy().into_owned());
    let record = record_of(tool, typed.collect(), cwd, run_id.clone());
    recorded(real, record, move |why| missing(&run_id, why))
}

/// The call of the real tool: the caller's words, what else the caller left it, and which fronts it came through.
fn real_command(real: &Path, argv0: &OsStr, args: &[OsString], own: &Own) -> Command {
    let mut cmd = attached_command(real);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // The name as it was typed. A path is the front's own, and a tool that looks beside itself for its files would look there.
        if explicit_dir(argv0).is_none() {
            cmd.arg0(argv0);
        }
        crate::front::as_left::give_back(&mut cmd);
    }
    #[cfg(not(unix))]
    let _ = argv0;
    cmd.args(args).env(PASSED_VAR, own.passed());
    cmd
}

/// The line about a tool that didn't start.
fn cannot_run(cmd: &Command, why: &std::io::Error) -> String {
    let real = cmd.get_program().display();
    format!("front: cannot run {real}: {why}. Next: check that the file is executable")
}

/// The real tool with nothing in between. On Unix the shim becomes the tool (`exec`): the same process, signals and exit status.
fn straight(mut cmd: Command) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let e = cmd.exec();
        to_errors(&cannot_run(&cmd, &e));
        exit::NOT_RUNNABLE
    }
    #[cfg(not(unix))]
    {
        // A Ctrl-C goes to every program of the console, and what it means is the tool's to say. Only by a handler: the way that needs none is
        // handed on to the tool, which would then not hear it either.
        if let Err(e) = ctrlc::set_handler(|| {}) {
            eprintln!(
                "front: a Ctrl-C may end this front before {} has ended: {e}",
                cmd.get_program().display()
            );
        }
        match cmd.status() {
            Ok(s) => exit::describe_status(Some(s)).0,
            Err(e) => {
                to_errors(&cannot_run(&cmd, &e));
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

/// The session of a record: what the program that installed this folder told the front of itself, and the machine's settings.
fn session_of(run_id: &str) -> Session {
    let (around, wrong) = match std::env::current_exe() {
        Ok(exe) => {
            let exe = paddock_env::winpath::real_or_given(&exe);
            exe.parent().map(settings::read).unwrap_or_default()
        }
        Err(why) => (
            crate::program::Around::default(),
            Some(format!(
                "what the install wrote beside this program is not read, because its own place is not known: {why}"
            )),
        ),
    };
    let (cfg, mut warnings) = boot::config(&around);
    warnings.extend(wrong);
    // The front is silent: the tool's own output is all there is to see.
    boot::session_with(cfg, &warnings, run_id, Arc::new(|_: &str| {}))
}

/// Everything about the record of `tool args`, for the thread beside the command: the settings, the session, the note that it runs, the
/// record itself.
fn record_of(
    tool: &'static str,
    args: Vec<String>,
    cwd: PathBuf,
    run_id: String,
) -> impl FnOnce(&Receiver<Ended>) -> Result<(), Gap> + Send + 'static {
    // The process that was typed: on Unix the tool's own.
    let me = ProcessId::of(std::process::id());
    move |ended| {
        let me = me.ok_or("this process cannot be looked at")?;
        let h = session_of(&run_id);
        let _mark = is_step(tool).then(|| begin(&h, &tool.into()));
        let typed = Typed::begin(&h, tool, &args, &cwd, me)?;
        // Nobody sends an end when the front itself fails; then there is none to write.
        typed.end(&ended.recv().map_err(|_| "the front has stopped")?)
    }
}

/// Does `work` beside this process: a typed command does not wait for a line of ours, and on Unix the process stays one thread, without
/// which it gets no helper for its record. Without a helper it is waited for, a moment at most.
fn aside(work: impl FnOnce() + Clone + Send + 'static) {
    #[cfg(unix)]
    {
        let again = work.clone();
        if crate::front::helper::beside(move |_| again()).is_ok() {
            return;
        }
    }
    waited_for(work);
}

/// Does `work` on a thread, and waits a moment at most: a disk that does not answer must not hold a typed command.
fn waited_for(work: impl FnOnce() + Send + 'static) {
    #[expect(
        clippy::let_underscore_must_use,
        reason = "the work writes a line into a log; when it is late or fails there is no other place to say it, because the output belongs to the tool"
    )]
    let _ = crate::front::record::on_its_thread(work).recv_timeout(LAST_LINES);
}

/// Keeps in the troubleshooting log what the command rules did.
fn note(text: &'static str, fields: &[(&str, &str)]) {
    let h = session_of(&boot::run_id(&env_get, &SystemClock, std::process::id()));
    let fields: Vec<_> = fields
        .iter()
        .map(|(name, value)| (*name, Field::from(h.own(value))))
        .collect();
    h.log.warn("run.rules", text, &fields);
}

/// Keeps in the troubleshooting log that a typed command is not on record, or not whole, so that a view can say so.
fn missing(run_id: &str, gap: &Gap) {
    let h = session_of(run_id);
    let (source, text, why) = match gap {
        Gap::Missing(why) => (NOT_RECORDED, "a typed command is not on record", why),
        Gap::NoCode(why) => (
            NO_CODE,
            "a typed command is on record without its exit code",
            why,
        ),
    };
    h.log
        .warn(source, text, &[("Error", Field::from(h.own(why)))]);
}

/// The source of the log lines about typed commands that are not on record.
pub const NOT_RECORDED: &str = "run.front";
/// The source of the log lines about typed commands whose record lacks the exit code: on Linux before 6.15 that is every one.
pub const NO_CODE: &str = "run.front.code";

/// Runs `real` in this process's place, with `record` beside it; `gap` is told when the record is not whole. Returns only when `real` did not
/// start.
#[cfg(unix)]
fn recorded(
    real: Command,
    record: impl FnOnce(&Receiver<Ended>) -> Result<(), Gap> + Send + 'static,
    gap: impl FnOnce(&Gap) + Clone + Send + 'static,
) -> i32 {
    let begun = Instant::now();
    let without = gap.clone();
    let helped = crate::front::helper::beside(move |tool| {
        let beside = Beside::start(record);
        let how = tool.end();
        let took = begun.elapsed();
        let how = how
            .map(|status| exit::describe_status(Some(status)).0)
            .map_err(|why| why.to_string());
        beside.finish(Ended { how, took }, LAST_LINES, gap);
    });
    if let Err(why) = helped {
        let why = Gap::Missing(format!("no helper could be started: {why}"));
        waited_for(move || without(&why));
    }
    straight(real)
}

/// Runs `real` with `record` beside it, on a thread; `gap` is told when the record is not whole. The exit code.
#[cfg(not(unix))]
fn recorded(
    real: Command,
    record: impl FnOnce(&Receiver<Ended>) -> Result<(), Gap> + Send + 'static,
    gap: impl FnOnce(&Gap) + Send + 'static,
) -> i32 {
    crate::front::record::quiet_panics();
    let beside = Beside::start(record);
    let begun = Instant::now();
    let code = straight(real);
    let took = begun.elapsed();
    beside.finish(
        Ended {
            how: Ok(code),
            took,
        },
        LAST_LINES,
        gap,
    );
    code
}

/// What the end of a record may take. Beside a helper nobody waits for it; on Windows the caller does.
const LAST_LINES: Duration = Duration::from_millis(if cfg!(unix) { 30_000 } else { 100 });

#[cfg(test)]
mod tests {
    use super::*;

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
    fn a_front_that_does_not_know_its_own_file_starts_nothing() {
        let gone = std::io::Error::other("it was deleted");
        let why = own(Err(gone), OsStr::new("cargo")).err().unwrap();
        assert!(why.contains("it was deleted"), "{why}");
        let exe = std::env::current_exe();
        assert!(own(exe, OsStr::new("cargo")).is_ok(), "the control");
    }

    #[test]
    fn the_plan_passes_straight_through_when_off_opted_out_nested_or_without_records() {
        assert_eq!(plan(false, false, &|| true), Plan::Record);
        assert_eq!(plan(true, false, &|| true), Plan::Straight);
        assert_eq!(plan(false, true, &|| true), Plan::Straight);
        assert_eq!(plan(false, false, &|| false), Plan::Straight);
    }

    /// A test has several threads, and such a process gets no helper.
    #[cfg(unix)]
    #[test]
    fn a_command_that_gets_no_helper_is_kept_as_missing() {
        let (say, said) = std::sync::mpsc::channel();
        let gone = attached_command("/no/such/tool");
        let code = recorded(
            gone,
            |_| Ok(()),
            move |gap| {
                if let Gap::Missing(why) = gap {
                    say.send(why.clone()).unwrap();
                }
            },
        );
        assert_eq!(code, exit::NOT_RUNNABLE);
        let why = said.recv().unwrap();
        assert!(why.contains("no helper could be started"), "{why}");
        let (say, said) = std::sync::mpsc::channel();
        aside(move || say.send(()).unwrap());
        said.recv().unwrap();
    }

    #[test]
    fn the_switch_reads_off_in_any_case() {
        let off = |value: Option<&str>| {
            switched_off(Path::new("p"), &|_| value.map(String::from), &|_| {
                Err(std::io::ErrorKind::NotFound.into())
            })
            .is_some()
        };
        assert!(off(Some("OFF")));
        assert!(!off(Some("on")));
        assert!(!off(None));
    }

    #[test]
    fn an_explicit_path_names_the_shim_folder_and_a_bare_name_does_not() {
        assert!(explicit_dir(OsStr::new("cargo")).is_none());
        assert!(explicit_dir(OsStr::new("/x/shims/cargo")).is_some_and(|d| d.ends_with("shims")));
    }
}
