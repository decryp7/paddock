//! Running the checks of the due generators: bounded, each command and duration logged, all side by side except the heavy ones
//! of one workspace, which share a build folder ([`lanes`]). A check that cannot run is NOT MEASURED, never a pass (ER-33, ADR 0089): a missing tool, a file the
//! entry requires, a timeout.

use super::registry::{Cost, Generator};
use paddock_ci_config::settings::PADDOCK_DEV_TARGET_DIR;
use paddock_cli::{CheckId, Finding, Outcome, Reason, Subject, ToolVersion, UnixSeconds, Unmeasured, measure};
use paddock_env::{There, there};
use paddock_proc::command;
use paddock_run::launch::{By, Target};
use paddock_run::program::{Around, Job};
use paddock_run::runner::{Given, Over, RunOpts};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How long nothing may move of a check or its build until it is ended. However long it takes, one that works is waited for.
pub const STALL: Duration = crate::ci_tool::BUILD_STALL;

/// What a started command did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ran {
    /// It ran to the end.
    Exited {
        /// Its exit status (`None`: ended by a signal).
        code: Option<i32>,
        /// The last lines it printed (stderr, then stdout), on one line.
        tail: String,
        /// Everything it printed (capped), for the drift markers.
        text: String,
    },
    /// It could not be started (a program that is not installed): the text says which.
    Unavailable(String),
    /// Nothing of it moved for [`STALL`], and its tree was ended.
    Hung,
    /// It wrote more than the output cap and its tree was ended.
    OutputCap,
}

impl Ran {
    /// A finished run with this status and output (the whole output is the tail).
    pub fn exit(code: i32, output: &str) -> Ran {
        Ran::Exited {
            code: Some(code),
            tail: output.to_string(),
            text: output.to_string(),
        }
    }
}

/// How one check is to be started beyond its command.
#[derive(Debug, Clone, Copy)]
pub struct Spec<'a> {
    /// The generator's id: the name of the step.
    pub id: &'a str,
    /// The entry's `cwd`: one kept build folder per workspace.
    pub workspace: &'a str,
}

/// Starts programs; faked in tests.
pub trait Runner: Sync {
    /// Runs `argv` in `dir` until it ends or doesn't get on.
    fn run(&self, dir: &Path, argv: &[String], spec: &Spec) -> Ran;
    /// Whether `path` exists (the `requires` of an entry). `Err`: not known.
    fn exists(&self, path: &Path) -> std::io::Result<bool>;
    /// What a check of the tree at `root` is about: its head and a digest of the working tree the checks read.
    fn subject(&self, root: &Path) -> Subject;
}

/// The program as the OS can start it: on Windows `npm` is `npm.cmd` and is found on the `PATH` with its extension.
fn resolve(program: &str) -> String {
    if !cfg!(windows) || program.contains(['/', '\\']) {
        return program.to_string();
    }
    // Windows finds a variable by its name in any case.
    let path = crate::process_env::var("PATH").unwrap_or_default();
    let exts = crate::pathfind::extensions(crate::process_env::var("PATHEXT").as_deref());
    crate::pathfind::find_program(&path, program, true, &exts).map_or_else(|| program.to_string(), |p| p.to_string_lossy().into_owned())
}

/// The command a generator's program runs as: the whole environment as the runner has it (the process's, in production; the
/// program is looked up on its PATH), cleared through the one clearing function, which keeps the restricting variables as the map has
/// them (ER-47), then set. No job number is added: the caller's own `CARGO_BUILD_JOBS` is in the map, and cargo's default applies otherwise.
fn base_command(program: impl AsRef<std::ffi::OsStr>, env: &HashMap<String, String>, dir: &Path) -> std::process::Command {
    let mut cmd = command(program);
    paddock_env::clear_env_from(&mut cmd, &[], |k| env.get(k).map(std::ffi::OsString::from));
    cmd.envs(env).current_dir(dir);
    // The prompt policy last (ER-47, named: paddock_env::command::no_prompts): no standard input, no toolchain auto-install.
    paddock_env::command::no_prompts(&mut cmd);
    cmd
}

#[cfg(test)]
mod command_tests {
    use super::*;

