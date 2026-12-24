//! One shim run: decide, run the real tool with the same arguments and streams, report events.

use crate::boot::{self, env_get};
use crate::clock::{Clock, SystemClock};
use crate::exit::{self, describe_exit};
use crate::front::event::{RunEvent, Sinks};
use crate::front::project::{self, Project};
use crate::front::record::Typed;
use crate::front::resolve::{Own, PASSED_VAR, find_real};
use crate::front::settings;
use crate::front::sinks::{RunLogSink, StallReport};
use crate::hang::{HangWatch, Verdict};
use crate::launch::TURN;
use crate::log::Field;
use crate::mask::Secrets;
use crate::procs::OsProcs;
use crate::program::Around;
use crate::runner::{HELD_VAR, Stop, begin, held_by_procs, held_value};
use crate::session::{Request, Session};
use paddock_proc::{ProcessId, RunState, command, kill_tree, run_state, tree_progress};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The tools that have a shim. Adding one is adding its name here (open/closed).
pub const FRONTED: &[&str] = &["cargo", "npm", "npx", "node", "git", "playwright", "ng"];

/// The one argument with which an install starts a new copy under a tool's name, to see that it starts. An argument and not a
/// variable: a variable that stayed in an environment would turn every tool into nothing.
pub const CHECK_ARG: &str = "--devkit-front-check";
/// What it answers.
pub const CHECK_SAID: &str = "front: ok";

/// The default stall limit: a quarter of an hour of a tool tree using no CPU is unusual for a build; a long link or a network wait is
/// reported, never ended (observe-by-default).
const DEFAULT_STALL_SECS: u64 = 600;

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
    /// Run it supervised and report it.
    Supervise,
}

fn plan(opted_out: bool, switched_off: bool, nested: Option<&str>) -> Plan {
    // Three reasons, one outcome: the real tool runs at once with nothing taken or recorded.
    if switched_off || opted_out || nested.is_some() {
        Plan::Straight
    } else {
        Plan::Supervise
    }
}

