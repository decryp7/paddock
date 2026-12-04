//! Running the checks of the due generators: bounded, each command and duration logged, fast ones side by side and heavy ones
//! one after another. A check that cannot run is NOT MEASURED, never a pass (ER-33, ADR 0089): a missing tool, a file the
//! entry requires, a timeout.

use super::registry::{Cost, Generator};
use paddock_cli::{CheckId, Finding, Outcome, Reason, Subject, ToolVersion, UnixSeconds, Unmeasured, measure};
use paddock_proc::{Limits, command, run_bounded};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The longest a check may run, by its cost class. These are hang guards, not measurements: a fast check is a script over files
/// (seconds), a heavy one may build a workspace on a loaded machine (a cold `cargo test --workspace` is the longest known).
pub fn limit(cost: Cost) -> Duration {
    match cost {
        Cost::Fast => Duration::from_secs(300),
        Cost::Heavy => Duration::from_secs(1800),
    }
}
/// The longest the build phase of an entry with `build` may take: a hang guard of its own, so a cold build never counts against
/// the run's guard ([`limit`]). Measured: see [`BUILD_LIMIT_SOURCE`].
pub fn build_limit() -> Duration {
    BUILD_LIMIT
}
const BUILD_LIMIT: Duration = Duration::from_secs(BUILD_LIMIT_SECS);
/// About 4x the measured cold build of the largest entry (`ts-debrief-wire`: 866 s at load 29 to 42, 2 jobs, no sccache; recorded in
/// [`BUILD_LIMIT_SOURCE`]); train 10 needed more than 1800 s for build plus run under heavier load. A hang guard, not a budget.
const BUILD_LIMIT_SECS: u64 = 3600;
/// Where the build bound's measurement is recorded (rule 48).
pub const BUILD_LIMIT_SOURCE: &str = "docs/benchmarks.md, \"gen check: cold build of a generator's test binary\"";
/// Fast checks that run at once: scripts over files, not builds.
const PARALLEL: usize = 4;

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
    /// It did not finish within the limit and its tree was ended.
    TimedOut,
    /// It never got the machine-wide heavy slot within the limit (the text says who held it).
    SlotWait(String),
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

/// How one check is to be started beyond its command: through the machine-wide heavy slot or not, and for which workspace (its
/// folder), whose kept build folder it gets.
#[derive(Debug, Clone, Copy)]
pub struct Spec<'a> {
    /// A heavy entry queues for the slot the push gate uses (ER-24), so it never builds beside another heavy step.
    pub heavy: bool,
    /// The entry's `cwd`: one kept build folder per workspace.
    pub workspace: &'a str,
}

/// Starts programs; faked in tests.
pub trait Runner: Sync {
    /// Runs `argv` in `dir`, ending it after `limit` (the wait for the slot counts).
    fn run(&self, dir: &Path, argv: &[String], limit: Duration, spec: &Spec) -> Ran;
    /// Whether `path` exists (the `requires` of an entry).
    fn exists(&self, path: &Path) -> bool;
    /// What a check of the tree at `root` is about: its head and a digest of the working tree the checks read.
    fn subject(&self, root: &Path) -> Subject;
}

/// The program as the OS can start it: on Windows `npm` is `npm.cmd` and is found on the `PATH` with its extension.
fn resolve(program: &str) -> String {
    if !cfg!(windows) || program.contains(['/', '\\']) {
        return program.to_string();
    }
    let path = std::env::var("PATH").or_else(|_| std::env::var("Path")).unwrap_or_default();
    let exts = crate::pathfind::extensions(std::env::var("PATHEXT").ok().as_deref());
    crate::pathfind::find_program(&path, program, true, &exts).map_or_else(|| program.to_string(), |p| p.to_string_lossy().into_owned())
}