    #[test]
    fn a_restricting_variable_in_the_map_reaches_the_built_command() {
        let mut env: HashMap<String, String> = HashMap::new();
        env.insert("PATH".into(), "/bin".into());
        env.insert("PADDOCK_DEV_DOWNLOAD".into(), "0".into());
        env.insert("RUSTUP_AUTO_INSTALL".into(), "0".into());
        let cmd = base_command("x", &env, Path::new("."));
        let got: Vec<(String, String)> = cmd
            .get_envs()
            .filter_map(|(k, v)| v.map(|v| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned())))
            .collect();
        for (k, v) in [("PADDOCK_DEV_DOWNLOAD", "0"), ("RUSTUP_AUTO_INSTALL", "0")] {
            assert!(got.contains(&(k.to_string(), v.to_string())), "{k}: {got:?}");
        }
        // The prompt policy: standard input closed, the install ban pinned even where the map says otherwise.
        let mut loose = env.clone();
        loose.insert("RUSTUP_AUTO_INSTALL".into(), "1".into());
        let cmd = base_command("x", &loose, Path::new("."));
        assert!(
            cmd.get_envs()
                .any(|(k, v)| k == "RUSTUP_AUTO_INSTALL" && v == Some(std::ffi::OsStr::new("0"))),
            "the ban was not pinned"
        );
        // Positive control: a variable that is not in the map is not taken from the process.
        assert!(!got.iter().any(|(k, _)| k == "CARGO_NET_OFFLINE"), "{got:?}");
    }
}

/// The real runner: bounded and started through `paddock-proc`. Every check runs with no job number of ours (the caller's own `CARGO_BUILD_JOBS` passes through)
/// and its workspace's kept `CARGO_TARGET_DIR` under the build-folder root, as a step of `run` ([`crate::run_step::run`]).
pub struct Real {
    root: PathBuf,
    env: HashMap<String, String>,
    /// Build-folder roots tried when `PADDOCK_DEV_TARGET_DIR` is not set (`./dev disk`'s configured roots), first that exists.
    default_roots: Vec<PathBuf>,
    /// The local sccache wrapper (`None`: off, or a test; [`crate::local_sccache`]).
    wrapper: crate::local_sccache::Lazy,
    /// What `run` is told of this repository; looked up by the first check that runs.
    around: std::sync::OnceLock<Around>,
    /// [`STALL`], or less in a test.
    pub stall: Duration,
}

impl Real {
    /// The runner for the checkout at `root`, with the process's environment.
    pub fn new(root: &Path) -> Real {
        let env: HashMap<String, String> = crate::process_env::vars().collect();
        // The roots `./dev disk` tracks (PADDOCK_DISK_ROOTS, else its defaults): no machine path is named here.
        let roots = crate::disk::config::Settings::resolve(
            crate::kept_names::For::Kept(crate::kept_names::Kept::GenCheck),
            &crate::disk::config::CommonArgs::default(),
            &|k| env.get(k).cloned(),
        )
        .roots;
        let wrapper = crate::local_sccache::Lazy::on_demand(env.clone());
        Real {
            wrapper,
            ..Real::with(root, env, roots, None)
        }
    }

    /// The same with an explicit environment and default roots (tests).
    pub fn with(root: &Path, env: HashMap<String, String>, default_roots: Vec<PathBuf>, around: Option<Around>) -> Real {
        Real {
            root: root.to_path_buf(),
            env,
            default_roots,
            wrapper: crate::local_sccache::Lazy::off(),
            around: around.map(Into::into).unwrap_or_default(),
            stall: STALL,
        }
    }

    /// The folder that holds the build folders of this checkout and of no other: `<root>/gen-check/<worktree>`.
    pub fn kept_folder(&self) -> Result<PathBuf, String> {
        let key = crate::kept_folders::worktree_key(&self.root);
        Ok(self.build_root()?.join(crate::kept_folders::GEN_CHECK_CONTAINER).join(key))
    }

