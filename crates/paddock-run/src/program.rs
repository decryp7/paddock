//! The program: a command line and what the program around this crate knows go in, an exit code comes out.
//!
//! One program answers to several names. A `main` that calls [`named`] first is `cargo`, `git` or another tool's front when it is called by
//! that name ([`crate::front`]), and `run` when it is called `run`. What it is under any other name is its own business: a project's developer
//! tool hands its subcommand `run` to [`command_line`]. The smallest such program is `src/bin/run.rs`.

use crate::boot::{self, env_get};
use crate::cli::{self, Cli};
use crate::clock::{Clock, SystemClock};
use crate::config::former_names;
use crate::exit::{self, process_exit};
use crate::mask::Secrets;
use crate::runner::{Given, Over, RunOpts, Stop, announce, run, step};
use crate::session::{Request, Session};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The name under which the program is this crate's own.
pub const NAME: &str = "run";

/// What the program around this crate knows and the crate does not: every name and folder of a project or a machine comes in here.
#[derive(Debug, Clone)]
pub struct Around {
    /// How a person calls it, for the help and the next steps: `run`, or `./dev run`.
    pub called: String,
    /// The state folder, when the environment and the machine's settings name none; else the platform's per-user state folder.
    pub state: Option<PathBuf>,
    /// The folder of the run logs, else `runs` in the state folder.
    pub runs: Option<PathBuf>,
    /// Folders an earlier version kept its state in, newest first: the history of the first that has one goes on.
    pub earlier: Vec<PathBuf>,
    /// The variable in which the program that starts the commands (an agent, an editor) keeps the id of its session.
    pub session_var: Option<String>,
    /// When a step counts as stuck, when the program around it has settings of its own for that.
    pub judge: Option<crate::launch::Limits>,
    /// Variables the command gets on top of the caller's own.
    pub set: Vec<(String, OsString)>,
    /// The one wait for room of all steps ([`job`]) that get this value or a copy of it: a push and its rows wait once.
    pub wait: Arc<crate::room::Once>,
}

impl Default for Around {
    fn default() -> Around {
        Around {
            called: NAME.into(),
            state: None,
            runs: None,
            earlier: Vec::new(),
            session_var: None,
            judge: None,
            set: Vec::new(),
            wait: Arc::default(),
        }
    }
}

/// The stop requests this process has heard: SIGINT (Ctrl-C), SIGTERM and SIGHUP.
struct Signals {
    int: Arc<AtomicBool>,
    term: Arc<AtomicBool>,
    hup: Arc<AtomicBool>,
    any: Arc<AtomicBool>,
}

impl Signals {
    /// Hears them from now on: they no longer end this process by themselves.
    fn hear() -> Signals {
        let s = Signals {
            int: Arc::default(),
            term: Arc::default(),
            hup: Arc::default(),
            any: Arc::default(),
        };
        #[cfg(unix)]
        {
            use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
            for (signal, flag) in [(SIGINT, &s.int), (SIGTERM, &s.term), (SIGHUP, &s.hup)] {
                let _ = signal_hook::flag::register(signal, Arc::clone(flag));
                let _ = signal_hook::flag::register(signal, Arc::clone(&s.any));
            }
        }
        #[cfg(windows)]
        {
            let (i, a) = (Arc::clone(&s.int), Arc::clone(&s.any));
            let _ = ctrlc::set_handler(move || {
                i.store(true, Ordering::SeqCst);
                a.store(true, Ordering::SeqCst);
            });
        }
        s
    }

    /// The exit code of the stop that was asked for.
    fn code(&self) -> Option<i32> {
        let heard = |flag: &AtomicBool| flag.load(Ordering::SeqCst);
        exit::stop_code(heard(&self.int), heard(&self.term), heard(&self.hup))
    }

    /// Whether one came since this was asked last.
    fn further(&self) -> bool {
        self.any.swap(false, Ordering::SeqCst)
    }
}