/// The command a generator's program runs as: the whole environment as the runner has it (the process's, in production; the
/// program is looked up on its PATH), cleared through the one clearing function, which keeps the restricting variables as the map has
/// them (ER-47), then set, with `CARGO_BUILD_JOBS`.
fn base_command(program: impl AsRef<std::ffi::OsStr>, env: &HashMap<String, String>, dir: &Path, jobs: String) -> std::process::Command {
    let mut cmd = command(program);
    paddock_env::clear_env_from(&mut cmd, &[], |k| env.get(k).map(std::ffi::OsString::from));
    cmd.envs(env).current_dir(dir).env("CARGO_BUILD_JOBS", jobs);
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
        let cmd = base_command("x", &env, Path::new("."), "2".into());
        let got: Vec<(String, String)> = cmd
            .get_envs()
            .filter_map(|(k, v)| v.map(|v| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned())))
            .collect();
        for (k, v) in [
            ("PADDOCK_DEV_DOWNLOAD", "0"),
            ("RUSTUP_AUTO_INSTALL", "0"),
            ("CARGO_BUILD_JOBS", "2"),
        ] {
            assert!(got.contains(&(k.to_string(), v.to_string())), "{k}: {got:?}");
        }
        // The prompt policy: standard input closed, the install ban pinned even where the map says otherwise.
        let mut loose = env.clone();
        loose.insert("RUSTUP_AUTO_INSTALL".into(), "1".into());
        let cmd = base_command("x", &loose, Path::new("."), "2".into());
        assert!(
            cmd.get_envs()
                .any(|(k, v)| k == "RUSTUP_AUTO_INSTALL" && v == Some(std::ffi::OsStr::new("0"))),
            "the ban was not pinned"
        );
        // Positive control: a variable that is not in the map is not taken from the process.
        assert!(!got.iter().any(|(k, _)| k == "CARGO_NET_OFFLINE"), "{got:?}");
    }
}

/// The real runner: bounded and started through `paddock-proc`. Every check runs with `CARGO_BUILD_JOBS` (the caller's, else 2)
/// and its workspace's kept `CARGO_TARGET_DIR` under the build-folder root; a heavy one is queued through `throttle`.
pub struct Real {
    root: PathBuf,
    env: HashMap<String, String>,
    /// Build-folder roots tried when `PADDOCK_DEV_TARGET_DIR` is not set (`./dev disk`'s configured roots), first that exists.
    default_roots: Vec<PathBuf>,
    /// The heavy built from the tree, held for this whole run (never the shared cache path: see `tool_cache::Held`).
    built_throttle: OnceLock<Result<crate::tool_cache::Held, String>>,
    /// The local sccache wrapper (`None`: off, or a test; [`crate::local_sccache`]).
    wrapper: crate::local_sccache::Lazy,
    /// Who the heavy builds are for: train work takes `throttle`'s priority lane ([`crate::priority`]).
    priority: crate::priority::Priority,
}

impl Real {
    /// The runner for the checkout at `root`, with the process's environment.
    pub fn new(root: &Path) -> Real {
        let env: HashMap<String, String> = crate::process_env::vars().collect();
        // The roots `./dev disk` tracks (PADDOCK_DISK_ROOTS, else its defaults): no machine path is named here.
        let roots = crate::disk::config::Settings::resolve(&crate::disk::config::CommonArgs::default(), &|k| env.get(k).cloned()).roots;
        let wrapper = crate::local_sccache::Lazy::on_demand(env.clone());
        Real {
            wrapper,
            ..Real::with(root, env, roots)
        }
    }

    /// The same with an explicit environment and default roots (tests).
    pub fn with(root: &Path, env: HashMap<String, String>, default_roots: Vec<PathBuf>) -> Real {
        Real {
            root: root.to_path_buf(),
            env,
            default_roots,
            built_throttle: OnceLock::new(),
            wrapper: crate::local_sccache::Lazy::off(),
            priority: crate::priority::Priority::Normal,
        }
    }

    /// The same, with its heavy builds for `priority` (train work goes before normal waiters in `throttle`).
    pub fn with_priority(mut self, priority: crate::priority::Priority) -> Real {
        self.priority = priority;
        self
    }