    /// The kept build folder of a workspace: `<root>/gen-check/<worktree>/<workspace>`, one per worktree (ER-51, AGENTS.md "Build
    /// folders": a folder shared by trees of different ages lets cargo's mtime check skip a build.rs, train ai), where the root is `PADDOCK_DEV_TARGET_DIR`, else the
    /// first of `./dev disk`'s configured roots that exists. Never inside the checkout and never under `$HOME` (ER-14: the
    /// internal disk), and never on a disk that is not configured.
    pub fn target_dir(&self, workspace: &str) -> Result<PathBuf, String> {
        let slug: String = workspace.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let key_dir = self.kept_folder()?;
        let dir = key_dir.join(if slug == "-" { "root".to_string() } else { slug });
        if dir.starts_with(&self.root) {
            return Err(format!(
                "the build folder {} is inside the checkout; point PADDOCK_DEV_TARGET_DIR outside it",
                dir.display()
            ));
        }
        // The owner record of the worktree's folder names the worktree it serves: `./dev worktree drop` removes the folder with it and
        // `./dev disk clean` finds it once the worktree is gone (crate::kept_folders; `docs/kept-folders.toml`, entry `gen-check`).
        crate::kept_folders::record_owner(&key_dir, "dev:gen-check", &self.root)
            .map_err(|e| format!("cannot record the owner of the build folder {}: {e}", key_dir.display()))?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("cannot make the build folder {}: {e}", dir.display()))?;
        Ok(dir)
    }

    /// The root the kept build folders live under: `PADDOCK_DEV_TARGET_DIR`, else the first of `./dev disk`'s configured roots that
    /// exists; refused under `$HOME` (ER-14).
    fn build_root(&self) -> Result<PathBuf, String> {
        let configured = self
            .env
            .get(PADDOCK_DEV_TARGET_DIR.name)
            .filter(|d| !d.is_empty())
            .map(PathBuf::from);
        let base = configured
            // One that cannot be looked at is taken too: making a folder in it says why.
            .or_else(|| self.default_roots.iter().find(|r| !matches!(there(r.metadata()), There::No)).cloned())
            .ok_or("there is no build-folder root: set PADDOCK_DEV_TARGET_DIR (generator builds never go inside the worktree or under ~, and not onto a disk that is not configured)")?;
        if let Some(home) = self.env.get("HOME").filter(|h| !h.is_empty()).map(PathBuf::from) {
            let inside = paddock_env::home_guard::inside_home(&base.to_string_lossy(), &home, &self.root).map_err(|why| {
                format!(
                    "whether the build-folder root {} is under your home folder is not known: {why}; set PADDOCK_DEV_TARGET_DIR to a folder on a build disk",
                    base.display()
                )
            })?;
            if inside {
                return Err(format!(
                    "the build-folder root {} is under your home folder ({}), the internal disk; set PADDOCK_DEV_TARGET_DIR to a folder on a build disk",
                    base.display(),
                    home.display()
                ));
            }
        }
        Ok(base)
    }
}

/// The most a check may print, of its output and of its errors: one that prints more is ended, and nothing is read out of a part.
const MOST: usize = 1 << 22;

/// What a check prints, kept in memory.
#[derive(Default)]
struct Kept {
    out: Mutex<Vec<u8>>,
    err: Mutex<Vec<u8>>,
    full: AtomicBool,
}

impl Kept {
    fn keep(&self, at: &Mutex<Vec<u8>>, piece: &[u8]) -> std::io::Result<()> {
        let mut kept = at.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.len() + piece.len() > MOST {
            self.full.store(true, Ordering::SeqCst);
        } else {
            kept.extend_from_slice(piece);
        }
        Ok(())
    }

    /// The errors, then the output.
    fn text(&self) -> String {
        let of = |at: &Mutex<Vec<u8>>| String::from_utf8_lossy(&at.lock().unwrap_or_else(PoisonError::into_inner)).into_owned();
        format!("{}\n{}", of(&self.err), of(&self.out))
    }
}

impl Target for Kept {
    fn out(&self, piece: &[u8]) -> std::io::Result<()> {
        self.keep(&self.out, piece)
    }
    fn err(&self, piece: &[u8]) -> std::io::Result<()> {
        self.keep(&self.err, piece)
    }
    fn one_place(&self) -> bool {
        false
    }
}

/// What a step that is over means for the check. Kept apart from the start of the program so that every outcome is tested on its own.
pub(super) fn ran_from(over: &Over, text: String, full: bool) -> Ran {
    match over.by {
        None => Ran::Unavailable(over.why.clone()),
        Some(_) if full => Ran::OutputCap,
        Some(By::Limit | By::Still | By::Judge(_)) => Ran::Hung,
        Some(By::Itself | By::Stop(_)) => Ran::Exited {
            code: over.status.and_then(|s| s.code()),
            tail: tail(&text),
            text,
        },
    }
}

