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
use paddock_env::{There, there};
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
    /// The turn to look for room, shared by all steps ([`job`]) that get this value or a copy of it: of the rows of a push that run side by
    /// side, one looks at a time.
    pub turn: Arc<crate::room::Turn>,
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
            turn: Arc::default(),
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

/// What to say when the system does not tell this program of a stop.
fn unheard(e: &dyn std::fmt::Display) -> String {
    format!(
        "run: a stop (Ctrl-C, or one from another program) is not heard here: {e}. It ends this run at once: its record then has no end, and what it started may go on"
    )
}

impl Signals {
    /// Hears them from now on: they no longer end this process by themselves. One that this process was started to ignore stays ignored.
    fn hear() -> Signals {
        let s = Signals {
            int: Arc::default(),
            term: Arc::default(),
            hup: Arc::default(),
            any: Arc::default(),
        };
        #[cfg(unix)]
        let refused = s.ask(
            &|signal, flag| match paddock_proc::signal_is_ignored(signal) {
                true => Ok(()),
                false => signal_hook::flag::register(signal, flag).map(drop),
            },
        );
        #[cfg(windows)]
        let refused = {
            let (i, a) = (Arc::clone(&s.int), Arc::clone(&s.any));
            let handler = move || {
                i.store(true, Ordering::SeqCst);
                a.store(true, Ordering::SeqCst);
            };
            ctrlc::set_handler(handler).err().map(|e| unheard(&e))
        };
        if let Some(refused) = refused {
            eprintln!("{refused}");
        }
        s
    }