/// What this program is by the name it was called as, before anything else is looked at: no settings, no log, no repository. `None`: a name
/// this crate does not answer to.
pub fn named(argv: &[OsString]) -> Option<i32> {
    let called = argv.first()?;
    if let Some(tool) = crate::front::called_as(Some(called.as_os_str())) {
        return Some(crate::front::run(tool, called, &argv[1..]));
    }
    let stem = Path::new(called).file_stem().and_then(OsStr::to_str)?;
    stem.eq_ignore_ascii_case(NAME)
        .then(|| match words(&argv[1..]) {
            Ok(args) => command_line(&args, &Around::default()),
            Err(code) => code,
        })
}

/// The arguments as text.
///
/// # Errors
///
/// The exit code to leave with, once it is said which one is no valid text: changed into some, it would name another file.
pub fn words(args: &[OsString]) -> Result<Vec<String>, i32> {
    let text = |(n, a): (usize, &OsString)| {
        a.to_str().map(String::from).ok_or_else(|| {
            let a = Secrets::of(paddock_env::vars()).own(&a.to_string_lossy());
            eprintln!(
                "run: argument {} is not valid text (`{a}`), so it cannot be passed on unchanged. Next: give the file another name",
                n + 1
            );
            exit::USAGE
        })
    };
    args.iter().enumerate().map(text).collect()
}

/// Ends the process with `code`: the full 32 bits on Windows (NTSTATUS), the low byte (never a false success) elsewhere.
pub fn leave(code: i32) -> ! {
    std::process::exit(process_exit(code, cfg!(windows)))
}

/// Starts the copy of the front at `copy` under a tool's name, as a call of the tool would, to see that it starts.
fn front_starts(copy: &Path) -> Result<(), String> {
    use crate::front::shim::{CHECK_ARG, CHECK_SAID};
    let beside = copy
        .parent()
        .unwrap_or(copy)
        .join(format!(".front-check-{}", std::process::id()));
    let name = beside.join(format!("git{}", std::env::consts::EXE_SUFFIX));
    std::fs::create_dir_all(&beside).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(copy, &name);
    #[cfg(not(unix))]
    let made = paddock_env::program_file::place(copy, &name).map(drop);
    let said = made.and_then(|()| paddock_proc::command(&name).arg(CHECK_ARG).output());
    let _ = std::fs::remove_file(&name);
    let _ = std::fs::remove_dir(&beside);
    let out = said.map_err(|e| e.to_string())?;
    let answered =
        out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == CHECK_SAID;
    answered
        .then_some(())
        .ok_or_else(|| format!("it ended with {} and did not answer", out.status))
}

/// `front install <dir> [names] [--rules <checkout>]`: one line per name, and a non-zero exit when one was refused, no copy starts or the rules
/// of the checkout's repository could not be put in force. The program lies there under its own name too: a hook starts it by that.
fn front_install(dir: &str, names: &[String], rules: Option<&str>, around: &Around) -> i32 {
    use crate::front::install::{DEFAULT_NAMES, Installed, install, names_in};
    let exe = std::env::current_exe()
        .map(|e| paddock_env::winpath::real_or_given(&e))
        .unwrap_or_default();
    let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.into());
    // Read before anything is changed: a new program beside rules that it does not understand would refuse every command of an agent.
    let rules = match rules
        .map(|checkout| crate::rules::copy::next(Path::new(checkout)))
        .transpose()
    {
        Ok(rules) => rules,
        Err(why) => {
            eprintln!("run: nothing was installed, and the command rules are as they were: {why}");
            return exit::REFUSED;
        }
    };
    let there = names_in(&dir, &exe);
    let given: Vec<&str> = match names.is_empty() {
        true => there.iter().map(String::as_str).collect(),
        false => names.iter().map(String::as_str).collect(),
    };
    let names = if given.is_empty() {
        DEFAULT_NAMES
    } else {
        &given
    };
    let names = [names, &[NAME]].concat();
    let done = match install(&dir, &exe, &names, &front_starts) {
        Ok(done) => done,
        Err(why) => {
            eprintln!("run: {why}");
            return exit::REFUSED;
        }
    };
    let (cfg, _) = boot::config(around);
    if let Err(e) = crate::front::settings::write(&dir, &cfg.root, &cfg.runs_dir()) {
        eprintln!(
            "run: {e}: typed commands are recorded in this user's own folder, where `{} ` shows none",
            around.called
        );
    }
    let mut refused = false;
    for (name, r) in done.names {
        match r {
            Installed::Made(p) => println!("{name}: now {}", p.display()),
            Installed::Present(p) => println!("{name}: already {}", p.display()),
            Installed::Refused(why) => {
                refused = true;
                eprintln!("run: {name}: {why}");
            }
        }
    }
    match rules.map(crate::rules::copy::Next::put) {
        None => {}
        Some(Ok((copy, now))) => println!(
            "{} command rules in force, from commit {}: {}",
            now.rules.len(),
            now.commit,
            copy.display()
        ),
        Some(Err(why)) => {
            refused = true;
            eprintln!("run: the command rules are as they were: {why}");
        }
    }
    println!(
        "Put {} first on PATH. Not seen: a tool called by its full path, one a tool manager puts before that folder, and npm on Windows (a .cmd file).",
        dir.display()
    );
    if refused { exit::REFUSED } else { 0 }
}

