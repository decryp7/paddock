//! `dev audit nightly|compare`: the advisory audits of every lockfile (ER-41; docs/ci-schedules.md "Dependency audits").
//!
//! External advisories turn a tree red with no code change (RUSTSEC-2026-0543 on chrono, run 8214; GHSA-fc5q-39xc-vjpf on picomatch,
//! run 8225), on main and every train alike. As Dependabot, Renovate and a scheduled `cargo deny` do, two questions are kept apart:
//!
//! - `nightly`: does main have a finding? Every one is an `::error::` that names the advisory, the dependency path and the decision
//!   step (an exception with a reason and no date, which the user approves, or a fix).
//!   With `--only <folder>` it asks for one app, before its release tag is made (tag.yml; roadmap 2027).
//! - `compare`: does this change add one? The merge base's lockfiles are audited with the same tools ([`GitBase`]), and a finding
//!   main has too is a `::warning::` (decided there). Only a finding the change adds fails. Main's own result
//!   is the reference, measured again each time.
//!
//! What is accepted stands in `ignore` of a deny.toml (cargo) and in scripts/npm-audit-allow.json (npm), and grows only with the user's approval
//! (ER-46). Each run names every finding that they accept.
//!
//! The list of known holes is fetched once for the whole run ([`list`]).
//!
//! A tool that did not look (down, offline, no advisory database, unparseable answer) is NOT MEASURED, and never a pass (ER-33).
//! Report-only until `--enforce` is given (ER-41): the workflows pass it when the repository variable `PADDOCK_AUDIT_ENFORCE`
//! is `1`, which is set after the first green run of each job. The tools are `cargo deny` (every Cargo.lock that has a Cargo.toml
//! and a deny.toml beside it) and `npm audit` (every package-lock.json).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

mod judge;
pub mod list;
#[cfg(test)]
mod list_tests;
mod parse;
pub mod plain;
#[cfg(test)]
mod tests;

use crate::locks::program_for;
pub use crate::npm_allow::{self as allow, ALLOW_FILE, Exception, parse_allow};
use clap::{Args, Subcommand};
pub use judge::{Mode, NOT_REACHED, Verdict, lines};
use paddock_ci_config::settings::Settings;
use paddock_cli::{CliError, Exit, Report};
use paddock_env::{ProcessVars, Vars};
use paddock_proc::{Limits, command as proc_command, run_bounded};
pub use parse::{Entry, Finding, Fix, Measure, NPM_LEVELS, Unmeasured, fix_of, parse_deny, parse_npm};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where the merge base's manifests are extracted, under the tool's own ignored build folder.
const BASE_DIR: &str = "tools/paddock-dev/target/audit-base";

/// `dev audit`.
#[derive(Subcommand)]
pub enum AuditCommand {
    /// Audit every lockfile on this tree (main, nightly): one `::error::` per advisory, with the dependency path and the decision step.
    Nightly(NightlyArgs),
    /// Audit this tree and the merge base with `--base`: only an advisory the change adds fails, one main has too warns.
    Compare(CompareArgs),
    /// The apps' plain npm audit of production dependencies with the family's approved exceptions (run in an app folder).
    Npm(plain::NpmArgs),
}

/// Arguments of both commands.
#[derive(Args)]
pub struct AuditArgs {
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    pub root: Option<PathBuf>,
    /// Fail on a finding or a missing measurement. Without it the run is report-only: the same lines as warnings, exit 0 (ER-41).
    #[arg(long)]
    pub enforce: bool,
    /// The lowest npm severity that counts (the plain audit step of debrief.yml uses `high`).
    #[arg(long, default_value = "high", value_parser = NPM_LEVELS)]
    pub npm_level: String,
    /// Leave devDependencies out of the npm audit, as the apps' plain `npm audit --omit=dev` steps do: what ships (`--npm-omit-dev false` audits all).
    #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
    pub npm_omit_dev: bool,
}

/// Arguments of `nightly`.
#[derive(Args)]
pub struct NightlyArgs {
    /// The arguments both commands take.
    #[command(flatten)]
    pub common: AuditArgs,
    /// Only the lockfiles in this folder of the repository, such as `apps/dyno`. They need not be tracked, so a tree that was unpacked from an
    /// archive can be asked too. A folder without a Cargo.lock that has a deny.toml beside it is an error.
    #[arg(long, value_parser = folder_inside)]
    pub only: Option<String>,
}