impl Runner for Real {
    fn run(&self, dir: &Path, argv: &[String], spec: &Spec) -> Ran {
        let target = match self.target_dir(spec.workspace) {
            Ok(t) => t,
            Err(why) => return Ran::Unavailable(why),
        };
        let mut full: Vec<String> = Vec::new();
        // A cargo call whose subcommand takes `--config` gets the folder there; anything else (a script, `npm`, an external subcommand such as
        // `cargo hakari`) keeps the variable, as there is no argument to put it in, and is not compiled through the wrapper.
        let cargo = argv
            .split_first()
            .is_some_and(|(p, rest)| crate::cargo_target::is_cargo(p) && crate::cargo_target::takes_config(rest));
        match (cargo, argv.split_first()) {
            (true, Some((p, rest))) => {
                full.push(p.clone());
                full.extend(crate::cargo_target::with_target_dir(rest, &target.to_string_lossy()));
            }
            _ => full.extend(argv.iter().cloned()),
        }
        if full.is_empty() {
            return Ran::Unavailable("the entry names no command".into());
        }
        let make = |words: &[String]| {
            let mut cmd = base_command(resolve(&words[0]), &self.env, dir);
            // A cargo call got its build folder as configuration above (sccache hashes `CARGO_TARGET_DIR`: crate::cargo_target) and
            // compiles through the local sccache; a program that starts cargo itself (a script, `npm`) keeps the variable, as there is no
            // argument to put it in.
            cmd.args(&words[1..]);
            if cargo {
                cmd.env_remove("CARGO_TARGET_DIR").env_remove("CARGO_BUILD_TARGET_DIR");
                // The same decision as the push gates: the wrapper's variables, or the shim told to run without the cache.
                let call = crate::local_sccache::apply_or_off(crate::ci_tool::ToolCall::new("cargo"), self.wrapper.get(), &self.env);
                cmd.envs(call.child_env(&HashMap::new()));
            } else {
                cmd.env("CARGO_TARGET_DIR", &target);
            }
            cmd
        };
        let kept = Arc::new(Kept::default());
        let job = Job {
            name: &format!("gen-{}", spec.id),
            given: Given {
                argv: paddock_run::safe::Argv::new(full),
                command: Box::new(make),
                target: Arc::clone(&kept) as Arc<dyn Target>,
                started: None,
            },
            opts: RunOpts {
                stall: Some(self.stall),
                ..RunOpts::default()
            },
            row: None,
        };
        let over = crate::run_step::run(
            &self.root,
            &self.env,
            self.around.get_or_init(|| crate::run_step::around(&self.root, &self.env)),
            job,
            &kept.full,
        );
        ran_from(&over, kept.text(), kept.full.load(Ordering::SeqCst))
    }

    fn exists(&self, path: &Path) -> std::io::Result<bool> {
        path.try_exists()
    }

    fn subject(&self, root: &Path) -> Subject {
        crate::subject::working_tree(root)
    }
}

/// The last non-empty lines of a command's output, on one line.
fn tail(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines[lines.len().saturating_sub(4)..].join(" | ")
}

/// What a tool says when it could not run at all (a missing module, command, subcommand or test target, a build that does not
/// compile), which is not drift: the check did not look.
pub fn broken_tool(text: &str) -> Option<&'static str> {
    // Ordered: the first sign found wins. A missing prerequisite comes before "could not compile", because cargo prints both when the
    // link of a crate fails for want of it (decision 356: ts-debrief-wire said "does not compile" when libduckdb was missing).
    const SIGNS: [(&str, &str); 11] = [
        (
            "library 'duckdb' not found",
            "libduckdb is not set up; run `./dev worktree ready --needs libduckdb`",
        ),
        ("ERR_MODULE_NOT_FOUND", "a Node module is missing; run `npm ci`"),
        ("Cannot find module", "a Node module is missing; run `npm ci`"),
        ("command not found", "a program is not installed"),
        ("no such command", "a cargo subcommand is not installed"),
        ("no such subcommand", "a cargo subcommand is not installed"),
        ("could not find `Cargo.toml`", "there is no Cargo.toml in the folder"),
        ("could not compile", "the code does not compile"),
        ("no test target named", "the test target does not exist"),
        ("did not match any packages", "the package does not exist"),
        ("error: unexpected argument", "the command line is wrong"),
    ];
    SIGNS.iter().find(|(sign, _)| text.contains(sign)).map(|(_, why)| *why)
}