/// The line that puts the command rules of a checkout in force again, up to that checkout: by the program in the folder of the fronts, where
/// this is one, else as a person calls it.
fn repair(around: &Around) -> String {
    use crate::rules::copy::quoted;
    let exe = std::env::current_exe()
        .map(|e| paddock_env::winpath::real_or_given(&e))
        .unwrap_or_default();
    let dir = exe.parent().unwrap_or(&exe);
    if crate::front::is_installed(dir) {
        format!("{} front install {} --rules", quoted(&exe), quoted(dir))
    } else {
        let called = &around.called;
        format!("{called} front install <folder of the fronts> --rules")
    }
}

/// `hook pre-tool-use`: one tool call on standard input, the answer on standard output.
fn hook(around: &Around) -> i32 {
    use crate::rules::hook::{of_the_session, pre_tool_use};
    // Claude Code names the project of the session (<https://code.claude.com/docs/en/hooks>).
    let project = env_get("CLAUDE_PROJECT_DIR");
    pre_tool_use(
        &mut std::io::stdin(),
        &mut std::io::stdout(),
        &mut std::io::stderr(),
        &|call| of_the_session(project.as_deref(), call, &repair(around)),
    )
}

/// `front remove <dir>`: what the install wrote goes, and nothing else.
fn front_remove(dir: &str) -> i32 {
    let dir = Path::new(dir);
    match crate::front::install::remove(dir, &[crate::front::FRONTED, &[NAME]].concat()) {
        Ok(gone) => {
            for file in gone {
                println!("removed {}", file.display());
            }
            let _ = std::fs::remove_file(dir.join(crate::front::settings::FILE));
            let _ = std::fs::remove_dir(dir);
            0
        }
        Err(why) => {
            eprintln!("run: {why}");
            exit::REFUSED
        }
    }
}