/// A folder inside the repository, as `git ls-files` writes it: `apps/dyno`.
fn folder_inside(given: &str) -> Result<String, String> {
    let parts: Vec<&str> = given.strip_suffix('/').unwrap_or(given).split('/').collect();
    if parts.iter().any(|p| matches!(*p, "" | "." | "..") || p.contains(['\\', ':'])) {
        return Err("it has to be a folder inside the repository, written like apps/dyno".into());
    }
    Ok(parts.join("/"))
}

/// The npm audit's scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Npm {
    /// The lowest severity that counts.
    pub level: String,
    /// Dev dependencies are left out.
    pub omit_dev: bool,
}

impl Npm {
    /// The rank of an npm severity (unknown ranks highest, so nothing is judged on it).
    fn rank(level: &str) -> usize {
        NPM_LEVELS.iter().position(|l| *l == level).unwrap_or(NPM_LEVELS.len())
    }
}

impl AuditArgs {
    fn npm(&self) -> Npm {
        Npm {
            level: self.npm_level.clone(),
            omit_dev: self.npm_omit_dev,
        }
    }
}

/// Arguments of `compare`.
#[derive(Args)]
pub struct CompareArgs {
    /// The arguments both commands take.
    #[command(flatten)]
    pub common: AuditArgs,
    /// The branch whose merge base with HEAD is the reference (needs history: fetch-depth 0 in CI).
    #[arg(long, default_value = "origin/main")]
    pub base: String,
}

/// What an audit target is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A Cargo workspace with a deny.toml: `cargo deny check advisories`.
    Cargo,
    /// An npm lockfile: `npm audit`.
    Npm,
}

/// One lockfile to audit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// The tool.
    pub kind: Kind,
    /// The folder the tool runs in, relative to the root.
    pub dir: PathBuf,
    /// The lockfile, relative to the root, `/` separated.
    pub file: String,
}

impl Target {
    /// The name in findings: `cargo crates/Cargo.lock`.
    pub fn source(&self) -> String {
        format!("{} {}", if self.kind == Kind::Cargo { "cargo" } else { "npm" }, self.file)
    }
}

/// The targets of a list of tracked files (paths relative to the root, `/` separated).
pub fn plan(tracked: &[String]) -> Vec<Target> {
    let has = |p: &str| tracked.iter().any(|t| t == p);
    let mut files: Vec<&String> = tracked.iter().collect();
    files.sort();
    let mut out = Vec::new();
    for f in files {
        if crate::locks::is_test_data(f) {
            continue;
        }
        let dir = Path::new(f).parent().map(Path::to_path_buf).unwrap_or_default();
        let beside = |name: &str| {
            if dir.as_os_str().is_empty() {
                name.to_string()
            } else {
                format!("{}/{name}", dir.display())
            }
        };
        match f.rsplit('/').next() {
            Some("Cargo.lock") if has(&beside("Cargo.toml")) && has(&beside("deny.toml")) => {
                out.push(Target {
                    kind: Kind::Cargo,
                    dir: dir.clone(),
                    file: f.clone(),
                });
            }
            Some("package-lock.json") => out.push(Target {
                kind: Kind::Npm,
                dir: dir.clone(),
                file: f.clone(),
            }),
            _ => {}
        }
    }
    out
}

/// What running one command said; `code` is `None` when it could not run or was ended.
#[derive(Clone, Debug)]
pub struct Ran {
    /// The exit code.
    pub code: Option<i32>,
    /// Standard output.
    pub stdout: String,
    /// Standard error (cargo deny's JSON lines).
    pub stderr: String,
}

/// Starts programs; faked in tests.
pub trait Runner: Sync {
    /// Runs `argv` in `dir`, with `env` added to the environment of this one child.
    fn run(&self, dir: &Path, argv: &[String], env: &[(String, String)]) -> Ran;
}

/// The merge base's manifests, extracted on demand; faked in tests.
pub trait Base {
    /// Makes the folder holding the merge base's manifests and returns it (repeated calls may extract again), or says why not.
    fn prepare(&self) -> Result<PathBuf, String>;
    /// Removes what [`Base::prepare`] made.
    fn release(&self);
}

/// The real runner: bounded, through `paddock-proc`, `RUSTUP_AUTO_INSTALL=0` (ER-45: a probe never installs a toolchain).
pub struct Real;