/// The exit statuses that say "could not look" whatever the tool: 126 and 127 (the shell could not start the program) and 6
/// (ADR 0089's not measured, which a check script uses for a missing precondition).
fn status_says_not_measured(code: i32) -> bool {
    matches!(code, 6 | 126 | 127)
}

/// What is said of a [`Ran::Hung`].
const NOT_GOT_ON: &str = "nothing of it moved for 30 minutes, so it was ended";

/// One generator's result.
#[derive(Debug, Clone)]
pub struct Checked {
    /// The generator id.
    pub id: String,
    /// The check as typed.
    pub line: String,
    /// The regenerate command as typed.
    pub regenerate: String,
    /// Fast or heavy.
    pub cost: Cost,
    /// What it found: an [`Outcome`] made by `measure` (the check's exit 0 is the probe inside it), or not measured.
    pub outcome: Outcome,
    /// How long it took (zero when it did not run).
    pub took: Duration,
    /// How long its build phase took (`None`: the entry has no build, or it never started).
    pub built: Option<Duration>,
    /// The entry's `needs`: the prerequisites a NOT MEASURED result names in its next step.
    pub needs: Vec<String>,
}

/// What runs side by side: each fast check in a lane of its own, and one lane for the heavy checks of a workspace, in the order of `due`.
/// They build in one folder, which cargo locks, so two of them would only wait for each other, and the second finds what the first built.
fn lanes(due: &[&Generator]) -> Vec<Vec<usize>> {
    let mut lanes: Vec<Vec<usize>> = Vec::new();
    for (i, g) in due.iter().enumerate() {
        let shared = |lane: &&mut Vec<usize>| {
            let first = due[lane[0]];
            g.cost == Cost::Heavy && first.cost == Cost::Heavy && first.cwd == g.cwd
        };
        match lanes.iter_mut().find(shared) {
            Some(lane) => lane.push(i),
            None => lanes.push(vec![i]),
        }
    }
    lanes
}

/// Runs the checks of `due` in `root`, all [`lanes`] at once. Results are in the order of `due`. `log` gets one line when a check starts and one when it ends.
pub fn execute(root: &Path, due: &[&Generator], runner: &dyn Runner, log: &(dyn Fn(&str) + Sync)) -> Vec<Checked> {
    let subject = runner.subject(root);
    let slots: Vec<Mutex<Option<Checked>>> = due.iter().map(|_| Mutex::new(None)).collect();
    std::thread::scope(|s| {
        let (slots, subject) = (&slots, &subject);
        for lane in lanes(due) {
            s.spawn(move || {
                for i in lane {
                    store(&slots[i], one(root, due[i], runner, subject, log));
                }
            });
        }
    });
    slots
        .into_iter()
        .zip(due)
        .map(|(m, g)| {
            m.into_inner().unwrap_or_else(PoisonError::into_inner).unwrap_or_else(|| Checked {
                id: g.id.clone(),
                line: g.check_line(),
                regenerate: g.regenerate_line(),
                cost: g.cost,
                outcome: Outcome::NotMeasured(Reason::new("the check did not run (a worker ended early)")),
                took: Duration::ZERO,
                built: None,
                needs: g.needs.clone(),
            })
        })
        .collect()
}

/// A check that failed: drift only when it says so (a failing finding). A crash, a missing tool, a build that does not compile, a
/// status that means "could not look", or (when the entry names `drift_marker`s) a failure that carries none of them is NOT
/// MEASURED.
pub fn classify_failure(g: &Generator, code: Option<i32>, tail: &str, text: &str) -> Result<Vec<Finding>, Unmeasured> {
    let not = |why: String| Err(Unmeasured::NotMeasured(Reason::new(why)));
    if let Some(c) = code.filter(|c| status_says_not_measured(*c)) {
        return not(format!("it ended with status {c} (could not look): {tail}"));
    }
    if code.is_none() {
        return not(format!("it was ended by a signal: {tail}"));
    }
    if let Some(why) = broken_tool(text) {
        return not(format!("the tool did not run to a verdict ({why}): {tail}"));
    }
    if !g.drift_marker.is_empty() && !g.drift_marker.iter().any(|m| text.contains(m.as_str())) {
        return not(format!(
            "it failed without saying the files are stale (expected one of {:?}), so it did not reach a verdict: {tail}",
            g.drift_marker
        ));
    }
    Ok(vec![Finding::failing(tail)])
}