/// Runs the shim for `tool` (called as `argv0`) with `args`: the exit code to leave with. `stop` is the caller's signal flags.
pub fn run(tool: &'static str, argv0: &OsStr, args: &[OsString], stop: Stop<'_>) -> i32 {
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
    let project = project::detect(&cwd, &|p| p.exists());
    let nested = held_by_procs(&OsProcs, held_value(&env_get).as_deref());
    match plan(project.opted_out, off(&env_get), nested.as_deref()) {
        Plan::Straight => straight(real_command(&real, args, &own)),
        Plan::Supervise => {
            // What the program that installed this folder told it of itself.
            let here = std::env::current_exe().map(|e| paddock_env::winpath::real_or_given(&e));
            let around = here
                .ok()
                .and_then(|e| e.parent().map(settings::read))
                .unwrap_or_default();
            let typed: Vec<String> = args
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            supervised(
                tool,
                &typed,
                real_command(&real, args, &own),
                &cwd,
                &project,
                &around,
                stop,
            )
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
            Ok(s) => describe_exit(s.code(), None).0,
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

fn stall_limit(get: &dyn Fn(&str) -> Option<String>) -> Option<Duration> {
    let secs = get("DEVKIT_FRONT_STALL")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(DEFAULT_STALL_SECS);
    (secs > 0).then(|| Duration::from_secs(secs))
}

fn supervised(
    tool: &'static str,
    typed: &[String],
    mut cmd: Command,
    cwd: &Path,
    project: &Project,
    around: &Around,
    stop: Stop<'_>,
) -> i32 {
    // git is no heavy step: what it starts (a hook) waits for room and is recorded as its own, and nothing about it is watched.
    let heavy = tool != "git";
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let run_id = boot::run_id(&boot::env_get, clock.as_ref(), std::process::id());
    let (cfg, warnings) = boot::config(around);
    let runs = cfg.runs_dir();
    // The shim is silent: the tool's own output is all the user sees.
    let say: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(|_: &str| {});
    let h: Session = boot::session_with(cfg, &warnings, &run_id, say);
    // The record names the tool and the project, never the arguments (ER-27).
    let req = Request {
        name: tool.into(),
        cwd: h.own(&crate::timefmt::oneline(&cwd.to_string_lossy())),
        cmdline: tool.into(),
        row: None,
    };
    let _mark = heavy.then(|| begin(&h, &req.name));
    let mut sinks = Sinks::new();
    sinks.add(Box::new(RunLogSink::new(
        &runs,
        Arc::clone(&clock),
        Arc::clone(&h.log),
        h.cfg.secrets.clone(),
    )));
    sinks.add(Box::new(StallReport::new(
        Box::new(|m| eprintln!("front: {m}")),
        Arc::clone(&h.log),
        h.cfg.secrets.clone(),
    )));

    cmd.env(crate::programs::RUN_ID_VAR, &run_id);
    if heavy {
        cmd.env(HELD_VAR, format!("{run_id}:{}", h.pid));
    }
    // No thread or job number is set: the tool uses its own default and the caller's variables reach it unchanged (ER-47).
    cmd.stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    #[cfg(unix)]
    {
        use std::io::IsTerminal;
        use std::os::unix::process::CommandExt;
        // A terminal user keeps Ctrl-C going straight to the tool; otherwise it has its own group so a stop reaches its whole tree.
        if heavy && !std::io::stdin().is_terminal() {
            #[expect(
                clippy::disallowed_methods,
                reason = "the shim waits for the tool and passes its stop on"
            )]
            cmd.process_group(0);
        }
    }
    let start_us = clock.now_micros();
    let t0 = Instant::now();
    let record = Typed::begin(&h, tool, typed, cwd);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            eprintln!(
                "front: cannot run {}: {e}. Next: check that the file is executable",
                cmd.get_program().display()
            );
            return if e.kind() == std::io::ErrorKind::NotFound {
                exit::NOT_FOUND
            } else {
                exit::NOT_RUNNABLE
            };
        }
    };
    sinks.emit(&RunEvent::Started {
        tool,
        project: &project.name,
        start_us,
    });
    h.log.info(
        "run.shim",
        "tool started",
        &[("ChildPid", Field::from(child.id()))],
    );
    let id = ProcessId::of(child.id());
    let end_on_stall =
        env_get("DEVKIT_FRONT_STALL_ACTION").is_some_and(|v| v.eq_ignore_ascii_case("end"));
    let limit = stall_limit(&env_get).filter(|_| heavy);
    let since = || u64::try_from(t0.elapsed().as_micros()).unwrap_or(u64::MAX);
    let mut watch = limit.zip(id).map(|(l, _)| HangWatch::new(l, since()));
    let (mut stopped, mut ended_by_stall, mut deadline) = (None, false, None::<Instant>);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) => {}
            Err(_) => break None,
        }
        if stopped.is_none()
            && let Some(code) = stop()
        {
            stopped = Some(code);
            if let Some(id) = id {
                let _ = kill_tree(id);
            }
            deadline = Some(Instant::now() + Duration::from_secs(10));
        }
        if stopped.is_none()
            && !ended_by_stall
            && let (Some(w), Some(id)) = (watch.as_mut(), id)
        {
            let now = since();
            // Nothing is piped, so the byte count stays 0: only the CPU time and I/O of the tool's tree can show life.
            if let Verdict::Hung(quiet) = w.observe(now, 0, || tree_progress(id)) {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "a production read after the event that settles it: the hang verdict means the whole stall window passed with no CPU, and a stop lasts until the tool is resumed, so the read follows the window instead of racing a change; it only excuses a paused tool (App Tamer) and any other state ends it, as before"
                )]
                let paused = run_state(id) == RunState::Stopped;
                if paused {
                    w.touch(now);
                } else {
                    sinks.emit(&RunEvent::Stalled {
                        tool,
                        project: &project.name,
                        quiet,
                        pid: child.id(),
                        ends: end_on_stall,
                    });
                    if end_on_stall {
                        ended_by_stall = true;
                        let _ = kill_tree(id);
                        deadline = Some(Instant::now() + Duration::from_secs(10));
                    } else {
                        // Reported once per limit, not once per poll.
                        w.touch(now);
                    }
                }
            }
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            let _ = child.kill();
            deadline = None;
        }
        std::thread::sleep(TURN);
    };
    let code = if let Some(c) = stopped {
        c
    } else if ended_by_stall {
        exit::HUNG
    } else if let Some(s) = status {
        #[cfg(unix)]
        let sig = std::os::unix::process::ExitStatusExt::signal(&s);
        #[cfg(not(unix))]
        let sig = None;
        describe_exit(s.code(), sig).0
    } else {
        1
    };
    if let Some(record) = record {
        record.end(code, t0.elapsed(), ended_by_stall);
    }
    sinks.emit(&RunEvent::Ended {
        tool,
        project: &project.name,
        start_us,
        duration: t0.elapsed(),
        code,
    });
    code
}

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
    fn the_plan_passes_straight_through_when_off_opted_out_or_nested() {
        assert_eq!(plan(false, false, None), Plan::Supervise);
        assert!(plan(true, false, None) == Plan::Straight);
        assert!(plan(false, true, None) == Plan::Straight);
        assert!(plan(false, false, Some("r:1")) == Plan::Straight);
    }

    #[test]
    fn the_stall_limit_has_a_default_and_zero_turns_it_off() {
        assert_eq!(stall_limit(&|_| None), Some(Duration::from_secs(600)));
        assert_eq!(stall_limit(&|_| Some("0".into())), None);
        assert_eq!(
            stall_limit(&|_| Some("5".into())),
            Some(Duration::from_secs(5))
        );
        assert_eq!(
            stall_limit(&|_| Some("x".into())),
            Some(Duration::from_secs(600))
        );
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
}
