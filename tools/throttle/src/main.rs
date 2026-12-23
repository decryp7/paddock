//! The `throttle` program: arguments and environment in, ports wired to the real clock, process table and load.

use paddock_throttle::boot::{self, env_get};
use paddock_throttle::cli::{self, Cli, USAGE};
use paddock_throttle::clock::{Clock, SystemClock};
use paddock_throttle::exit::{self, process_exit};
use paddock_throttle::lock::{Request, Throttle};
use paddock_throttle::runner::{RunOpts, announce, run};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Stop flags: (interrupt, terminate, hangup).
fn stop_flags() -> (Arc<AtomicBool>, Arc<AtomicBool>, Arc<AtomicBool>) {
    let (int, term, hup) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    #[cfg(unix)]
    {
        use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
        let _ = signal_hook::flag::register(SIGINT, Arc::clone(&int));
        let _ = signal_hook::flag::register(SIGTERM, Arc::clone(&term));
        let _ = signal_hook::flag::register(SIGHUP, Arc::clone(&hup));
    }
    #[cfg(windows)]
    {
        let i = Arc::clone(&int);
        let _ = ctrlc::set_handler(move || i.store(true, Ordering::SeqCst));
    }
    (int, term, hup)
}

fn main() {
    let code = real_main();
    // The full 32 bits on Windows (NTSTATUS), the low byte (never a false success) elsewhere.
    std::process::exit(process_exit(code, cfg!(windows)));
}

/// Called by the name of a heavy tool (a link written by `throttle shims install`): the shim, not the lock program.
fn shim_main(tool: &'static str, argv: &[std::ffi::OsString]) -> i32 {
    let (int, term, hup) = stop_flags();
    let stop = move || exit::stop_code(int.load(Ordering::SeqCst), term.load(Ordering::SeqCst), hup.load(Ordering::SeqCst));
    paddock_shim::run(tool, &argv[0], &argv[1..], &stop)
}

/// `throttle shims install <dir>`: one line per tool, and a non-zero exit when one was refused.
fn shims_install(dir: &str) -> i32 {
    use paddock_shim::install::{Installed, install};
    let exe = std::env::current_exe()
        .map(|e| paddock_env::winpath::real_or_given(&e))
        .unwrap_or_default();
    let mut refused = false;
    for (name, r) in install(std::path::Path::new(dir), &exe, paddock_shim::SHIMMED) {
        match r {
            Installed::Made(p) => println!("{name}: linked {}", p.display()),
            Installed::Present(p) => println!("{name}: already {}", p.display()),
            Installed::Refused(why) => {
                refused = true;
                eprintln!("throttle: {name}: {why}");
            }
        }
    }
    if refused { exit::REFUSED } else { 0 }
}