    /// The kept build folder of a workspace: `<root>/gen-check/<worktree>/<workspace>`, one per worktree (ER-51, AGENTS.md "Build
    /// folders": a folder shared by trees of different ages lets cargo's mtime check skip a build.rs, train ai), where the root is `PADDOCK_DEV_TARGET_DIR`, else the
    /// first of `./dev disk`'s configured roots that exists. Never inside the checkout and never under `$HOME` (ER-14: the
    /// internal disk), and never on a disk that is not configured.
    pub fn target_dir(&self, workspace: &str) -> Result<PathBuf, String> {
        let base = self.build_root()?;
        let slug: String = workspace.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let key_dir = base.join("gen-check").join(crate::kept_folders::worktree_key(&self.root));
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
        if !dir.exists() {
            std::fs::create_dir_all(&dir).map_err(|e| format!("cannot make the build folder {}: {e}", dir.display()))?;
        }
        Ok(dir)
    }

    /// The root the kept build folders live under: `PADDOCK_DEV_TARGET_DIR`, else the first of `./dev disk`'s configured roots that
    /// exists; refused under `$HOME` (ER-14).
    fn build_root(&self) -> Result<PathBuf, String> {
        let configured = self.env.get("PADDOCK_DEV_TARGET_DIR").filter(|d| !d.is_empty()).map(PathBuf::from);
        let base = configured
            .or_else(|| self.default_roots.iter().find(|r| r.is_dir()).cloned())
            .ok_or("there is no build-folder root: set PADDOCK_DEV_TARGET_DIR (generator builds never go inside the worktree or under ~, and not onto a disk that is not configured)")?;
        if let Some(home) = self.env.get("HOME").filter(|h| !h.is_empty()).map(PathBuf::from)
            && paddock_env::home_guard::inside_home(&base.to_string_lossy(), &home, &self.root)
        {
            return Err(format!(
                "the build-folder root {} is under your home folder ({}), the internal disk; set PADDOCK_DEV_TARGET_DIR to a folder on a build disk",
                base.display(),
                home.display()
            ));
        }
        Ok(base)
    }
}

/// What a finished run means for the check: heavy's own refusals (status 75 or 78 with its message) and a run that timed out while
/// heavy still waited for the slot (its log names the holder and never says it took the lock) are not the check's verdict. Kept apart
/// from the start of the program so that every outcome is tested on its output alone: a test that started a stand-in to time it out
/// raced the stand-in's start against the limit (run 8546, job 44050: the line came after the 1 s limit on a loaded runner).
pub(super) fn ran_from(o: &paddock_proc::Output, heavy: bool) -> Ran {
    let text = format!("{}\n{}", o.stderr_text(), o.stdout_text());
    match o.outcome {
        paddock_proc::Outcome::Exited(status) => {
            if heavy && matches!(status.code(), Some(75 | 78)) && text.contains("throttle ") {
                return Ran::Unavailable(format!(
                    "throttle gave no slot (status {}): {}",
                    status.code().unwrap_or(0),
                    tail(&text)
                ));
            }
            Ran::Exited {
                code: status.code(),
                tail: tail(&text),
                text,
            }
        }
        paddock_proc::Outcome::TimedOut => match crate::throttle::slot_wait(&text).filter(|_| heavy) {
            Some(w) => Ran::SlotWait(w),
            None => Ran::TimedOut,
        },
        paddock_proc::Outcome::OutputCap => Ran::OutputCap,
    }
}