fn store(slot: &Mutex<Option<Checked>>, c: Checked) {
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(c);
}

fn one(root: &Path, g: &Generator, runner: &dyn Runner, subject: &Subject, log: &(dyn Fn(&str) + Sync)) -> Checked {
    let mut built = None;
    let done = |outcome: Outcome, took: Duration, built: Option<Duration>| Checked {
        id: g.id.clone(),
        line: g.check_line(),
        regenerate: g.regenerate_line(),
        cost: g.cost,
        outcome,
        took,
        built,
        needs: g.needs.clone(),
    };
    let dir = root.join(&g.cwd);
    let looked = g.requires.iter().map(|r| (r, root.join(r))).chain([(&g.cwd, dir.clone())]);
    if let Some((what, e)) = looked.into_iter().find_map(|(r, p)| Some((r, runner.exists(&p).err()?))) {
        let why = format!("whether {what} is on this tree is not known: {e}");
        log(&format!("gen {}: NOT MEASURED, {why}", g.id));
        return done(Outcome::NotMeasured(Reason::new(why)), Duration::ZERO, None);
    }
    // conformance: dropped-error — the same look failed above, which ended the check
    let is_missing = |p: &Path| matches!(runner.exists(p), Ok(false));
    if let Some(missing) = g.requires.iter().find(|r| is_missing(&root.join(r))) {
        let c = done(
            Outcome::NotMeasured(Reason::new(format!(
                "not on this tree: {missing} is missing (the check needs it: install or build what provides it, or merge the branch that adds it)"
            ))),
            Duration::ZERO,
            None,
        );
        log(&format!("gen {}: NOT MEASURED, not on this tree ({missing} is missing)", g.id));
        return c;
    }
    if is_missing(&dir) {
        let why = format!("the folder {} does not exist on this tree", g.cwd);
        log(&format!("gen {}: NOT MEASURED, {why}", g.id));
        return done(Outcome::NotMeasured(Reason::new(why)), Duration::ZERO, None);
    }
    let spec = Spec {
        id: &g.id,
        workspace: &g.cwd,
    };
    // Phase 1, the build: with its own logged duration (ER-27).
    if !g.build.is_empty() {
        log(&format!("gen {}: building [{}] {}", g.id, g.cost.name(), g.build_line()));
        let start = Instant::now();
        let ran = runner.run(&dir, &g.build, &spec);
        let took = start.elapsed();
        built = Some(took);
        if let Some(why) = build_failed(ran) {
            log(&format!("gen {}: build NOT MEASURED in {:.1}s", g.id, took.as_secs_f64()));
            return done(Outcome::NotMeasured(Reason::new(why)), Duration::ZERO, built);
        }
        log(&format!("gen {}: built in {:.1}s", g.id, took.as_secs_f64()));
    }
    log(&format!("gen {}: running [{}] {}", g.id, g.cost.name(), g.check_line()));
    let start = Instant::now();
    let ran = runner.run(&dir, &g.check, &spec);
    let took = start.elapsed();
    if !g.build.is_empty()
        && let Ran::Exited { text, .. } = &ran
        && let compiled = text
            .lines()
            .filter(|l| l.trim_start().starts_with("Compiling "))
            .map(str::trim)
            .collect::<Vec<_>>()
        && !compiled.is_empty()
    {
        log(&format!(
            "::warning::gen {}: the check compiled after its build phase ({}{}), so its build [{}] does not build what it runs and the run was timed with a build in it. Next: make `build` in {} match the check's package, targets and features",
            g.id,
            compiled.iter().take(3).copied().collect::<Vec<_>>().join("; "),
            if compiled.len() > 3 {
                format!("; and {} more", compiled.len() - 3)
            } else {
                String::new()
            },
            g.build_line(),
            super::registry::PATH
        ));
    }
    let tool = ToolVersion::new(concat!("paddock-dev ", env!("CARGO_PKG_VERSION")));
    let outcome = measure(
        CheckId::new(format!("gen:{}", g.id)),
        subject.clone(),
        tool,
        UnixSeconds::now(),
        || {
            let not = |why: String| Err(Unmeasured::NotMeasured(Reason::new(why)));
            match ran {
                // The check's own exit 0 is the probe: only `measure` turns it into a pass.
                Ran::Exited { code: Some(0), .. } => Ok(Vec::new()),
                Ran::Exited { code, tail, text } => classify_failure(g, code, &tail, &text),
                Ran::Unavailable(why) => not(why),
                Ran::Hung => not(NOT_GOT_ON.into()),
                Ran::OutputCap => not("it wrote more output than the cap (4 MiB) and was ended".into()),
            }
        },
    );
    let word = match &outcome {
        Outcome::Clean(_) => "current",
        Outcome::Findings(_) => "STALE",
        _ => "NOT MEASURED",
    };
    log(&format!("gen {}: {word} in {:.1}s", g.id, took.as_secs_f64()));
    done(outcome, took, built)
}