impl Runner for Real {
    fn run(&self, dir: &Path, argv: &[String], env: &[(String, String)]) -> Ran {
        let Some((program, args)) = argv.split_first() else {
            return Ran {
                code: None,
                stdout: String::new(),
                stderr: "no command".into(),
            };
        };
        let mut cmd = proc_command(program_for(
            program,
            &crate::process_env::var("PATH").unwrap_or_default(),
            crate::process_env::var("PATHEXT").as_deref(),
            cfg!(windows),
        ));
        cmd.current_dir(dir)
            .args(args)
            .env("RUSTUP_AUTO_INSTALL", "0")
            .envs(env.iter().map(|(k, v)| (k, v)));
        said(run_bounded(cmd, crate::ci_tool::build_limits().max_output(1 << 25)))
    }
}

fn said(run: Result<paddock_proc::Output, paddock_proc::RunError>) -> Ran {
    match run {
        Ok(o) => ran_of(&o),
        Err(e) => Ran {
            code: None,
            stdout: String::new(),
            stderr: format!("{e}"),
        },
    }
}

/// The git that fetches the advisory list; `Err` when it did not start or could not be waited for.
fn git(args: &[&str]) -> Result<Ran, String> {
    let mut cmd = crate::git_env::git();
    cmd.args(args);
    run_bounded(cmd, Limits::hang_guarded().max_output(1 << 24))
        .map(|o| ran_of(&o))
        .map_err(|e| format!("the advisory list was not fetched: {e}"))
}

/// The pause between two tries, so that the server gets time to come back.
fn wait(pause: Duration) {
    // clock: matter — the time itself is what a server that is busy needs.
    std::thread::sleep(pause);
}

fn now() -> Result<jiff::Timestamp, String> {
    jiff::Timestamp::try_from(paddock_env::clock::Clock::system_time(&paddock_env::clock::SystemClock))
        .map_err(|e| format!("the clock of this machine can't be read: {e}"))
}

/// The advisory list for this run, from the address in `vars` (this process's environment).
fn fetch_list(root: &Path, vars: &dyn Vars, pause: &dyn Fn(Duration)) -> Result<Advisories, Unmeasured> {
    let address = list::address(&Settings::new(vars))?;
    let taken = list::settings_taken(vars.get("GIT_CONFIG_COUNT"))?;
    // tempfile gives a whole path after `--root .` too, which cargo-deny's git needs: it starts in another folder.
    let base = root.join(BASE_DIR);
    let list = list::fetch(&git, base.parent().unwrap_or(root), &address, now()?, pause)?;
    Ok(Advisories {
        env: list.child_env(taken)?,
        list,
    })
}

/// The advisory list of one run, and what makes a `cargo deny` read it.
pub struct Advisories {
    /// The copy; its folder lives as long as this value.
    pub list: list::List,
    /// The environment for each `cargo deny`.
    pub env: Vec<(String, String)>,
}

/// What the audit tool said. Its findings are read from both streams, so a part of either is no answer: it may lack a finding.
fn ran_of(o: &paddock_proc::Output) -> Ran {
    match (o.stdout().text(), o.stderr().text()) {
        (Ok(stdout), Ok(stderr)) => Ran {
            code: exit_code(o),
            stdout,
            stderr,
        },
        (Err(cut), _) | (_, Err(cut)) => Ran {
            code: None,
            stdout: String::new(),
            stderr: format!("{cut}. It said: {}", o.stderr().last_words().trim()),
        },
    }
}

fn exit_code(o: &paddock_proc::Output) -> Option<i32> {
    match o.outcome {
        paddock_proc::Outcome::Exited(s) => s.code(),
        _ => None,
    }
}

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| (*s).to_string()).collect()
}

/// What each `cargo deny` of the audit looks at: every member, with every feature. The plain steps rely on the audit for the advisories
/// ([`crate::deny_policy::RunKind::Audited`]), so none of them may ask for more; a test in `tests/it/deny_flags.rs` compares them.
pub const DENY_SCOPE: &[&str] = &["--all-features", "--workspace"];