impl Runner for Real {
    fn run(&self, dir: &Path, argv: &[String], limit: Duration, spec: &Spec) -> Ran {
        let target = match self.target_dir(spec.workspace) {
            Ok(t) => t,
            Err(why) => return Ran::Unavailable(why),
        };
        let mut full: Vec<String> = Vec::new();
        if spec.heavy {
            // The same resolver as the push gate; a heavy built from the tree goes into the configured root, not the checkout.
            let mut env = self.env.clone();
            if let Ok(root) = self.build_root() {
                env.entry("PADDOCK_DEV_TARGET_DIR".into())
                    .or_insert_with(|| root.display().to_string());
            }
            match crate::heavy_tool::throttle_command_for(
                &self.root,
                &env,
                &|p| crate::pathfind::on_path(&self.env, p),
                &self.built_throttle,
                limit,
            ) {
                Ok(prefix) => full.extend(crate::throttle::with_priority(&prefix, self.priority.is_train())),
                Err(why) => return Ran::Unavailable(format!("no machine-wide heavy slot: {why}")),
            }
        }
        // The target's own program is the first of `argv` (a heavy prefix before it is only the slot's wrapper). A cargo call whose
        // subcommand takes `--config` gets the folder there; anything else (a script, `npm`, an external subcommand such as
        // `cargo nextest`) keeps the variable, as there is no argument to put it in, and is not compiled through the wrapper.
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
        let Some((program, args)) = full.split_first() else {
            return Ran::Unavailable("the entry names no command".into());
        };
        let jobs = self
            .env
            .get("CARGO_BUILD_JOBS")
            .filter(|j| !j.is_empty())
            .cloned()
            .unwrap_or_else(|| "2".into());
        let mut cmd = base_command(resolve(program), &self.env, dir, jobs);
        // A cargo call got its build folder as configuration above (sccache hashes `CARGO_TARGET_DIR`: crate::cargo_target) and
        // compiles through the local sccache; a program that starts cargo itself (a script, `npm`) keeps the variable, as there is no
        // argument to put it in.
        cmd.args(args);
        if cargo {
            cmd.env_remove("CARGO_TARGET_DIR").env_remove("CARGO_BUILD_TARGET_DIR");
            if let Some(w) = self.wrapper.get() {
                cmd.envs(w.vars.iter().map(|(k, v)| (k, v)));
            }
        } else {
            cmd.env("CARGO_TARGET_DIR", &target);
        }
        match run_bounded(cmd, Limits::new(limit).max_output(1 << 22).stop_on_cap()) {
            Ok(o) => ran_from(&o, spec.heavy),
            Err(e) => Ran::Unavailable(e.to_string()),
        }
    }

    fn exists(&self, path: &Path) -> bool {
        path.exists()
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
    const SIGNS: [(&str, &str); 11] = [
        ("ERR_MODULE_NOT_FOUND", "a Node module is missing; run `npm ci`"),
        ("Cannot find module", "a Node module is missing; run `npm ci`"),
        ("command not found", "a program is not installed"),
        ("no such command", "a cargo subcommand is not installed"),
        ("no such subcommand", "a cargo subcommand is not installed"),
        ("could not find `Cargo.toml`", "there is no Cargo.toml in the folder"),
        ("could not compile", "the code does not compile"),
        ("no test target named", "the test target does not exist"),
        ("did not match any packages", "the package does not exist"),
        (
            "library 'duckdb' not found",
            "libduckdb is not set up; run `cargo xtask libduckdb` in apps/debrief",
        ),
        ("error: unexpected argument", "the command line is wrong"),
    ];
    SIGNS.iter().find(|(sign, _)| text.contains(sign)).map(|(_, why)| *why)
}

/// The exit statuses that say "could not look" whatever the tool: 126 and 127 (the shell could not start the program) and 6
/// (ADR 0089's not measured, which a check script uses for a missing precondition).
fn status_says_not_measured(code: i32) -> bool {
    matches!(code, 6 | 126 | 127)
}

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
    /// The entry's `setup` command: the next step of a NOT MEASURED result.
    pub setup: Option<String>,
}

/// The `setup` commands of one `gen check` run, each started at most once whatever the number of entries that name it and whatever
/// its result: the lock is held for the whole run of a setup, so a second entry that needs the same one waits and then reads its
/// result (ER-51: one holder, no two installs in one folder).
#[derive(Default)]
pub struct Setups(Mutex<std::collections::BTreeMap<String, Result<(), String>>>);