/// Why a build phase gave no binary to run (`None`: it built). A build that did not finish is never drift: NOT MEASURED.
fn build_failed(ran: Ran) -> Option<String> {
    match ran {
        Ran::Exited { code: Some(0), .. } => None,
        Ran::Exited { code, tail, text } => Some(format!(
            "the build phase failed ({}), so the check did not run{}: {tail}",
            code.map_or_else(|| "ended by a signal".to_string(), |c| format!("status {c}")),
            broken_tool(&text).map(|w| format!(" ({w})")).unwrap_or_default()
        )),
        Ran::Unavailable(why) => Some(format!("the build phase could not start: {why}")),
        Ran::Hung => Some(format!(
            "the build phase was ended: {NOT_GOT_ON}. Next: build it once by hand to see why"
        )),
        Ran::OutputCap => Some("the build phase wrote more output than the cap (4 MiB) and was ended".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heavy_checks_of_one_workspace_share_a_lane_and_every_other_check_has_its_own() {
        let entry = |(id, cwd, cost): (&str, &str, &str)| {
            format!(
                "[[generator]]\nid = \"{id}\"\nwhat = \"w\"\ncheck = [\"x\"]\nregenerate = \"r\"\npaths = [\"p\"]\ncwd = \"{cwd}\"\ncost = \"{cost}\"\n"
            )
        };
        let entries = [
            ("lock", "crates", "fast"),
            ("hakari", "crates", "heavy"),
            ("golden", "tool", "heavy"),
            ("list", "crates", "fast"),
            ("include", "crates", "heavy"),
            ("plan", "tool", "heavy"),
        ];
        let text: String = std::iter::once("version = 1\n".into()).chain(entries.map(entry)).collect();
        let registry = super::super::registry::Registry::parse(&text).unwrap();
        let due: Vec<&Generator> = registry.generators.iter().collect();
        assert_eq!(lanes(&due), [vec![0], vec![1, 4], vec![2, 5], vec![3]]);
        assert!(lanes(&[]).is_empty());
    }

    #[test]
    fn the_text_of_a_hung_check_names_the_time_of_its_guard() {
        assert!(NOT_GOT_ON.contains(&format!("{} minutes", STALL.as_secs() / 60)));
    }

    #[test]
    fn a_tool_that_could_not_run_is_not_drift() {
        assert!(broken_tool("Error [ERR_MODULE_NOT_FOUND]: Cannot find package 'x'").is_some());
        assert!(broken_tool("sh: cargo-hakari: command not found").is_some());
        assert!(broken_tool("error: could not compile `x`").is_some());
        assert!(broken_tool("error: no test target named `shell`").is_some());
        assert!(broken_tool("error: no such command: `hakari`").is_some());
        assert_eq!(broken_tool("messages.xlf is stale"), None);
    }

    /// Decision 356: a link that fails for a missing libduckdb also prints `could not compile`; the answer names the prerequisite and the
    /// command that makes it, never "the code does not compile" (seen: ts-debrief-wire in a worktree without libduckdb).
    #[test]
    fn a_missing_libduckdb_is_named_as_the_prerequisite_even_when_cargo_says_it_could_not_compile() {
        let cargo = "  = note: ld: library 'duckdb' not found\nerror: could not compile `debrief-store` (lib) due to 1 previous error";
        assert_eq!(
            broken_tool(cargo),
            Some("libduckdb is not set up; run `./dev worktree ready --needs libduckdb`")
        );
    }

    #[test]
    fn the_tail_is_the_last_four_lines_on_one_line() {
        assert_eq!(tail("a\n\n b \nc\nd\ne\n"), "b | c | d | e");
    }
}