/// Audits one target in the tree at `tree` (the checkout, or the merge base's folder). Without the advisory list (`Err`: why) no
/// `cargo deny` is started.
pub fn audit_target(runner: &dyn Runner, tree: &Path, t: &Target, npm: &Npm, advisories: &Result<Advisories, Unmeasured>) -> Measure {
    let dir = tree.join(&t.dir);
    match t.kind {
        Kind::Cargo => {
            let env = match advisories {
                Ok(a) => &a.env,
                Err(why) => return Measure::NotMeasured(why.clone()),
            };
            let r = runner.run(
                &dir,
                &argv(
                    &[
                        &["cargo", "deny"],
                        DENY_SCOPE,
                        // At the default level cargo-deny says nothing about a finding that `ignore` accepts.
                        &["--log-level", "info", "--locked", "--format", "json", "check", "advisories"],
                    ]
                    .concat(),
                ),
                env,
            );
            if r.code.is_none() {
                return Measure::NotMeasured(format!("cargo deny could not run ({})", r.stderr.trim()).into());
            }
            parse_deny(&t.source(), &format!("{}\n{}", r.stderr, r.stdout))
        }
        Kind::Npm => {
            let mut args = argv(&["npm", "audit", "--json", "--package-lock-only"]);
            if npm.omit_dev {
                args.push("--omit=dev".into());
            }
            let r = runner.run(&dir, &args, &[]);
            if r.code.is_none() {
                return Measure::NotMeasured(format!("npm could not run ({})", r.stderr.trim()).into());
            }
            parse_npm(&t.source(), &r.stdout, &npm.level)
        }
    }
}

/// Runs the audit of every target and judges it.
pub fn judge_all(
    runner: &dyn Runner,
    root: &Path,
    targets: &[Target],
    npm: &Npm,
    advisories: &Result<Advisories, Unmeasured>,
    base: Option<&dyn Base>,
) -> Verdict {
    let mut verdict = Verdict::default();
    let mut prepared: Option<Result<PathBuf, String>> = None;
    for t in targets {
        let source = t.source();
        let head = audit_target(runner, root, t, npm, advisories);
        let v = match base {
            None => Verdict::nightly(&source, &head),
            Some(b) => Verdict::compare(&source, &head, &mut || {
                let tree = prepared.get_or_insert_with(|| b.prepare());
                let tree = match tree {
                    Ok(tree) => tree,
                    Err(why) => return Measure::NotMeasured(why.clone().into()),
                };
                match tree.join(&t.file).try_exists() {
                    Ok(true) => audit_target(runner, tree, t, npm, advisories),
                    // A lockfile the change adds is not on the merge base: main has none of its findings, so each one is new.
                    Ok(false) => Measure::Found(Vec::new()),
                    Err(e) => Measure::NotMeasured(format!("whether the merge base has {} is not known ({e})", t.file).into()),
                }
            }),
        };
        verdict.merge(v);
    }
    if let Some(b) = base
        && prepared.is_some()
    {
        b.release();
    }
    verdict
}

fn report(verdict: &Verdict, mode: Mode, enforce: bool, targets: usize) -> Report {
    let mut text: String = lines(verdict, mode, enforce).iter().map(|l| format!("{l}\n")).collect();
    text.push_str(&format!(
        "audit: {targets} lockfile(s), {} new, {} already on main, {} allowed by an exception, {} exception(s) ended, {} not measured; {}\n",
        verdict.new.len(),
        verdict.existing.len(),
        verdict.allowed.len() + verdict.accepted.len(),
        verdict.ended.len(),
        verdict.not_measured.len(),
        if enforce {
            "enforced"
        } else {
            "report-only (PADDOCK_AUDIT_ENFORCE is not 1)"
        }
    ));
    let f = |v: &[Finding]| {
        v.iter()
            .map(|f| json!({"source": f.source, "id": f.id, "package": f.package, "path": f.path}))
            .collect::<Vec<_>>()
    };
    let data = json!({
        "enforced": enforce,
        "new": f(&verdict.new),
        "existing": f(&verdict.existing),
        "allowed": f(&[verdict.allowed.iter().map(|(f, _)| f.clone()).collect(), verdict.accepted.clone()].concat()),
        "ended": verdict.ended.iter().map(|(e, why)| json!({"id": e.id, "why": why})).collect::<Vec<_>>(),
        "not_measured": verdict.not_measured.iter().map(|(s, w)| json!({"source": s, "why": w.why})).collect::<Vec<_>>(),
    });
    let r = Report::new(data, text);
    if !enforce || verdict.clean() {
        r
    } else if verdict.new.is_empty() && verdict.ended.is_empty() {
        r.with_exit(Exit::NotMeasured)
    } else {
        r.with_exit(Exit::Findings)
    }
}