impl Setups {
    /// Runs `setup` from `root` (once per run), through the heavy slot, logged with its duration (ER-27). `Err` says why it did not
    /// leave the machine ready: it could not start, it failed, or it ran out of time.
    fn ensure(&self, g: &Generator, setup: &str, root: &Path, runner: &dyn Runner, log: &(dyn Fn(&str) + Sync)) -> Result<(), String> {
        let Ok(mut done) = self.0.lock() else {
            return Err("the record of setups run is unusable".into());
        };
        if let Some(result) = done.get(setup) {
            return result.clone();
        }
        log(&format!("gen {}: running setup `{setup}` (it is declared with auto_setup)", g.id));
        let start = Instant::now();
        let argv = vec!["sh".to_string(), "-c".to_string(), setup.to_string()];
        let spec = Spec {
            heavy: true,
            workspace: &g.cwd,
        };
        let result = match runner.run(root, &argv, build_limit(), &spec) {
            Ran::Exited { code: Some(0), .. } => Ok(()),
            Ran::Exited { code, tail, .. } => Err(format!(
                "its setup `{setup}` failed ({}): {tail}",
                code.map_or_else(|| "ended by a signal".to_string(), |c| format!("status {c}"))
            )),
            Ran::Unavailable(why) => Err(format!("its setup `{setup}` could not start: {why}")),
            Ran::SlotWait(who) => Err(format!("its setup `{setup}` never got the machine-wide heavy slot ({who})")),
            Ran::TimedOut => Err(format!(
                "its setup `{setup}` did not finish within {} s and was ended",
                build_limit().as_secs()
            )),
            Ran::OutputCap => Err(format!("its setup `{setup}` wrote more output than the cap (4 MiB) and was ended")),
        };
        log(&format!(
            "gen {}: setup {} in {:.1}s",
            g.id,
            if result.is_ok() { "done" } else { "FAILED" },
            start.elapsed().as_secs_f64()
        ));
        done.insert(setup.to_string(), result.clone());
        result
    }
}