fn real_main() -> i32 {
    let argv: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if let Some(tool) = paddock_shim::called_as(argv.first().map(|a| a.as_os_str())) {
        return shim_main(tool, &argv);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let pid = std::process::id();
    // One correlation id per run; an id handed in by a caller (a dev tool, CI) is reused and passed on to the command.
    let run_id = boot::run_id(clock.as_ref(), pid);
    let parsed = match cli::parse(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("throttle: {e}\n{USAGE}");
            announce(&run_id, None, exit::USAGE, &e, "fix the command line (throttle --help)");
            return exit::USAGE;
        }
    };
    match &parsed {
        Cli::Help => {
            print!("{USAGE}");
            return 0;
        }
        Cli::Version => {
            println!("throttle {}", env!("CARGO_PKG_VERSION"));
            return 0;
        }
        Cli::ShimsInstall { dir } => return shims_install(dir),
        _ => {}
    }
    // The dev-targets folder is derived once: the run logs go under it, and `<dev-targets>/throttle` is an old lock folder.
    let (mut cfg, warnings, dev_targets) = boot::config(!matches!(parsed, Cli::Dir));
    if let Cli::Run(r) = &parsed {
        if let Some(g) = r.gate_load {
            cfg.gate_load = g;
        }
        if let Some(s) = r.slots {
            cfg.slots = s;
        }
        cfg.verbose |= r.verbose;
        cfg.copy &= !r.no_copy;
        if let Some(f) = &r.log_file {
            cfg.log_file = Some(f.into());
        }
    }
    if matches!(parsed, Cli::Dir) {
        // Only the folder on stdout (a caller reads it); what is wrong with a settings file goes to stderr.
        println!("{}", cfg.root.display());
        for w in &warnings {
            eprintln!("throttle: {w}");
        }
        return 0;
    }
    if matches!(parsed, Cli::Run(_) | Cli::QuietReport) && cfg.runs.is_none() {
        cfg.runs = dev_targets.map(|d| d.join("runs"));
    }
    let h: Throttle = boot::throttle(cfg, &warnings, &run_id, "throttle");
    match parsed {
        Cli::Status => {
            print!("{}", h.status());
            0
        }
        Cli::QuietReport => {
            for line in paddock_throttle::quiet::read_report(&h.cfg.runs_dir()).lines() {
                println!("{line}");
            }
            0
        }
        Cli::Mark { name, pid, remove } => {
            if remove {
                h.unmark(&name, pid);
                0
            } else {
                match h.mark(&name, pid) {
                    Ok(_) => 0,
                    Err(e) => {
                        eprintln!("throttle: {e}");
                        announce(
                            &run_id,
                            h.log.file().map(PathBuf::as_path),
                            exit::LOCK_NOT_TAKEN,
                            &e,
                            "free space or fix the folder's rights, then run it again",
                        );
                        exit::LOCK_NOT_TAKEN
                    }
                }
            }
        }
        Cli::Run(r) => {
            let cwd = std::env::current_dir().unwrap_or_default();
            let home = env_get("HOME").or_else(|| env_get("USERPROFILE")).map(PathBuf::from);
            if !h.cfg.allow_home_target {
                let mut dirs = paddock_throttle::guard::build_dirs(
                    env_get("CARGO_TARGET_DIR").as_deref(),
                    env_get("CARGO_BUILD_TARGET_DIR").as_deref(),
                    &r.command,
                );
                let cargo_home = env_get("CARGO_HOME")
                    .map(PathBuf::from)
                    .or_else(|| home.as_ref().map(|p| p.join(".cargo")));
                dirs.extend(paddock_throttle::guard::config_target_dirs(&cwd, cargo_home.as_deref()));
                if let Some(v) = paddock_throttle::guard::violation(&dirs, home.as_deref(), &cwd) {
                    let hint =
                        env_get("THROTTLE_BUILD_ROOT_HINT").unwrap_or_else(|| "a folder outside your home, e.g. on a work disk".into());
                    eprintln!("ER-14: build dir inside ~ ({v}); use {hint} (THROTTLE_ALLOW_HOME_TARGET=1 overrides)");
                    h.log.warn(
                        "throttle.guard",
                        "refused: build dir inside the home folder",
                        &[("Dir", paddock_throttle::log::Field::from(h.own(&v)))],
                    );
                    announce(
                        &run_id,
                        h.log.file().map(PathBuf::as_path),
                        exit::REFUSED,
                        &format!("refused: the build folder {v} is inside the home folder (ER-14)"),
                        &format!("use {hint}, or set THROTTLE_ALLOW_HOME_TARGET=1"),
                    );
                    return exit::REFUSED;
                }
            }
            let cwd_text = cwd.to_string_lossy().into_owned();
            let row = env_get("THROTTLE_ROW")
                .map(|k| paddock_throttle::history::clean_key(&k))
                .filter(|k| !k.is_empty());
            let command = paddock_throttle::safe::Argv::new(r.command.iter().cloned());
            let req = Request {
                name: paddock_throttle::timefmt::oneline(&r.name),
                cwd: paddock_throttle::timefmt::oneline(&cwd_text),
                cmdline: h.cfg.secrets.command(&command),
                high: r.high,
                expected_secs: row
                    .as_deref()
                    .and_then(|k| paddock_throttle::history::History::of(&h.cfg).expected_secs(k)),
                row,
                light: r.light,
            };
            let (int, term, hup) = stop_flags();
            let stop = move || exit::stop_code(int.load(Ordering::SeqCst), term.load(Ordering::SeqCst), hup.load(Ordering::SeqCst));
            let opts = RunOpts {
                gate: !r.no_gate,
                low: r.low,
                queue_max: r.queue_max.map(std::time::Duration::from_secs_f64),
                queue_stall: r.queue_stall.map(std::time::Duration::from_secs_f64),
                run_max: r.run_max.map(std::time::Duration::from_secs_f64),
                // The flag wins over THROTTLE_STALL; with neither, the class default of the command applies (decision 411).
                stall: paddock_throttle::quiet::resolve(
                    match r.stall {
                        Some(0.0) => paddock_throttle::quiet::Stall::Off,
                        Some(s) => paddock_throttle::quiet::Stall::After(std::time::Duration::from_secs_f64(s)),
                        None => h.cfg.stall,
                    },
                    paddock_throttle::quiet::classify(command.raw()),
                ),
            };
            // Inside a run that holds a slot (THROTTLE_HELD from a live holder): run in that slot, never queue for it (ER-43).
            if let Some(outer) = paddock_throttle::runner::held_by(&h, env_get(paddock_throttle::runner::HELD_VAR).as_deref()) {
                return paddock_throttle::runner::run_nested(&h, &req.name, &command, opts, &stop, &outer);
            }
            run(&h, req, &command, opts, &stop)
        }
        _ => exit::USAGE,
    }
}