/// Runs the command line `args` (without the program's name): the exit code to leave with.
pub fn command_line(args: &[String], around: &Around) -> i32 {
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let pid = std::process::id();
    // One correlation id per run; an id handed in by a caller (a dev tool, CI) is reused and passed on to the command.
    let run_id = boot::run_id(&env_get, clock.as_ref(), pid);
    let usage = cli::usage(&around.called);
    let help = format!("({} --help)", around.called);
    let parsed = match cli::parse(args) {
        Ok(c) => c,
        Err(e) => {
            let secrets = Secrets::of(paddock_env::vars());
            eprintln!("run: {}\n{usage}", secrets.own(&e));
            announce(
                crate::runner::ci(&env_get),
                &secrets,
                &run_id,
                None,
                exit::USAGE,
                &e,
                &format!("fix the command line {help}"),
            );
            return exit::USAGE;
        }
    };
    match &parsed {
        Cli::Help => {
            print!("{usage}");
            return 0;
        }
        Cli::Version => {
            println!("run {}", env!("CARGO_PKG_VERSION"));
            return 0;
        }
        Cli::FrontInstall { dir, names, rules } => {
            return front_install(dir, names, rules.as_deref(), around);
        }
        Cli::FrontRemove { dir } => return front_remove(dir),
        Cli::Hook => return hook(around),
        Cli::RulesStatus => {
            let (lines, whole) = crate::rules::status::here(&repair(around));
            for line in lines {
                println!("{line}");
            }
            return i32::from(!whole);
        }
        _ => {}
    }
    let (mut cfg, warnings) = boot::config(around);
    if let Cli::Run(r) = &parsed {
        cfg.verbose |= r.verbose;
        cfg.copy &= !r.no_copy;
        if let Some(f) = &r.log_file {
            cfg.log_file = Some(f.into());
        }
        if let Some(time) = r.max_wait {
            cfg.wait.longest = time;
        }
    }
    if matches!(parsed, Cli::Dir) {
        // Only the folder on stdout (a caller reads it); what is wrong with a settings file goes to stderr.
        println!("{}", cfg.root.display());
        for w in &warnings {
            eprintln!("run: {w}");
        }
        return 0;
    }
    let warnings: Vec<String> = warnings
        .into_iter()
        .chain(former_names(paddock_env::vars().map(|(name, _)| name)))
        .collect();
    let mut h: Session = boot::session(cfg, &warnings, &run_id, "run");
    match parsed {
        Cli::Look { max_wait } => look(&h, max_wait),
        Cli::Run(r) => start(&mut h, &r, &run_id),
        _ => exit::USAGE,
    }
}

/// `--look`: whether a step that compiles or tests would start now, or within `max_wait`. The exit code: 0 yes, 1 no, 2 when neither
/// the processor nor the memory can be read.
fn look(h: &Session, max_wait: Option<std::time::Duration>) -> i32 {
    let mut limits = h.cfg.wait;
    // One look at the least: a longest wait of nothing means no wait at all.
    let least = std::time::Duration::from_millis(1);
    limits.longest = max_wait.unwrap_or_default().max(least);
    let signals = Signals::hear();
    let stop = || signals.code();
    let room = crate::room::Ask {
        root: &h.cfg.root,
        limits,
        need: &|| limits.memory_mb,
        first: false,
        load: h.load.as_ref(),
        clock: h.clock.as_ref(),
        stopped: &|| stop().is_some(),
        say: &|line| (h.say)(line),
    }
    .wait();
    let seen = room.seen.text();
    let unread = room.seen.idle.is_none() && room.seen.memory_mb.is_none();
    let (code, answer) = match room.why {
        _ if stop().is_some() => return stop().unwrap_or_default(),
        Some(why) if room.late.is_some() => (1, format!("no: {why}; {seen}")),
        _ if unread => (2, format!("not measured: {seen}")),
        _ => (0, format!("yes: {seen}")),
    };
    println!("{answer}");
    code
}

/// A step that another program runs in its own process: what `run <name> -- <command>` does, without a program between the two.
pub struct Job<'a> {
    /// The step's name: the folder of its run log.
    pub name: &'a str,
    /// The command, with its environment, its folder, where its output goes and who is told that it runs. The lines `run` says about it go
    /// to the same place, as errors.
    pub given: Given<'a>,
    /// Its limits. No [`RunOpts::stall`] is the one of its kind of command ([`crate::quiet`]).
    pub opts: RunOpts,
    /// The name under which the history keeps how long it takes.
    pub row: Option<&'a str>,
}