/// Runs the checks of `due` in `root`: the fast ones up to [`PARALLEL`] at a time, then the heavy ones one by one. Results are
/// in the order of `due`. `log` gets one line when a check starts and one when it ends.
pub fn execute(root: &Path, due: &[&Generator], runner: &dyn Runner, log: &(dyn Fn(&str) + Sync)) -> Vec<Checked> {
    let subject = runner.subject(root);
    let slots: Vec<Mutex<Option<Checked>>> = due.iter().map(|_| Mutex::new(None)).collect();
    let fast: Vec<usize> = (0..due.len()).filter(|&i| due[i].cost == Cost::Fast).collect();
    let next = AtomicUsize::new(0);
    let setups = Setups::default();
    std::thread::scope(|s| {
        for _ in 0..PARALLEL.min(fast.len()) {
            s.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::SeqCst);
                    let Some(&i) = fast.get(k) else { break };
                    store(&slots[i], one(root, due[i], runner, &subject, &setups, log));
                }
            });
        }
    });
    for (i, g) in due.iter().enumerate().filter(|(_, g)| g.cost == Cost::Heavy) {
        store(&slots[i], one(root, g, runner, &subject, &setups, log));
    }
    slots
        .into_iter()
        .zip(due)
        .map(|(m, g)| {
            m.into_inner().ok().flatten().unwrap_or_else(|| Checked {
                id: g.id.clone(),
                line: g.check_line(),
                regenerate: g.regenerate_line(),
                cost: g.cost,
                outcome: Outcome::NotMeasured(Reason::new("the check did not run (a worker ended early)")),
                took: Duration::ZERO,
                built: None,
                setup: g.setup.clone(),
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
    if let Ok(mut s) = slot.lock() {
        *s = Some(c);
    }
}

fn one(root: &Path, g: &Generator, runner: &dyn Runner, subject: &Subject, setups: &Setups, log: &(dyn Fn(&str) + Sync)) -> Checked {
    let mut built = None;
    let done = |outcome: Outcome, took: Duration, built: Option<Duration>| Checked {
        id: g.id.clone(),
        line: g.check_line(),
        regenerate: g.regenerate_line(),
        cost: g.cost,
        outcome,
        took,
        built,
        setup: g.setup.clone(),
    };
    // The setup of an entry that opted in runs here, in the folder the row runs in, before the precondition is judged. A failed one is
    // said once (the entry is then NOT MEASURED by the check below, never a pass).
    let mut setup_failed = None;
    if g.auto_setup
        && let Some(setup) = &g.setup
        && g.requires.iter().any(|r| !runner.exists(&root.join(r)))
    {
        setup_failed = setups.ensure(g, setup, root, runner, log).err();
    }
    if let Some(missing) = g.requires.iter().find(|r| !runner.exists(&root.join(r))) {
        let c = done(
            Outcome::NotMeasured(Reason::new(format!(
                "not on this tree: {missing} is missing (the check needs it: install or build what provides it, or merge the branch that adds it){}",
                setup_failed.map(|w| format!("; {w}")).unwrap_or_default()
            ))),
            Duration::ZERO,
            None,
        );
        log(&format!("gen {}: NOT MEASURED, not on this tree ({missing} is missing)", g.id));
        return c;
    }
    let dir = root.join(&g.cwd);
    if !runner.exists(&dir) {
        let why = format!("the folder {} does not exist on this tree", g.cwd);
        log(&format!("gen {}: NOT MEASURED, {why}", g.id));
        return done(Outcome::NotMeasured(Reason::new(why)), Duration::ZERO, None);
    }
    let spec = Spec {
        heavy: g.cost == Cost::Heavy,
        workspace: &g.cwd,
    };
    // Phase 1, the build: its own bound and its own logged duration (ER-27), so a cold build never eats the run's guard (ER-12).
    if !g.build.is_empty() {
        log(&format!("gen {}: building [{}] {}", g.id, g.cost.name(), g.build_line()));
        let start = Instant::now();
        let mut failed = build_failed(runner.run(&dir, &g.build, build_limit(), &spec));
        // A build that fails for want of what the entry's setup provides (a library to link): run the setup once and build again.
        let mut setup_said = None;
        if failed.is_some()
            && g.auto_setup
            && let Some(setup) = &g.setup
        {
            match setups.ensure(g, setup, root, runner, log) {
                Ok(()) => {
                    log(&format!(
                        "gen {}: building again after its setup [{}] {}",
                        g.id,
                        g.cost.name(),
                        g.build_line()
                    ));
                    failed = build_failed(runner.run(&dir, &g.build, build_limit(), &spec));
                }
                Err(why) => setup_said = Some(why),
            }
        }
        let took = start.elapsed();
        built = Some(took);
        if let Some(why) = failed {
            let why = match setup_said {
                Some(w) => format!("{why}; {w}"),
                None => why,
            };
            log(&format!("gen {}: build NOT MEASURED in {:.1}s", g.id, took.as_secs_f64()));
            return done(Outcome::NotMeasured(Reason::new(why)), Duration::ZERO, built);
        }
        log(&format!("gen {}: built in {:.1}s", g.id, took.as_secs_f64()));
    }
    log(&format!("gen {}: running [{}] {}", g.id, g.cost.name(), g.check_line()));
    let start = Instant::now();
    let ran = runner.run(&dir, &g.check, limit(g.cost), &spec);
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
                Ran::SlotWait(who) => not(format!(
                    "it waited {} s, the hang guard, for the machine-wide heavy slot and never started ({who}); run it again when the machine is quieter",
                    limit(g.cost).as_secs()
                )),
                Ran::TimedOut => not(format!("it did not finish within {} s and was ended", limit(g.cost).as_secs())),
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
        Ran::SlotWait(who) => Some(format!(
            "the build phase waited {} s, its hang guard, for the machine-wide heavy slot and never started ({who}); run it again when the machine is quieter",
            build_limit().as_secs()
        )),
        Ran::TimedOut => Some(format!(
            "the build phase did not finish within {} s, its own bound, and was ended. Next: build it once by hand to see why",
            build_limit().as_secs()
        )),
        Ran::OutputCap => Some("the build phase wrote more output than the cap (4 MiB) and was ended".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_that_could_not_run_is_not_drift() {
        assert!(broken_tool("Error [ERR_MODULE_NOT_FOUND]: Cannot find package 'x'").is_some());
        assert!(broken_tool("sh: cargo-hakari: command not found").is_some());
        assert!(broken_tool("error: could not compile `x`").is_some());
        assert!(broken_tool("error: no test target named `shell`").is_some());
        assert!(broken_tool("error: no such command: `hakari`").is_some());
        assert_eq!(broken_tool("messages.xlf is stale"), None);
    }

    #[test]
    fn the_tail_is_the_last_four_lines_on_one_line() {
        assert_eq!(tail("a\n\n b \nc\nd\ne\n"), "b | c | d | e");
    }
}