/// The files that name audit targets: the tracked ones, and with `only` those of this folder, tracked or not.
fn named(root: &Path, only: Option<&str>) -> Result<Vec<String>, CliError> {
    let mut cmd = crate::git_env::git();
    cmd.arg("-C").arg(root).arg("ls-files");
    if only.is_some() {
        cmd.args(["--cached", "--others", "--exclude-standard"]);
    }
    cmd.args(["--", "*Cargo.lock", "*Cargo.toml", "*deny.toml", "*package-lock.json"]);
    let out = run_bounded(cmd, Limits::hang_guarded().max_output(1 << 24))
        .map_err(|e| CliError::failure(format!("git could not list the files: {e}.")))?;
    if !out.success() {
        return Err(CliError::failure(format!(
            "git ls-files failed in {}: {}",
            root.display(),
            out.stderr().shown().trim()
        ))
        .with_hint("Run it inside the repository, or pass --root."));
    }
    let list = out.stdout().text().map_err(|cut| CliError::failure(cut.to_string()))?;
    let inside = |file: &str| only.is_none_or(|folder| file.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/')));
    Ok(list.lines().filter(|file| inside(file)).map(str::to_string).collect())
}

/// The merge base of HEAD and a branch, extracted with `git archive` into [`BASE_DIR`]: the manifests, lockfiles, deny.toml, cargo config and
/// Rust sources (cargo needs a target per package), not the whole tree.
pub struct GitBase {
    root: PathBuf,
    base: String,
}

impl GitBase {
    /// `git args` with `index` as the index file (`GIT_INDEX_FILE`), `input` on standard input.
    fn git_with(&self, args: &[&str], index: &Path, input: Option<Vec<u8>>) -> Result<String, String> {
        let mut cmd = crate::git_env::git();
        cmd.arg("-C").arg(&self.root).args(args).env("GIT_INDEX_FILE", index);
        let limits = Limits::hang_guarded().max_output(1 << 26);
        let run = match input {
            Some(bytes) => paddock_proc::run_bounded_with_input(cmd, bytes, limits),
            None => run_bounded(cmd, limits),
        };
        let out = run.map_err(|e| format!("git {}: {e}", args[0]))?;
        if out.success() {
            Ok(out.stdout().text()?)
        } else {
            Err(format!("git {} failed: {}", args[0], out.stderr().shown().trim()))
        }
    }

    fn work(&self) -> PathBuf {
        self.root.join(BASE_DIR)
    }

    /// Reads the merge base of `base` in the repository at `root` (the real runner's; a test builds one over a fixture).
    pub fn new(root: PathBuf, base: String) -> GitBase {
        GitBase { root, base }
    }
}

/// The paths the audit reads out of the merge base: manifests, lockfiles and Rust sources (the pathspecs `git archive` took before).
fn is_audit_input(path: &str) -> bool {
    [".toml", ".lock", ".rs", "package.json", "package-lock.json"]
        .iter()
        .any(|s| path.ends_with(s))
}

impl Base for GitBase {
    fn prepare(&self) -> Result<PathBuf, String> {
        let tip = crate::base_ref::resolve(&self.root, &self.base)?;
        let sha = crate::git::Git::new(&self.root)
            .merge_base("HEAD", &tip)
            .and_then(|found| found.ok_or_else(|| "HEAD has no commit in common with it".to_string()))
            .map_err(|e| format!("{e}; fetch the history (fetch-depth 0) and the branch {}", self.base))?;
        let sha = sha.as_str();
        self.release();
        let work = self.work();
        std::fs::create_dir_all(&work).map_err(|e| format!("{} cannot be made: {e}", work.display()))?;
        // The files the audit reads, taken from a throw-away index of the merge base: `git archive` with pathspecs makes a partial clone
        // fetch EVERY file of the commit (95 -> 416 MiB, and exit 128 when the server is out of reach), whereas this asks for the listed
        // blobs only, which a `blob:none` clone has or `dev ci old-versions` brought; a missing one is git's own error, never a skip.
        let index = work.join("base.index");
        self.git_with(&["read-tree", sha], &index, None)?;
        let listed = self.git_with(&["ls-files", "-z"], &index, None)?;
        let wanted: Vec<&str> = listed.split('\0').filter(|p| is_audit_input(p)).collect();
        if wanted.is_empty() {
            return Err(format!(
                "the merge base {sha} has no manifest the audit reads (a listing that is empty is not measured)"
            ));
        }
        let input = wanted.iter().flat_map(|p| p.bytes().chain(std::iter::once(0))).collect::<Vec<u8>>();
        let prefix = format!("--prefix={}/", work.display());
        self.git_with(&["checkout-index", &prefix, "-z", "--stdin"], &index, Some(input))?;
        crate::look::done_with(&index);
        Ok(work)
    }

    fn release(&self) {
        let work = self.work();
        if let Some(parent) = work.parent() {
            // The folder is ours and under the ignored build folder.
            let removed = crate::safe_remove::remove_under(parent, &work, None);
            crate::log_text::or_warn(removed, &format!("{} stays until the next run", work.display()));
        }
    }
}

fn root_of(given: Option<PathBuf>) -> Result<PathBuf, CliError> {
    crate::repo_root::repo_root(given.as_deref())
}

/// `audit nightly` and `audit compare`.
pub fn command(c: AuditCommand) -> Result<Report, CliError> {
    match c {
        AuditCommand::Npm(a) => plain::command(a),
        AuditCommand::Nightly(a) => {
            let npm = a.common.npm();
            let root = root_of(a.common.root)?;
            let fetch = || fetch_list(&root, &ProcessVars, &wait);
            run(&Real, &root, &npm, a.common.enforce, &fetch, None, a.only.as_deref())
        }
        AuditCommand::Compare(a) => {
            let npm = a.common.npm();
            let root = root_of(a.common.root)?;
            let base = GitBase {
                root: root.clone(),
                base: a.base,
            };
            run(
                &Real,
                &root,
                &npm,
                a.common.enforce,
                &|| fetch_list(&root, &ProcessVars, &wait),
                Some(&base),
                None,
            )
        }
    }
}

/// What stops a run before any audit: in report-only mode (ER-41) a `::warning::` and exit 0, in enforce mode the error. A gate that
/// cannot start never turns a report-only job red, and never passes an enforced one.
fn cannot_start(e: CliError, enforce: bool) -> Result<Report, CliError> {
    if enforce {
        return Err(e);
    }
    let next = if e.hint.is_empty() {
        String::new()
    } else {
        format!(" Next step: {}", e.hint)
    };
    let text = format!(
        "::warning::report-only, would fail: audit did not run: {}.{next}\naudit: NOT MEASURED; report-only (PADDOCK_AUDIT_ENFORCE is not 1)\n",
        e.message.trim_end_matches('.')
    );
    Ok(Report::new(
        json!({"enforced": false, "not_run": e.message, "new": [], "existing": [], "allowed": [], "ended": [], "not_measured": []}),
        text,
    ))
}

/// Both commands, with the runner, the fetch of the advisory list (asked once, and only when there is a Cargo.lock) and the merge base given;
/// `only`: the one folder that is asked for.
pub fn run(
    runner: &dyn Runner,
    root: &Path,
    npm: &Npm,
    enforce: bool,
    fetch: &dyn Fn() -> Result<Advisories, Unmeasured>,
    base: Option<&dyn Base>,
    only: Option<&str>,
) -> Result<Report, CliError> {
    let targets = match named(root, only) {
        Ok(t) => plan(&t),
        Err(e) => return cannot_start(e, enforce),
    };
    if let Some(folder) = only
        && targets.iter().all(|t| t.kind != Kind::Cargo)
    {
        return cannot_start(
            CliError::failure(format!("{folder} has no Cargo.lock with a Cargo.toml and a deny.toml beside it."))
                .with_hint("Check the folder's name."),
            enforce,
        );
    }
    if targets.is_empty() {
        return cannot_start(
            CliError::failure(format!("No lockfile with an audit found under {}.", root.display()))
                .with_hint("Run it in the repository root, or pass --root."),
            enforce,
        );
    }
    let allow = match allow::load(root) {
        Ok(a) => a,
        Err(e) => {
            return cannot_start(
                CliError::failure(e).with_hint("Fix scripts/npm-audit-allow.json (id, reason, approvedBy, approved; no dates): it is the family's one list of npm audit exceptions."),
                enforce,
            );
        }
    };
    let advisories = if targets.iter().any(|t| t.kind == Kind::Cargo) {
        fetch()
    } else {
        Err("no Cargo.lock needs the advisory list".into())
    };
    let mut verdict = judge_all(runner, root, &targets, npm, &advisories, base);
    verdict.apply_exceptions(&allow);
    // The nightly sees every finding of every lockfile, so only it can say that an advisory no longer applies anywhere; at the level
    // `high` or below, which is what the family's exceptions are for (a higher level hides the advisories an entry names).
    if base.is_none() && only.is_none() && Npm::rank(&npm.level) <= Npm::rank("high") {
        verdict.end_unused(&allow);
    }
    let mut r = report(
        &verdict,
        if base.is_some() { Mode::Compare } else { Mode::Nightly },
        enforce,
        targets.len(),
    );
    if let Ok(a) = &advisories {
        r.text.insert_str(0, &format!("{}\n", a.list.line()));
    }
    Ok(r)
}