    /// Asks the system, through `register`, to raise the flags on each stop; what to say when it refused one.
    #[cfg(unix)]
    fn ask(
        &self,
        register: &dyn Fn(i32, Arc<AtomicBool>) -> std::io::Result<()>,
    ) -> Option<String> {
        use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
        let stops = [
            (SIGINT, &self.int),
            (SIGTERM, &self.term),
            (SIGHUP, &self.hup),
        ];
        let mut refused = None;
        for (signal, own) in stops {
            for flag in [own, &self.any] {
                if let Err(e) = register(signal, Arc::clone(flag)) {
                    refused = Some(unheard(&e));
                }
            }
        }
        refused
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
            let a = Secrets::of_process().own(&a.to_string_lossy());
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

/// This program's own file, and the folder of the fronts that it was installed into, if it was. By the copy that lies there: an install that
/// was cut has not written its last file, and on Windows this file is a name with the content of the copy.
fn own_place() -> (Result<PathBuf, String>, Option<PathBuf>) {
    let exe = std::env::current_exe()
        .map(|e| paddock_env::winpath::real_or_given(&e))
        .map_err(|e| format!("this program cannot find its own file: {e}"));
    let dir = exe.as_deref().ok().and_then(Path::parent);
    // conformance: dropped-error — not known to be one of fronts: an install refuses a folder that it cannot look through, and the texts name the usual one
    let front = dir.filter(|d| crate::front::install::holds_a_copy(d).unwrap_or(false));
    let front = front.map(Path::to_path_buf);
    (exe, front)
}

/// The folder `dir` under its [real name](crate::front::real_name), or why not, with the next step. Every folder that this file compares or
/// locks comes through here or from [`own_place`], so one that is reached through a link is not taken for another.
fn in_full(dir: &str) -> Result<PathBuf, String> {
    crate::front::real_name(Path::new(dir))
        .map_err(|why| format!("{why}. Next: put that right, or give another folder"))
}

/// The usual folder of the fronts, for this user, as the home folder spells it.
fn usual_front() -> Option<PathBuf> {
    let home = env_get("HOME").or_else(|| env_get("USERPROFILE"))?;
    Some(crate::front::in_home(Path::new(&home)))
}

/// The same under its real name, or why nobody can say which folder that is.
fn usual_in_full() -> Result<PathBuf, String> {
    let usual = usual_front().ok_or("the home folder is not known")?;
    crate::front::real_name(&usual)
}

/// The checkout in which the caller calls this program as `called`; `None` for a program that is called by its own name anywhere.
fn called_in(called: &str) -> Option<PathBuf> {
    // conformance: dropped-error — without a checkout the line names the program by its full path, which works in any folder
    let here = (called != NAME).then(std::env::current_dir)?.ok()?;
    // conformance: dropped-error — as above
    Some(crate::rules::copy::Checkout::of(&here).ok()??.root)
}

/// The line that puts the program into `dir` and the command rules of the repository of `rules` in force, for a person to type: in a new
/// terminal, in any folder (on Windows that of Git Bash, which the hooks use too). `called` starts the program, in the checkout `tree` where
/// one is given. Every text that names a way back takes it from here.
pub fn repair_line(called: &str, tree: Option<&Path>, dir: &Path, rules: &Path) -> String {
    use crate::rules::copy::quoted;
    let there = tree.map_or(String::new(), |tree| format!("cd {} && ", quoted(tree)));
    format!(
        "{there}{called} front install {} --rules {}",
        quoted(dir),
        quoted(rules)
    )
}

/// The next steps with the installed program, or with this one. A checkout that builds the program is the first choice for the
/// [`repair_line`], because that works without anything in the folder of the fronts.
fn ways(around: &Around, rules: &Path) -> crate::rules::status::Ways {
    let told = own_place().1.map_or_else(usual_in_full, Ok);
    let spelled = || usual_front().unwrap_or_default();
    let dir = told.clone().unwrap_or_else(|_| spelled());
    // The hook knows the project as the session names it, the status as the system does: one line for both.
    let mut ways = ways_of(around, &dir, &paddock_env::winpath::real_or_given(rules));
    if let Err(why) = told {
        // Each line would be refused.
        ways.renew = format!(
            "Next: the folder of the fronts is not known ({why}): put that right first, then ask again"
        );
    }
    ways
}

/// [`ways`] for the folder of the fronts `dir`.
fn ways_of(around: &Around, dir: &Path, rules: &Path) -> crate::rules::status::Ways {
    use crate::rules::{copy::quoted, status::Ways};
    let (exe, installed) = own_place();
    // It comes first, whoever asks: the folder that somebody stands in need not be the checkout that the program is from.
    // conformance: dropped-error — the line does without it: this is the way back from a folder that cannot be read too
    let left = crate::front::settings::left(dir).ok().flatten();
    let (called, tree) = match left {
        Some(left) => (left.called, left.tree),
        None => (around.called.clone(), called_in(&around.called)),
    };
    // Under its own name: called as the copy that it is, the program of a project is that project's tool.
    let own = installed.as_ref().map(|dir| {
        let name = format!("{NAME}{}", std::env::consts::EXE_SUFFIX);
        dir.join(name)
    });
    let (tree, hidden) = match tree.map(|t| (there(t.metadata()), t)) {
        Some((There::Yes(at), tree)) if at.is_dir() => (Some(tree), None),
        Some((There::NotKnown(why), tree)) => (None, Some((tree, why))),
        _ => (None, None),
    };
    let Some(tree) = tree else {
        // conformance: dropped-error — then its name stands there, which a terminal finds on its path
        let program = own.or(exe.ok()).unwrap_or_else(|| NAME.into());
        let from = hidden.map_or(String::new(), |(tree, why)| {
            format!(
                "Whether its checkout {} is still there is not known: {why}. ",
                tree.display()
            )
        });
        return Ways {
            repair: repair_line(&quoted(&program), None, dir, rules),
            renew: format!("{from}{ONCE_MORE}"),
        };
    };
    Ways {
        repair: repair_line(&called, Some(&tree), dir, rules),
        renew: renew_step(&called, &tree, dir, rules),
    }
}

/// The step where no checkout of the program is known.
const ONCE_MORE: &str = "Next: install it once more from a checkout of the project that it is built from, as the first time. The next landing \
                         there does that too";

/// How the newest program and rules get into `dir`, from the checkout `tree`: a sentence with the line to type. The main checkout stays as it
/// is, so for that one it asks for a worktree; it names no git step where nobody can tell which one it is. Every text that brings a checkout to a newer commit takes it from here.
pub fn renew_step(called: &str, tree: &Path, dir: &Path, rules: &Path) -> String {
    use crate::rules::copy::{Checkout, quoted};
    let line = repair_line(called, None, dir, rules);
    let found = match Checkout::of(tree) {
        Ok(Some(found)) => found,
        Ok(None) => return ONCE_MORE.into(),
        Err(why) => {
            return format!(
                "Whether {} is a checkout is not known: {why}. {ONCE_MORE}",
                tree.display()
            );
        }
    };
    if found.main {
        return format!(
            "Next: {} is the main checkout, which stays as it is. Make a worktree of the newest commit (there `git fetch origin`, then \
             `git worktree add --detach <new folder> origin/HEAD`) and type in that folder, in a normal terminal: `{line}`",
            tree.display()
        );
    }
    // What git would carry over into the newest commit.
    let first = if is_clean(tree) == Some(false) {
        format!(
            "Next: {} has changes that are not committed (`git status` shows them there). Commit them or take them back, then type in a normal terminal",
            tree.display()
        )
    } else {
        "Next, in a normal terminal".into()
    };
    format!(
        "{first}: `cd {} && git fetch origin && git remote set-head origin -a && git checkout --detach origin/HEAD && {line}`",
        quoted(tree)
    )
}

/// Whether two folders under their real names may be one all the same: what is there of them is, and the rest differs at most in large and small
/// letters.
fn may_be_the_same(a: &Path, b: &Path) -> bool {
    let split = |p: &Path| {
        // conformance: dropped-error — of a part that can't be looked at only the name counts, as of one that isn't there
        let there = p.ancestors().find(|part| part.symlink_metadata().is_ok());
        let there = there.unwrap_or(p).to_path_buf();
        let rest = p.strip_prefix(&there).unwrap_or(p);
        let rest = rest.to_string_lossy().to_lowercase();
        (there, rest)
    };
    let ((there_a, rest_a), (there_b, rest_b)) = (split(a), split(b));
    // conformance: dropped-error — where nobody can tell, they may be one
    let one = || crate::front::resolve::same_file(&there_a, &there_b).unwrap_or(true);
    a == b || (rest_a == rest_b && one())
}

/// Why an agent may not change the folder of the fronts `dir`, if that is the one that everybody uses. This stands against a mistake, such as
/// trying a branch's program there, where it would judge every session from then on; an agent that wants to gets past it.
fn not_for_agents(dir: &Path) -> Option<String> {
    env_get(crate::rules::AGENT_VAR)?;
    match usual_in_full() {
        Ok(usual) if !may_be_the_same(&usual, dir) => return None,
        Ok(_) => {}
        Err(why) => {
            return Some(format!(
                "the usual folder of the fronts is not known, and {} may be it: {why}. Next: stop and tell the user",
                dir.display()
            ));
        }
    }
    Some(format!(
        "{} judges the commands of every session, so an agent does not change it: a landing renews it. Next: try the program in a folder of \
         your own; if this one is broken, give the user the line for a normal terminal that `run rules status` names",
        dir.display()
    ))
}

/// What git says in the checkout `tree`; `None` where it does not answer.
fn git(tree: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = paddock_proc::command("git");
    cmd.arg("-C").arg(tree).args(args);
    let out = match paddock_proc::run_bounded(cmd, paddock_proc::Limits::hang_guarded()) {
        Ok(out) => out,
        Err(why) => {
            log::warn!("git could not be asked in {}: {why}", tree.display());
            return None;
        }
    };
    git_said(tree, &out)
}

/// The words of `out`, git's answer in the checkout `tree`.
fn git_said(tree: &Path, out: &paddock_proc::Output) -> Option<String> {
    if !out.success() {
        return None;
    }
    match out.stdout().text() {
        Ok(text) => Some(text.trim().to_string()),
        Err(cut) => {
            log::warn!("What git says in {} is not known: {cut}", tree.display());
            None
        }
    }
}

/// Whether the files of the checkout `tree` are as they were committed.
fn is_clean(tree: &Path) -> Option<bool> {
    Some(git(tree, &["status", "--porcelain", "--untracked-files=no"])?.is_empty())
}

/// The commit that the checkout `tree` stands on, when its files are as they were committed.
fn commit_of(tree: &Path) -> Option<String> {
    is_clean(tree)?
        .then(|| git(tree, &["rev-parse", "HEAD"]))
        .flatten()
}

/// `front install <dir> [names] [--rules <checkout>] [--landed <commit>]`: all of it or nothing, and a non-zero exit then. The program lies
/// there under its own name too: a hook starts it by that.
fn front_install(ask: &cli::Install, around: &Around) -> i32 {
    use crate::front::install::{DEFAULT_NAMES, install, lock, names_in};
    use crate::front::settings::{self, Left};
    let refused = |why: String| {
        eprintln!("run: not installed: {why}");
        exit::REFUSED
    };
    let (exe, own) = own_place();
    let (exe, dir) = match exe.and_then(|exe| Ok((exe, in_full(&ask.dir)?))) {
        Ok(places) => places,
        Err(why) => return refused(why),
    };
    if let Some(why) = not_for_agents(&dir).filter(|_| ask.landed.is_none()) {
        return refused(why);
    }
    // One at a time, from the first look to the last file.
    let _held = match lock(&dir) {
        Ok(held) => held,
        Err(why) => return refused(why),
    };
    // Whole, like the folder: a checkout may be named from where the caller stands.
    let from = match ask.rules.as_deref().map(in_full).transpose() {
        Ok(from) => from,
        Err(why) => return refused(why),
    };
    let rules = match from.as_deref().map(crate::rules::copy::next).transpose() {
        Ok(rules) => rules,
        Err(why) => {
            use crate::rules::{copy::Checkout, status::A_CHECKOUT};
            let from = from.unwrap_or_default();
            // The folder itself is wrong: named again, the step would lead back here.
            // conformance: dropped-error — it only chooses which next step is named; `why` is refused either way
            if matches!(Checkout::of(&from), Ok(None)) {
                let line = ways_of(around, &dir, Path::new(A_CHECKOUT)).repair;
                return refused(format!("{why}. Next: name one: `{line}`"));
            }
            return refused(format!(
                "{why}. If the rules are newer than this program, it must be the newest too. {}",
                ways_of(around, &dir, &from).renew
            ));
        }
    };
    let text = rules.as_ref().map(|r| r.text().to_string());
    let ready = match rules.map(crate::rules::copy::Next::beside).transpose() {
        Ok(ready) => ready,
        Err(why) => return refused(why),
    };
    // All that is there is renewed, so no name goes on with an older program. The one that judges goes last.
    let there = match names_in(&dir, &exe) {
        Ok(there) => there,
        Err(e) => {
            return refused(format!(
                "{} cannot be looked through, so it is not known which names are there: {e}. Next: make it readable and run this again",
                dir.display()
            ));
        }
    };
    let new = ask.names.iter().filter(|n| !there.contains(n));
    let mut names: Vec<&str> = there.iter().chain(new).map(String::as_str).collect();
    if names.is_empty() {
        names.extend(DEFAULT_NAMES);
    }
    names.push(NAME);
    // One that is damaged stops nothing: this install writes it anew.
    let earlier = settings::left(&dir).unwrap_or_else(|why| {
        eprintln!("run: what the last install left is not known: {why}. It is written anew");
        None
    });
    let done = install(
        &dir,
        &exe,
        &names,
        &|copy| crate::front::tryout::works(copy, text.as_deref()),
        || ready.map(crate::rules::copy::Ready::take).transpose(),
    );
    let done = match done {
        Ok(done) => done,
        Err(why) => return refused(why),
    };
    let program = done.copy.file_name().unwrap_or_default().to_string_lossy();
    let tree = called_in(&around.called);
    let commit = ask.landed.clone().or_else(|| commit_of(tree.as_deref()?));
    let (cfg, warnings) = boot::config(around);
    for warning in warnings {
        eprintln!(
            "run: {warning}. It is so from now on for the installed program too. Next: put that right and run this again"
        );
    }
    let mut left = Left {
        state: cfg.root.clone(),
        runs: cfg.runs_dir(),
        called: around.called.clone(),
        tree,
        program: program.into_owned(),
        commit,
    };
    // The installed program that installs itself again, as one way back does, is still the one from there.
    let itself = own.is_some_and(|own| own == dir);
    if let Some(earlier) = earlier.filter(|_| itself) {
        let known = earlier.commit.filter(|_| earlier.program == left.program);
        left = Left {
            program: left.program,
            commit: ask.landed.clone().or(known),
            ..earlier
        };
    }
    if let Err(e) = settings::write(&dir, &left) {
        eprintln!(
            "run: the program and the command rules are in place, and the last file is not: {}: {e}. Until it is, nothing renews them. Next: \
             run this again",
            dir.join(settings::FILE).display()
        );
        return exit::REFUSED;
    }
    for (link, moved) in &done.names {
        let name = link.file_stem().unwrap_or_default().to_string_lossy();
        let how = if *moved { "now" } else { "already" };
        println!("{name}: {how} {}", link.display());
    }
    for old in &done.stay {
        println!("not cleaned up, the next install tries it again: {old}");
    }
    if let Some((copy, rules, commit)) = done.last {
        println!(
            "{rules} command rules in force, from commit {commit}: {}",
            copy.display()
        );
    }
    // At once, because a checkout holds what somebody left in it: an old commit, or a branch.
    if let Some(from) = from {
        let what = left.commit.as_ref().map_or("the program".into(), |c| {
            format!("the program from commit {c}")
        });
        let age = crate::rules::status::age_of(left.commit.as_deref(), &from);
        println!("{}", age.line(&what, &ways_of(around, &dir, &from)).0);
    }
    println!(
        "Put {} first on PATH. Not seen: a tool called by its full path, one a tool manager puts before that folder, and npm on Windows (a .cmd file).",
        dir.display()
    );
    0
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
        &|call| of_the_session(project.as_deref(), call, &|root| ways(around, root).repair),
    )
}

/// `front remove <dir>`: what the install wrote goes, and nothing else.
fn front_remove(dir: &str) -> i32 {
    let gone = in_full(dir).and_then(|dir| {
        not_for_agents(&dir).map_or(Ok(()), Err)?;
        let _held = crate::front::install::lock(&dir)?;
        crate::front::install::remove(&dir, &[crate::front::FRONTED, &[NAME]].concat())
    });
    match gone {
        Ok(gone) => {
            if gone.is_empty() {
                println!("nothing of the front lies in {dir}");
            }
            for file in gone {
                println!("removed {}", file.display());
            }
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
            let secrets = Secrets::of_process();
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
        Cli::FrontInstall(ask) => return front_install(ask, around),
        Cli::FrontRemove { dir } => return front_remove(dir),
        Cli::Hook => return hook(around),
        Cli::RulesStatus => {
            // conformance: dropped-error — where nobody can tell, it is looked at, and `here` says what is wrong with it
            let usual = usual_front().filter(|d| crate::front::is_installed(d).unwrap_or(true));
            let front = own_place().1.or(usual);
            let (lines, whole) =
                crate::rules::status::here(front.as_deref(), &|root| ways(around, root));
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

/// `--look`: whether a step that compiles or tests would start now, or within `max_wait`. The exit code: 0 yes, 1 no, 2 when the processors
/// cannot be read. The free memory is only shown.
fn look(h: &Session, max_wait: Option<std::time::Duration>) -> i32 {
    let mut limits = h.cfg.wait;
    // One look at the least: a longest wait of nothing means no wait at all.
    let least = std::time::Duration::from_millis(1);
    limits.longest = max_wait.unwrap_or_default().max(least);
    let signals = Signals::hear();
    let stop = || signals.code();
    let world = crate::room::World {
        load: h.load.as_ref(),
        clock: h.clock.as_ref(),
        turn: &h.turn,
        random: &crate::room::random,
        stopped: &|| stop().is_some(),
        say: &|line| (h.say)(line),
    };
    let room = crate::room::wait(&world, &limits);
    let memory = h.load.available_memory_mb().map_or_else(
        || "not measured".into(),
        |mb| format!("{:.1} GB", mb as f64 / 1024.0),
    );
    let seen = format!(
        "{}, free memory {memory}",
        crate::room::idle_text(room.idle)
    );
    let (code, answer) = match room.why {
        _ if stop().is_some() => return stop().unwrap_or_default(),
        Some(why) if room.late.is_some() => (1, format!("no: {why}; {seen}")),
        _ if room.idle.is_none() => (2, format!("not measured: {seen}")),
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
    let own = env.iter().map(|(name, value)| (name.into(), value.into()));
    let secrets = Secrets::of(std::env::vars_os().chain(own));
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
        #[expect(
            clippy::let_underscore_must_use,
            reason = "the caller's errors are the only place for these lines; the log of the run has what matters"
        )]
        let _ = target.err(format!("{}\n", boot::lines_of(NAME, m)).as_bytes());
    };
    let h = Session {
        turn: Arc::clone(&around.turn),
        ..boot::session_with(cfg, &warnings, &run_id, Arc::new(say))
    };
    let cwd = (given.command)(args.raw())
        .get_current_dir()
        .map(Path::to_path_buf);
    let cwd = cwd.unwrap_or_else(boot::here);
    let req = Request::new(&h.cfg, name, &cwd, &args, row);
    step(&h, &req, given, opts, stop)
}

/// Runs the command of `r`, or refuses it.
fn start(h: &mut Session, r: &cli::RunArgs, run_id: &str) -> i32 {
    let cwd = boot::here();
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
        let found =
            crate::guard::config_target_dirs(&cwd, cargo_home.as_deref()).and_then(|more| {
                dirs.extend(more);
                crate::guard::violation(&dirs, home.as_deref(), &cwd)
            });
        // What is said on the terminal, in the log and in the summary.
        let refused = match found {
            Ok(None) => None,
            Ok(Some(v)) => Some((
                format!("the build folder {v} is inside your home folder"),
                "refused: build dir inside the home folder",
                v,
            )),
            Err(why) => Some((
                why.clone(),
                "refused: where the build dir lies is not known",
                why,
            )),
        };
        if let Some((why, event, detail)) = refused {
            let hint = env_get("DEVKIT_RUN_BUILD_ROOT_HINT")
                .unwrap_or_else(|| "a folder outside your home, e.g. on a work disk".into());
            eprintln!(
                "run: {why}, so the command was not started. Next: use {hint}, or set DEVKIT_RUN_ALLOW_HOME_TARGET=1"
            );
            h.log.warn(
                "run.guard",
                event,
                &[("Dir", crate::log::Field::from(h.own(&detail)))],
            );
            announce(
                h.cfg.ci,
                &h.cfg.secrets,
                run_id,
                h.log.file().map(PathBuf::as_path),
                exit::REFUSED,
                &format!("refused: {why}"),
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// The disk of the users has a second name, which macOS does not resolve. Nothing is written here.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_folder_by_the_second_name_of_its_disk_may_be_the_same() {
        let [one, two] = ["", "/System/Volumes/Data"].map(|disk| {
            in_full(&format!("{disk}/Users/nobody-has-this-name/.devkit/front")).unwrap()
        });
        assert!(one != two && may_be_the_same(&one, &two), "{one:?} {two:?}");
        assert!(!may_be_the_same(&one, &two.with_file_name("mine")));
    }

    /// Two names that lead in a circle are there, and nobody can say what they are.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_looked_at_may_be_the_same() {
        let t = tempfile::tempdir().unwrap();
        let [round, plain] = ["round", "plain"].map(|name| t.path().join(name));
        std::os::unix::fs::symlink(&round, &round).unwrap();
        std::fs::create_dir(&plain).unwrap();
        assert!(may_be_the_same(&round, &plain));
        assert!(!may_be_the_same(t.path(), &plain));
    }

    /// A checkout whose changes came only in part is not a clean one, and a commit that came only in part is none.
    #[test]
    fn what_git_said_only_in_part_is_not_known() {
        use paddock_proc::{Outcome::Exited, Output};
        let tree = Path::new("the tree");
        let run = |stdout, stderr| Output::fake(Exited(Default::default()), stdout, stderr);
        let table = [
            (run("", ""), Some("")),
            (run(" abc\n", ""), Some("abc")),
            (run("", "a warning").cut_stderr(), Some("")),
            (run("", "").cut_stdout(), None),
            (run("ab", "").cut_stdout(), None),
        ];
        for (out, want) in table {
            assert_eq!(git_said(tree, &out).as_deref(), want, "{out:?}");
        }
    }

    #[test]
    fn a_checkout_that_cannot_be_read_is_named_with_the_reason() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(t.path().join(".git"), "no name of a folder").unwrap();
        let line = renew_step("./dev run", t.path(), t.path(), t.path());
        assert!(
            line.contains("is a checkout is not known")
                && line.contains("does not name a git folder"),
            "{line}"
        );
        assert!(line.ends_with(ONCE_MORE), "{line}");
    }

    /// The way back names the checkout that the program is from. One that cannot be looked at is not taken for one that is gone.
    #[test]
    fn a_checkout_that_cannot_be_looked_at_is_named_in_the_way_back() {
        let t = tempfile::tempdir().unwrap();
        let (dir, tree) = (t.path().join("front"), t.path().join("tree"));
        std::fs::create_dir(&dir).unwrap();
        let left = crate::front::settings::Left {
            state: dir.clone(),
            runs: dir.clone(),
            called: "./dev run".into(),
            tree: Some(tree.clone()),
            program: "one".into(),
            commit: None,
        };
        crate::front::settings::write(&dir, &left).unwrap();
        let ways = || ways_of(&Around::default(), &dir, t.path());
        assert!(!ways().renew.contains("not known"), "it is gone");
        // A link to itself: nobody can follow it.
        std::os::unix::fs::symlink(&tree, &tree).unwrap();
        let said = ways();
        assert!(!said.repair.contains("cd "), "{}", said.repair);
        assert!(
            said.renew.contains(&tree.display().to_string())
                && said.renew.contains("is not known: "),
            "{}",
            said.renew
        );
    }

    /// A stop that the system refuses to tell of is said, and the others are asked for all the same.
    #[test]
    fn a_stop_that_is_not_heard_is_said() {
        let signals = Signals {
            int: Arc::default(),
            term: Arc::default(),
            hup: Arc::default(),
            any: Arc::default(),
        };
        assert_eq!(signals.ask(&|_, _| Ok(())), None);
        let asked = std::cell::Cell::new(0);
        let said = signals.ask(&|_, _| {
            asked.set(asked.get() + 1);
            match asked.get() {
                1 => Err(std::io::Error::other("no room for a handler")),
                _ => Ok(()),
            }
        });
        assert!(
            said.is_some_and(|said| said.contains("no room for a handler")),
            "it is said"
        );
        assert_eq!(asked.get(), 6);
    }
}