/// Runs `job`. `env` is the environment its settings are read from, `stop` answers with an exit code once the caller was asked to stop.
pub fn job(job: Job<'_>, around: &Around, env: &HashMap<String, String>, stop: Stop<'_>) -> Over {
    let Job {
        name,
        given,
        mut opts,
        row,
    } = job;
    // What this process knows is hidden too: a command may print it.
    let own = env
        .iter()
        .map(|(name, value)| (name.clone(), value.clone()));
    let secrets = Secrets::of(paddock_env::vars().chain(own));
    let env = |name: &str| env.get(name).filter(|v| !v.is_empty()).cloned();
    let (mut cfg, warnings) = boot::config_of(around, &env, secrets);
    // A program that runs several at once has one standard input for all of them.
    cfg.stdin_inherit = false;
    let args = given.argv.clone();
    if opts.stall.is_none() {
        opts.stall = crate::quiet::resolve(cfg.stall, cfg.judge.silence);
    }
    let run_id = boot::run_id(&env, &SystemClock, std::process::id());
    let target = Arc::clone(&given.target);
    let say = move |m: &str| {
        let _ = target.err(format!("{}\n", boot::lines_of(NAME, m)).as_bytes());
    };
    let h = Session {
        wait: Arc::clone(&around.wait),
        ..boot::session_with(cfg, &warnings, &run_id, Arc::new(say))
    };
    let cwd = (given.command)(args.raw())
        .get_current_dir()
        .map(Path::to_path_buf);
    let cwd = cwd.or_else(|| std::env::current_dir().ok());
    let req = Request::new(&h.cfg, name, &cwd.unwrap_or_default(), &args, row);
    step(&h, &req, given, opts, stop)
}

/// Runs the command of `r`, or refuses it.
fn start(h: &mut Session, r: &cli::RunArgs, run_id: &str) -> i32 {
    let cwd = std::env::current_dir().unwrap_or_default();
    let home = env_get("HOME")
        .or_else(|| env_get("USERPROFILE"))
        .map(PathBuf::from);
    if !h.cfg.allow_home_target {
        let mut dirs = crate::guard::build_dirs(
            env_get("CARGO_TARGET_DIR").as_deref(),
            env_get("CARGO_BUILD_TARGET_DIR").as_deref(),
            &r.command,
        );
        let cargo_home = env_get("CARGO_HOME")
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|p| p.join(".cargo")));
        dirs.extend(crate::guard::config_target_dirs(
            &cwd,
            cargo_home.as_deref(),
        ));
        if let Some(v) = crate::guard::violation(&dirs, home.as_deref(), &cwd) {
            let hint = env_get("DEVKIT_RUN_BUILD_ROOT_HINT")
                .unwrap_or_else(|| "a folder outside your home, e.g. on a work disk".into());
            eprintln!(
                "run: the build folder {v} is inside your home folder, so the command was not started. Next: use {hint}, or set DEVKIT_RUN_ALLOW_HOME_TARGET=1"
            );
            h.log.warn(
                "run.guard",
                "refused: build dir inside the home folder",
                &[("Dir", crate::log::Field::from(h.own(&v)))],
            );
            announce(
                h.cfg.ci,
                &h.cfg.secrets,
                run_id,
                h.log.file().map(PathBuf::as_path),
                exit::REFUSED,
                &format!("refused: the build folder {v} is inside the home folder"),
                &format!("use {hint}, or set DEVKIT_RUN_ALLOW_HOME_TARGET=1"),
            );
            return exit::REFUSED;
        }
    }
    let command = crate::safe::Argv::new(r.command.iter().cloned());
    let req = Request::new(
        &h.cfg,
        &r.name_or_program(),
        &cwd,
        &command,
        env_get("DEVKIT_RUN_ROW").as_deref(),
    );
    if !r.without_effect.is_empty() {
        (h.say)(&format!(
            "{}: no effect any more, a step waits only while the machine is full; leave it out",
            r.without_effect.join(", ")
        ));
    }
    let signals = Arc::new(Signals::hear());
    let heard = Arc::clone(&signals);
    h.signalled = Arc::new(move || heard.further());
    let stop = move || signals.code();
    let opts = RunOpts {
        low: r.low,
        run_max: r.run_max,
        // The flag wins over DEVKIT_RUN_STALL; with neither, the usual limit applies (decision 411).
        stall: crate::quiet::resolve(
            match r.stall {
                Some(time) => crate::quiet::Stall::of(time),
                None => h.cfg.stall,
            },
            h.cfg.judge.silence,
        ),
        threads: r.threads,
        no_wait: r.no_wait,
    };
    // Inside another run that lives: a part of that step.
    if let Some(outer) = crate::runner::part_of(&env_get) {
        return crate::runner::run_nested(h, &req.name, &command, opts, &stop, &outer);
    }
    run(h, req, &command, opts, &stop)
}
