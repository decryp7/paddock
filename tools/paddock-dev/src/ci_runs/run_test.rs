// ci-runs-reader: `ci run-test`, one test run N times on a chosen OS's runner, and the read of its stress log
//! `ci run-test` (user decision 753): an on-demand run of one test (a nextest filterset) N times on one OS's CI runner, the way to
//! measure a suspected flake or a platform failure without a whole `ci.yml` run.
//!
//! It dispatches [`WORKFLOW`] (workflow_dispatch only) on a pushed branch with the inputs [`INPUTS`]; the workflow checks out lean,
//! builds only that workspace's test binaries, or with `--package` only those of the named packages, and runs `cargo nextest run --workspace <flags> --profile ci --retries 0 --stress-count N
//! -E <filter>`, the flags (features, nextest config) from `ci nextest-args`, the workspace contract's that CI's leg reads too (ER-62),
//! through the same setup actions as `ci.yml`'s test jobs (job isolation, kept clone, build folder, setup-rust, host-tools) and the
//! same hang guard (the workspace's nextest `ci` profile with its slow-timeouts), and uploads the results as [`ARTIFACT`].
//!
//! The pieces are reused, never copied (ER-22): the dispatch is [`crate::ci_runs::held_dispatch::dispatch_held`] (the runner-busy guard of
//! `ci dispatch`, the `dispatch_id` token and the run found by that token: the handle held, ER-51), the wait is
//! [`crate::wait::CiRunProbe`] under the one `--max`, ended by the test job and not by the run, whose page is made after it ([`watch`]),
//! the jobs and logs are read through [`super::client::Client`], and a failed step's
//! first error is [`super::step_log::first_error`]. The server and the repository are the `ci` commands' `--server` and `--repo`
//! (their defaults are [`crate::ci_server`]'s); the workflow file is read from the checkout's `.gitea/workflows`, as `ci dispatch`
//! reads it.
//!
//! The report: each selected test's passes and failures over the iterations, each failure's iteration and first error (the panic
//! message the log prints under it), the iterations' totals from nextest's own summary, the job's page and whether the artifact is
//! there. Green only when every planned iteration ran and passed; any failed iteration is red; anything else (no stress summary, fewer
//! iterations, the job failing outside the tests, no job at all) is not measured, never a pass (ER-33). Exit 0, 5 red, 6 not measured.
//!
//! Never on `main`: those runs are what a landing reads, and this one tests a branch's question, not a landing.

mod clean_up;
pub mod clippy;
mod mounts;
pub mod new;
#[cfg(test)]
mod tests;
mod watch;
mod work;

use crate::ci_runs::client::{Client, RunInfo, TimedJob};
use crate::ci_runs::dispatch_queue;
use crate::ci_runs::held_dispatch::{HeldDispatch, Sent, dispatch_held};
use crate::clippy_forms::Packages;
use crate::job_outcome::JobOutcome;
use crate::log_text::plain;
use crate::nextest_list::Listing;
use clean_up::MayRun;
use paddock_cli::Exit;
use regex::Regex;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::LazyLock;
use std::time::Duration;

/// The workflow file in `.gitea/workflows`.
pub const WORKFLOW: &str = "run-test.yml";

/// The inputs the command sends, besides the `dispatch_id` the dispatch adds: the workflow declares exactly these (a tree test holds
/// the two equal, `tests/it/run_test_workflow.rs`).
pub const INPUTS: [&str; 11] = [
    "os",
    "workspace",
    "filter",
    "stress",
    "rehearsal",
    "tool_hash",
    "own_tool",
    "may_run",
    "may_run_at",
    "clippy",
    "package",
];

/// The artifact the workflow uploads: the nextest log and the JUnit report of the run.
pub const ARTIFACT: &str = "run-test-results";

/// The entry of [`ARTIFACT`] in which a test that could not look says so (`paddock_env::not_measured`).
pub const NOT_MEASURED: &str = paddock_env::not_measured::FILE_NAME;

/// The entry of [`ARTIFACT`] with nextest's list of the tests that the system built ([`crate::nextest_list`]); a test holds it equal to the
/// workflow's.
pub const LISTED: &str = "listed.json";
/// The step of the workflow that ends red when a test could not look, and for nothing that a test did.
pub const COLLECT_STEP: &str = "Collect the results";

/// How often the run is looked at while it runs: a poll interval, not a time limit (the one limit is --max).
pub const POLL: Duration = Duration::from_secs(15);

/// The most iterations one run takes: a bound on a typed number, not a speed limit (the job's own timeout is the backstop).
pub const MAX_STRESS: u32 = 1000;
/// The step of the workflow that makes the list and then runs the tests.
pub const TESTS_STEP: &str = "Tests";
/// Its name until January 2027. A new run can still be compared with one from before that, or with one of a branch without the new name.
pub const OLD_TESTS_STEP: &str = "Tests (stress)";
/// How often `--new` runs each new or changed test on Linux and on Windows when `--stress` is not given: once (decision 1994). Repeating a
/// test proves nothing about a race; its cause is planted instead.
pub const NEW_STRESS_DEFAULT: u32 = 1;

pub use crate::plan_since::MAX_FILTER;
/// The longest filterset that a log line shows whole.
const SHOWN_FILTER: usize = 200;

/// The OS whose runner runs the test.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Os {
    /// The Linux runner (the CI image).
    Linux,
    /// The Mac runner.
    Macos,
    /// The Windows runner.
    Windows,
}

/// The system that the title of a run of [`WORKFLOW`] names (`run-test.yml linux [dispatch ...]`, its `run-name`); `None` for a run of a branch
/// from before that word, and for any other title.
pub(super) fn os_of_title(title: &str) -> Option<Os> {
    let (_, word) = title.split_once(" [dispatch ")?.0.split_once(' ')?;
    [Os::Linux, Os::Macos, Os::Windows].into_iter().find(|os| os.input() == word)
}

impl Os {
    /// The workflow's `os` input value.
    pub fn input(self) -> &'static str {
        match self {
            Os::Linux => "linux",
            Os::Macos => "macos",
            Os::Windows => "windows",
        }
    }

    /// The tool's file in the store, for the runner of this OS.
    pub fn tool_file(self) -> &'static str {
        match self {
            Os::Linux => "paddock-dev-x86_64-unknown-linux-gnu",
            Os::Macos => "paddock-dev-aarch64-apple-darwin",
            Os::Windows => "paddock-dev-x86_64-pc-windows-msvc.exe",
        }
    }
}

/// The command line.
#[derive(Debug, Clone, clap::Args)]
pub struct RunTestArgs {
    /// The OS whose CI runner runs the test. A `measure/*` branch doesn't run on macOS: that runner is the user's own Mac.
    /// Clippy runs on Linux only, so `--clippy` needs no `--os`.
    #[arg(long, value_enum, required_unless_present_any = ["new", "clippy"])]
    pub os: Option<Os>,
    /// The Cargo workspace folder, relative to the repository root: `crates`, `tools/paddock-dev`, `apps/<app>` (it must have a
    /// `Cargo.toml` with `[workspace]` and a `.config/nextest.toml` with a `ci` profile at the ref).
    #[arg(long, required_unless_present = "new")]
    pub workspace: Option<String>,
    /// The nextest filterset of the test(s), for example `test(=wait::tests::a_run_that_never_ends_times_out)`. On macOS, the user's own Mac,
    /// it runs without the tests of modules that themselves delete or end something, and the report names them.
    #[arg(long, requires = "workspace", required_unless_present_any = ["new", "clippy"])]
    pub filter: Option<String>,
    /// How many times the selection runs, 1 to 1000 (nextest's `--stress-count`).
    /// Required, except with `--new`, which runs each test once without it.
    #[arg(long, visible_alias = "repeat", required_unless_present_any = ["new", "clippy"])]
    pub stress: Option<u32>,
    /// Instead of tests: Clippy over the workspace on the Linux machine, with the push check's settings and in its forms (the kit with and without
    /// `test-support`). The findings come back as text with file and line: exit 5 with findings, 6 when it could not look. It counts for no push
    /// and no landing. The code that only Windows builds is not looked at yet, and the report says so.
    #[arg(long, conflicts_with_all = ["filter", "stress", "rehearsal", "new"])]
    pub clippy: bool,
    /// Only this package of the workspace, for tests or `--clippy`; give it again for another one. Without it: the whole workspace. For one test it
    /// builds and writes far less. Features can differ from a landing's build then, and a test that starts a program of another package needs that
    /// one named too.
    #[arg(long, short = 'p', requires = "workspace", conflicts_with = "new", value_name = "NAME")]
    pub package: Vec<String>,
    /// Take the path of a release tag without a tag: `./dev` comes from main's store alone or is built, the build folder is new and empty, and the
    /// run fails when that did not happen. Nothing is signed, published or tagged. Use it on a branch that changes what the shared CI steps do on a release.
    #[arg(long, conflicts_with = "new")]
    pub rehearsal: bool,
    /// Run the job with the branch's own `./dev`, built from source, instead of main's published one. Only for a branch that changes the tool
    /// together with something the job reads with it (an action, a register, `paddock.ci.json`). Refused on a `measure/*` branch.
    #[arg(long)]
    pub own_tool: bool,
    /// Instead of one named test: the Rust tests this branch adds or renamed since `--base`, run on Linux and on Windows (and on
    /// macOS with `--mac`) from the pushed branch head, each once or `--stress` times, one run per workspace and
    /// system (`run_test::new`). Nothing found exits 0; too many or unreadable is not measured.
    #[arg(long, conflicts_with_all = ["workspace", "filter", "os"])]
    pub new: bool,
    /// With `--new`: on macOS too, each test once, whatever `--stress` says. That runner is the user's own Mac, so start it on the
    /// joined head that the review has cleared, never on a side branch. Tests of a module that itself deletes or ends something never run there, nor
    /// do a few groups that are named in the tool; a test that gets there through another module's call can. A second time it starts there only the tests that were red there or were changed since. What ran there is read
    /// from the server by the name of the branch, and when that can't be read, nothing starts there. Two commands at the same moment don't see
    /// each other.
    // `requires` alone lets it through beside `--os`: clap drops a requirement that conflicts with what is given.
    #[arg(long, requires = "new", conflicts_with = "os")]
    pub mac: bool,
    /// With `--new`: the revision the branch is compared with (default `origin/main`).
    #[arg(long, requires = "new", conflicts_with = "os", value_name = "REV")]
    pub base: Option<String>,
    /// The pushed branch to run on (never `main`).
    #[arg(long = "ref", value_name = "BRANCH")]
    pub git_ref: String,
    /// The longest the whole command takes (a busy runner, then the run), for example 2h. The wait always ends.
    #[arg(long, value_name = "DURATION")]
    pub max: String,
    /// The repository.
    #[arg(long, default_value = crate::ci_server::REPO)]
    pub repo: String,
    /// The Gitea server.
    #[arg(long, default_value = super::SERVER)]
    pub server: String,
    /// The checkout whose `.gitea/workflows` and `origin/<ref>` are read (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    pub root: Option<std::path::PathBuf>,
}

/// A checked request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The OS.
    pub os: Os,
    /// The workspace folder, without a trailing `/`.
    pub workspace: String,
    /// Clippy over these packages instead of tests; then there is no filterset.
    pub clippy: Option<Packages>,
    /// The packages whose tests are built.
    pub packages: Packages,
    /// The filterset.
    pub filter: String,
    /// The iterations.
    pub stress: u32,
    /// Whether the run takes the path of a release tag.
    pub rehearsal: bool,
    /// Whether the job builds the branch's own `./dev`, whatever main has published.
    pub own_tool: bool,
    /// The branch, without `refs/heads/`.
    pub git_ref: String,
    /// The longest the command takes.
    pub max: Duration,
}

impl Request {
    /// The workflow inputs, in [`INPUTS`]' order. There are none, and so no run, when the Mac may start none of the tests.
    pub fn inputs(&self, tool: &Tool, may_run: &MayRun) -> Result<Vec<(String, String)>, paddock_cli::CliError> {
        if let Some(left) = may_run.all_left_out(&self.filter) {
            return Err(none_for_the_mac(&left));
        }
        let (hash, own) = match tool {
            Tool::Mains(hash) => (hash.clone(), String::new()),
            Tool::Own(why) => (String::new(), why.clone()),
        };
        let values = [
            self.os.input().to_string(),
            self.workspace.clone(),
            self.filter.clone(),
            self.stress.to_string(),
            self.rehearsal.to_string(),
            hash,
            own,
            may_run.input().to_string(),
            may_run.at().to_string(),
            self.clippy.as_ref().map(Packages::to_string).unwrap_or_default(),
            self.named().unwrap_or_default(),
        ];
        Ok(INPUTS.iter().map(|k| k.to_string()).zip(values).collect())
    }

    /// The packages whose tests are built, when it isn't the whole workspace.
    fn named(&self) -> Option<String> {
        match &self.packages {
            Packages::All => None,
            named @ Packages::Named(_) => Some(named.to_string()),
        }
    }

    /// What the answer is worth when only named packages were built, in the words of the job's own line.
    fn only_built(&self) -> Option<String> {
        let named = self.named()?;
        Some(format!(
            "only {named} of {} was built for it. Features can differ from a landing's build, so this run counts for no landing",
            self.workspace
        ))
    }

    /// What runs, for the log lines.
    fn what(&self) -> String {
        if let Some(packages) = &self.clippy {
            return format!("Clippy, {} {packages}", self.workspace);
        }
        let whole = self.filter.as_str();
        let begin: String = whole.chars().take(SHOWN_FILTER).collect();
        let of = self.named().map(|named| format!(" ({named})")).unwrap_or_default();
        if begin.len() == whole.len() {
            format!("{}{of} {whole}", self.workspace)
        } else {
            format!("{}{of} {begin}... ({} bytes)", self.workspace, whole.len())
        }
    }
}

/// Whose `./dev` a run's job starts: its setup, its flags, its test step. The tests are built from the branch either way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tool {
    /// The one main's CI published, by its hash. Nothing of the tool is compiled in the job.
    Mains(String),
    /// The branch's own, built in the job, and why.
    Own(String),
}

impl std::fmt::Display for Tool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Tool::Mains(hash) => write!(f, "main's tool {hash}"),
            Tool::Own(why) => write!(f, "the branch's own tool ({why})"),
        }
    }
}

/// The tool for `req`. Main's hash and the store are asked only when they matter. A measurement branch may lack the very guards it
/// measures, so its own tool never runs in a job: without main's the run is refused. Any other branch then builds its own.
pub fn choose_tool(
    req: &Request,
    knows_input: bool,
    main: &dyn Fn() -> Result<String, String>,
    published: &mut dyn FnMut(&str) -> Result<bool, String>,
) -> Result<Tool, String> {
    if req.rehearsal {
        return Ok(Tool::Own(
            "a rehearsal takes it from main's store alone or builds it, as a release does".into(),
        ));
    }
    if req.own_tool {
        return Ok(Tool::Own("--own-tool".into()));
    }
    let mut mains = || {
        if !knows_input {
            return Err(format!(
                ".gitea/workflows/{WORKFLOW} on {} cannot be told to use main's tool: merge origin/main into the branch and push it",
                req.git_ref
            ));
        }
        let hash = main()?;
        match published(&hash) {
            Ok(true) => Ok(hash),
            Ok(false) => Err(format!(
                "main's tool {hash} isn't published for {} yet: start it again in a few minutes",
                req.os.input()
            )),
            Err(e) => Err(format!("whether main's tool {hash} is published is not known: {e}")),
        }
    };
    match mains() {
        Ok(hash) => Ok(Tool::Mains(hash)),
        Err(why) if crate::trailers::measurement_refusal(&req.git_ref).is_some() => Err(format!(
            "{} is a measurement branch and runs only with main's tool. {why}",
            req.git_ref
        )),
        Err(why) => Ok(Tool::Own(why)),
    }
}

/// The next step when main's tool did the job's steps and no test started: the branch may need its own tool for them.
fn own_tool_hint(tool: &Tool, git_ref: &str, report: &RunReport) -> Option<String> {
    let started = report.stress.summary.is_some() || !report.stress.tests.is_empty();
    if started || report.verdict == Verdict::Green || !matches!(tool, Tool::Mains(_)) {
        return None;
    }
    let next = if crate::trailers::measurement_refusal(git_ref).is_some() {
        "a measurement branch cannot use its own: write the proof as a test of the function, on a branch that leaves the actions as they are"
    } else {
        "run it again with --own-tool"
    };
    Some(format!(
        "no test started, and the job's steps ran with main's tool. If the branch changed the tool together with an action, a register or a \
         contract, {next}"
    ))
}

/// Main's store of the tool below a server, as `dev` names it (`download_any`); a test holds the two equal.
pub const TOOL_STORE: &str = "api/packages/paddock-build-inputs/generic/paddock-dev";

/// Whether main's store has the tool of `hash` for `os`: its checksum file is read, the first one `dev` asks for.
fn is_published(http: &mut dyn crate::http::Http, server: &str, token: &str, os: Os, hash: &str) -> Result<bool, String> {
    let url = format!("{}/{TOOL_STORE}/{hash}/{}.sha256", server.trim_end_matches('/'), os.tool_file());
    match http.get_text(&url, token) {
        Ok(_) => Ok(true),
        Err(e) if crate::wait::http_status(&e) == Some(404) => Ok(false),
        Err(e) => Err(e),
    }
}

/// The branch `r` names, or why it is refused: a run on `main` is what a landing reads.
pub fn branch(r: &str) -> Result<String, String> {
    let b = r.trim().strip_prefix("refs/heads/").unwrap_or(r.trim());
    if b == "main" {
        return Err("--ref main is refused: a run on main is what a landing reads; push a branch and run it there".into());
    }
    if !super::trial::valid_branch(b) {
        return Err(format!("--ref {b:?} is not a branch name (letters, digits, . _ - and /, no `..`)"));
    }
    Ok(b.to_string())
}

/// The workspace folder `w` names, or why it is refused: a relative path of plain folder names.
pub fn workspace(w: &str) -> Result<String, String> {
    let w = w.trim().trim_end_matches('/');
    let plain_part = |p: &str| !p.is_empty() && p != "." && p != ".." && p.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    if w.is_empty() || w.starts_with('/') || !w.split('/').all(plain_part) {
        return Err(format!(
            "--workspace {w:?} is not a folder of the repository (a relative path of plain folder names, like crates or apps/dyno)"
        ));
    }
    Ok(w.to_string())
}

/// The filterset, or why it is refused: one line, not empty, at most [`MAX_FILTER`] bytes.
pub fn filter(f: &str) -> Result<String, String> {
    let f = f.trim();
    if f.is_empty() {
        return Err("--filter is empty: name the test, for example test(=module::tests::name)".into());
    }
    if f.chars().any(char::is_control) {
        return Err("--filter holds a line break or a control character: give one filterset on one line".into());
    }
    if f.len() > MAX_FILTER {
        return Err(format!("--filter is {} bytes; the most is {MAX_FILTER}", f.len()));
    }
    Ok(f.to_string())
}

/// `--stress` is 1 to `most` (the one range check of `run-test` and `run-test --new`).
pub fn check_stress(stress: u32, most: u32) -> Result<u32, String> {
    if stress == 0 || stress > most {
        return Err(format!("--stress {stress} is out of range: use 1 to {most}"));
    }
    Ok(stress)
}

/// How often `run-test --new` runs each test: `--stress` when given, else [`NEW_STRESS_DEFAULT`]; checked the same way as `parse`.
pub fn new_stress(a: &RunTestArgs) -> Result<u32, String> {
    check_stress(a.stress.unwrap_or(NEW_STRESS_DEFAULT), MAX_STRESS)
}

/// Checks the command line (nothing is read or sent).
pub fn parse(a: &RunTestArgs) -> Result<Request, String> {
    let given = |v: &Option<String>| v.clone().unwrap_or_default();
    let packages = named_packages(a)?;
    let (clippy, packages) = match a.clippy {
        true => (Some(packages), Packages::All),
        false => (None, packages),
    };
    let (os, stress, filter) = if clippy.is_some() {
        (Os::Linux, 1, String::new())
    } else {
        (
            a.os.ok_or("--os is required")?,
            a.stress.ok_or("--stress is required")?,
            filter(&given(&a.filter))?,
        )
    };
    check_stress(stress, MAX_STRESS)?;
    let max = super::dispatch::max_of(&a.max)?;
    let git_ref = branch(&a.git_ref)?;
    refuse_proof_on_mac(os, &git_ref)?;
    refuse_own_tool(a, &git_ref)?;
    Ok(Request {
        os,
        workspace: workspace(&given(&a.workspace))?,
        clippy,
        packages,
        filter,
        stress,
        rehearsal: a.rehearsal,
        own_tool: a.own_tool,
        git_ref,
        max,
    })
}

/// What Clippy looks at, or whose tests are built.
fn named_packages(a: &RunTestArgs) -> Result<Packages, String> {
    if let Some(os) = a.os.filter(|os| a.clippy && *os != Os::Linux) {
        return Err(format!(
            "--clippy runs on the Linux machine, not on {}. Next step: leave --os away; on the Mac itself the push check looks",
            os.input()
        ));
    }
    if a.package.is_empty() {
        return Ok(Packages::All);
    }
    Packages::parse(&a.package.join(" ")).map_err(|why| format!("--package: {why}"))
}

/// The macOS runner is the user's own Mac, so a test whose guard was taken out doesn't run there. The workflow asks the same of a run that is
/// started by hand.
fn refuse_proof_on_mac(os: Os, git_ref: &str) -> Result<(), String> {
    if os != Os::Macos || crate::trailers::measurement_refusal(git_ref).is_none() {
        return Ok(());
    }
    Err(format!(
        "{git_ref} is a measurement branch and doesn't run on macOS: that runner is the user's own Mac, and a guard may be taken out in the \
         branch. Next step: for macOS push the tests without the change under the item's own branch name and run that; the proof itself runs with \
         --os linux or --os windows"
    ))
}

/// A measurement branch never runs a tool of its own in a job: the guards it took out would be missing in the job's own steps, not only in
/// the test.
fn refuse_own_tool(a: &RunTestArgs, git_ref: &str) -> Result<(), String> {
    let flag = if a.own_tool {
        "--own-tool"
    } else if a.rehearsal {
        "--rehearsal"
    } else {
        return Ok(());
    };
    if crate::trailers::measurement_refusal(git_ref).is_none() {
        return Ok(());
    }
    Err(format!(
        "{flag} builds the branch's own ./dev, and {git_ref} is a measurement branch: its tool may lack a guard, and the job's own steps run \
         with it. Next step: leave {flag} away, the job then uses main's tool; to show what a guard of the tool does, write the proof as a \
         test of the function and name it with --filter"
    ))
}

/// Reads a file of the ref's tree: `Ok(None)` when the tree has no such file.
pub type ReadAtRef<'a> = &'a dyn Fn(&str) -> Result<Option<String>, String>;

/// Whether a dispatch with these `key=value` inputs would start this workflow on the Mac by hand, however `macos` is written.
pub fn is_by_hand_on_the_mac(workflow: &str, inputs: &[String]) -> bool {
    let os = inputs.iter().filter_map(|i| i.split_once('=')).filter(|(k, _)| *k == "os");
    workflow == WORKFLOW && os.into_iter().any(|(_, v)| v.trim().eq_ignore_ascii_case(Os::Macos.input()))
}

/// Whether the workflow file declares the input `name`.
fn declares(workflow: &str, name: &str) -> bool {
    crate::log_text::or_warn(
        yaml_rust2::YamlLoader::load_from_str(workflow),
        &format!("whether the workflow takes `{name}` is not known"),
    )
    .is_some_and(|docs| docs.iter().any(|d| !d["on"]["workflow_dispatch"]["inputs"][name].is_badvalue()))
}

/// Whether the ref's tree can run the request, and then whether its workflow can be told to use main's tool: it has the workflow, the workspace is a Cargo workspace, and the workspace's nextest
/// configuration has the `ci` profile (the hang guard the workflow runs under). `Err` names what is missing and the next step.
pub fn check_tree(read: ReadAtRef<'_>, req: &Request) -> Result<bool, String> {
    let wf = format!(".gitea/workflows/{WORKFLOW}");
    let Some(workflow) = read(&wf)? else {
        return Err(format!(
            "{wf} is not on {}: merge origin/main into the branch (the workflow landed there) and push it",
            req.git_ref
        ));
    };
    if req.rehearsal && !declares(&workflow, "rehearsal") {
        return Err(format!(
            "{wf} on {} has no input `rehearsal`, so --rehearsal would run the ordinary path: merge origin/main into the branch and push it",
            req.git_ref
        ));
    }
    let asked = [("clippy", req.clippy.is_some()), ("package", req.named().is_some())];
    if let Some((missing, _)) = asked.iter().find(|(input, asked)| *asked && !declares(&workflow, input)) {
        return Err(format!(
            "{wf} on {} has no input `{missing}`: merge origin/main into the branch and push it",
            req.git_ref
        ));
    }
    if req.os == Os::Macos
        && let Some(missing) = ["may_run", "may_run_at"].into_iter().find(|i| !declares(&workflow, i))
    {
        return Err(format!(
            "{wf} on {} has no input `{missing}`, so on macOS, the user's own Mac, it could also run tests of code that deletes or ends things: \
             merge origin/main into the branch and push it",
            req.git_ref
        ));
    }
    let manifest = format!("{}/Cargo.toml", req.workspace);
    let text = read(&manifest)?.ok_or_else(|| {
        format!(
            "{manifest} is not on {}: --workspace names no Cargo workspace. Next step: name one of crates, kit, \
             tools/paddock-dev or apps/<app>, or push the commit that adds it",
            req.git_ref
        )
    })?;
    let t: toml::Table = text.parse().map_err(|e| format!("{manifest} is not TOML: {e}"))?;
    if !t.contains_key("workspace") {
        return Err(format!(
            "{manifest} has no [workspace]: --workspace names the workspace's root folder (crates, tools/paddock-dev, apps/<app>)"
        ));
    }
    if req.clippy.is_some() {
        return Ok(declares(&workflow, "tool_hash"));
    }
    let config = format!("{}/.config/nextest.toml", req.workspace);
    let has_ci = read(&config)?
        .and_then(|c| c.parse::<toml::Table>().ok())
        .is_some_and(|c| c.get("profile").and_then(|p| p.get("ci")).is_some_and(toml::Value::is_table));
    if !has_ci {
        return Err(format!(
            "{config} has no [profile.ci]: the run would have no hang guard (its slow-timeouts); add the profile to the workspace first"
        ));
    }
    Ok(declares(&workflow, "tool_hash"))
}

// ---- the stress log ----

/// A test as nextest names it: the binary id and the test name.
pub type TestId = (String, String);

/// One failed iteration of a test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// The iteration (1-based).
    pub iteration: u32,
    /// How it ended (`FAIL`, `TIMEOUT`, `SIGSEGV`...).
    pub status: String,
    /// The first error its output shows (the panic and its message), `None` when the log holds none.
    pub error: Option<String>,
}

/// One test over the iterations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TestRuns {
    /// Iterations it passed.
    pub passed: u32,
    /// Its failed iterations, in the log's order.
    pub failures: Vec<Failure>,
    /// Failed iterations the results file counts that the log does not list (no iteration, no error text to show).
    pub unlisted_failures: u32,
}

impl TestRuns {
    /// The iterations that failed.
    pub fn failed(&self) -> u32 {
        u32::try_from(self.failures.len())
            .unwrap_or(u32::MAX)
            .saturating_add(self.unlisted_failures)
    }

    /// The iterations of `asked` that gave no result of this test.
    pub fn not_run(&self, asked: u32) -> u32 {
        asked.saturating_sub(self.passed.saturating_add(self.failed()))
    }
}

/// nextest's own count of the iterations (`Summary [..] 3/3 stress run iterations: 3 passed`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    /// Iterations that ran.
    pub done: u32,
    /// Iterations asked.
    pub total: u32,
    /// Iterations in which every test passed.
    pub passed: u32,
    /// Iterations in which a test failed.
    pub failed: u32,
}

/// What a stress run's log shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StressLog {
    /// Each test that ran, by name.
    pub tests: BTreeMap<TestId, TestRuns>,
    /// nextest's summary, `None` when the log has none (the run did not end, or it was no stress run).
    pub summary: Option<Summary>,
}

fn re(p: &str) -> Regex {
    // The patterns are literals of this file, checked by the tests.
    #[allow(clippy::expect_used)]
    Regex::new(p).expect("a valid pattern")
}

/// A test's end in a stress run: status, `[iteration/total]`, `(n/m)`, binary id, test name. nextest pads both counters to the width of
/// the total (`( 1/16)`, `[ 1/10]`): run 11189 listed 7 of 16 tests because this pattern took `(\d+/\d+)` only, losing every test numbered below 10.
static STATUS: LazyLock<Regex> = LazyLock::new(|| {
    use crate::nextest_log::{ITERATION, POSITION, TOOK};
    re(&format!(
        r"^\s*({})\s+{TOOK}\s+{ITERATION}\s+{POSITION}\s+(\S+)\s+(\S.*?)\s*$",
        *crate::nextest_log::STATUS_WORDS
    ))
});
/// Whether `line` is a test's end line of a stress run, the one question of the test over the recorded logs.
pub fn is_stress_status_line(line: &str) -> bool {
    STATUS.is_match(line)
}
/// nextest's last line of a stress run.
static SUMMARY: LazyLock<Regex> = LazyLock::new(|| re(r"^\s*Summary \[[^\]]*\]\s+(\d+)/(\d+) stress run iterations?: (.*)$"));
/// Where a panic is reported; its message is the next line that is not empty.
static PANIC: LazyLock<Regex> = LazyLock::new(|| re(r"panicked at (.+?):?\s*$"));
/// A line that ends one test's output (the next status line, an iteration's summary, the run's summary).
static BOUNDARY: LazyLock<Regex> =
    LazyLock::new(|| re(r"^\s*(Stress test |Summary \[|(PASS|FAIL|SLOW|TIMEOUT|TMT|ABORT|LEAK|SIG[A-Z0-9]+)\s+\[)"));

/// The `<n> <word>` counts of a summary's tail (`2 passed, 4 failed`).
fn counts(tail: &str) -> BTreeMap<String, u32> {
    tail.split(',')
        .filter_map(|part| {
            let (n, word) = part.trim().split_once(' ')?;
            Some((word.trim().to_string(), n.parse().ok()?))
        })
        .collect()
}

/// Reads a stress run from a job log (a raw log or the recorder's trimmed one, [`super::record::trim_log`] keeps these lines).
/// `failure-output = "immediate-final"` prints each failure twice: an iteration's test counts once.
pub fn read_stress(log: &str) -> StressLog {
    let mut out = StressLog::default();
    let mut seen: std::collections::BTreeSet<(u32, TestId)> = std::collections::BTreeSet::new();
    // The failure whose output is being read, and whether its panic line was seen (the message is the next line).
    let mut open: Option<(TestId, usize)> = None;
    let mut panic_at: Option<String> = None;
    for raw in log.lines() {
        let line = plain(raw);
        if let Some(c) = STATUS.captures(&line) {
            panic_at = None;
            open = None;
            let status = c[1].to_string();
            let iteration: u32 = c[2].parse().unwrap_or(0);
            let id: TestId = (c[3].to_string(), c[4].to_string());
            if !seen.insert((iteration, id.clone())) {
                continue;
            }
            let t = out.tests.entry(id.clone()).or_default();
            if crate::nextest_log::passed(&status) {
                t.passed += 1;
            } else {
                t.failures.push(Failure {
                    iteration,
                    status,
                    error: None,
                });
                open = Some((id, t.failures.len() - 1));
            }
            continue;
        }
        if let Some(c) = SUMMARY.captures(&line) {
            let n = counts(&c[3]);
            out.summary = Some(Summary {
                done: c[1].parse().unwrap_or(0),
                total: c[2].parse().unwrap_or(0),
                passed: n.get("passed").copied().unwrap_or(0),
                failed: n.iter().filter(|(k, _)| k.as_str() != "passed").map(|(_, v)| *v).sum(),
            });
            open = None;
            continue;
        }
        if BOUNDARY.is_match(&line) {
            open = None;
            panic_at = None;
            continue;
        }
        let Some((id, i)) = &open else { continue };
        let text = line.trim();
        if let Some(at) = &panic_at {
            if text.is_empty() {
                continue;
            }
            if let Some(f) = out.tests.get_mut(id).and_then(|t| t.failures.get_mut(*i)) {
                f.error = Some(format!("panicked at {at}: {text}"));
            }
            open = None;
            panic_at = None;
        } else if let Some(c) = PANIC.captures(text) {
            panic_at = Some(c[1].to_string());
        }
    }
    out
}

/// The first failure of a stress run (the earliest iteration), with its error when the log holds one.
fn first_failure(stress: &StressLog) -> Option<String> {
    let all = stress.tests.iter().flat_map(|(id, t)| t.failures.iter().map(move |f| (id, f)));
    let ((bin, test), f) = all.min_by_key(|(_, f)| (f.iteration, f.error.is_none()))?;
    let error = f.error.as_ref().map(|e| format!(": {e}")).unwrap_or_default();
    Some(format!(
        "{bin} {test} {} in iteration {}/{}{error}",
        f.status,
        f.iteration,
        stress.summary.map_or(f.iteration, |s| s.total)
    ))
}

// ---- the report ----

/// The verdict of one run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Every planned iteration ran and every test passed in each.
    Green,
    /// A test failed in at least one iteration.
    Red,
    /// The run cannot say: why.
    NotMeasured(String),
}

impl Verdict {
    /// The exit code.
    pub fn exit(&self) -> Exit {
        match self {
            Verdict::Green => Exit::Ok,
            Verdict::Red => Exit::Findings,
            Verdict::NotMeasured(_) => Exit::NotMeasured,
        }
    }
}

/// What the tests of a run show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunReport {
    /// The run's id.
    pub run: u64,
    /// The job's name, `None` when the run has no job that ran.
    pub job: Option<String>,
    /// The job's page, where its log reads.
    pub job_url: Option<String>,
    /// The first error of the job's failed step, when it failed.
    pub job_error: Option<String>,
    /// The stress log.
    pub stress: StressLog,
    /// Whether [`ARTIFACT`] is listed on the run (`None`: the list could not be read).
    pub artifact: Option<bool>,
    /// The iterations asked.
    pub asked: u32,
    /// The commit the run tested (`ci run-test --new` compares it with the one it checked).
    pub head: String,
    /// Where the per-test counts of `stress` come from.
    pub counts: Counts,
    /// Each test whose count in the job log differs from the results file's (the file wins), in words.
    pub differences: Vec<String>,
    /// The tests the results file of the run (nextest's JUnit in [`ARTIFACT`], never the log text) shows ran, as `<binary id> <test>`;
    /// the reason when the file could not be read.
    pub ran: Result<Vec<String>, String>,
    /// The tests that said they could not look.
    pub not_measured: CouldNotLook,
    /// The run is not green only because some tests could not look: every test passed as often as asked, and nothing else in the job failed.
    pub only_blind: bool,
    /// The tests that the system built, from nextest's own list ([`LISTED`]), or why that is not known.
    pub built: Result<Listing, Unlisted>,
    /// What the proof step of a rehearsal printed, `None` when the job log does not hold it.
    pub release_path: Option<String>,
    /// Whose `./dev` the job started, as its log says; `None`: the log does not say it.
    pub tool: Option<String>,
    /// The tests are over and the run's page is still being made.
    pub page_to_come: bool,
    /// The verdict.
    pub verdict: Verdict,
}

/// What a run says about its tests that could not look (roadmap 1784). nextest counts such a test as passed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CouldNotLook {
    /// The tests were asked: what [`NOT_MEASURED`] holds.
    Asked(paddock_env::not_measured::Read),
    /// The run's results hold no such file: its workflow is from before roadmap 1784.
    NotAsked,
    /// The run's results could not be read: why.
    Unknown(String),
}

impl CouldNotLook {
    /// The records, one for each test: a repeated test says the same in every iteration.
    fn tests(&self) -> Vec<&paddock_env::not_measured::Record> {
        match self {
            CouldNotLook::Asked(read) => one_each(read),
            CouldNotLook::NotAsked | CouldNotLook::Unknown(_) => Vec::new(),
        }
    }

    /// The line that says what a pass of this run is worth when nobody read which tests could not look; `None` when it was read.
    fn unread(&self) -> Option<String> {
        match self {
            CouldNotLook::Asked(_) => None,
            CouldNotLook::NotAsked => Some(
                "this run did not ask which tests could not look; a test that could not look counts as passed here. Next: merge main into the \
                 branch and run it again"
                    .to_string(),
            ),
            CouldNotLook::Unknown(why) => Some(format!(
                "which tests could not look is not known ({why}); a test that could not look counts as passed here. Next: read the job log, or run \
                 it again"
            )),
        }
    }
}

/// The first record of each test in `read`, in order.
pub(crate) fn one_each(read: &paddock_env::not_measured::Read) -> Vec<&paddock_env::not_measured::Record> {
    let mut seen = std::collections::BTreeSet::new();
    read.records.iter().filter(|r| seen.insert((&r.package, &r.test))).collect()
}

/// Whether `record` is of the test `bin test` (nextest's binary id starts with the package).
fn is_of(record: &paddock_env::not_measured::Record, bin: &str, test: &str) -> bool {
    record.test == test && (record.package.is_empty() || bin.split("::").next() == Some(record.package.as_str()))
}

/// Where a run's per-test counts come from. The results file (nextest's JUnit) holds one case per test and iteration, written by nextest
/// itself; a log is text the runner streamed and a reader parsed (runs 11234 and 11249 read 4 of 13 tests from a log that held all 13), so
/// the log is the fallback only, and the report names which one it used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Counts {
    /// The results file of the artifact.
    Results,
    /// The job log, because the results file could not be read: why.
    Log(String),
}

/// What [`reconcile`] found besides the counts it took from the results file.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Reconciled {
    /// Per test, where the job log's count differed from the file's (the file wins), in words.
    pub differences: Vec<String>,
    /// The tests the log shows and the file lacks: their count stays the log's, and the file cannot vouch for them.
    pub missing_from_file: Vec<TestId>,
}

/// What the runner writes in the log in the place of each of its secrets, also inside a test's name.
const MASK: &str = "***";

/// Gives the tests whose names the log masks the names they have in the results file, and says so. One that fits several tests of the file, or
/// none, keeps its masked name: which test it was cannot be told.
fn unmask(stress: &mut StressLog, file: &BTreeMap<TestId, (u32, u32)>) -> Vec<String> {
    let name = |(bin, test): &TestId| format!("{bin} {test}");
    let masked: Vec<TestId> = stress.tests.keys().filter(|id| name(id).contains(MASK)).cloned().collect();
    let mut notes = Vec::new();
    for id in masked {
        let parts: Vec<String> = name(&id).split(MASK).map(regex::escape).collect();
        let Ok(fits) = regex::Regex::new(&format!("^{}$", parts.join(r"\S+"))) else {
            continue;
        };
        let free = |real: &&TestId| !stress.tests.contains_key(*real) && fits.is_match(&name(real));
        let fitting: Vec<&TestId> = file.keys().filter(free).collect();
        let [real] = fitting[..] else { continue };
        if let Some(t) = stress.tests.remove(&id) {
            notes.push(format!("{}: the log masks a part of this name", name(real)));
            stress.tests.insert(real.clone(), t);
        }
    }
    notes
}

/// Puts the counts of the results file into `stress` and says where the job log differed. A test the log shows and the file lacks keeps
/// the log's count and is named in `missing_from_file`.
pub fn reconcile(stress: &mut StressLog, results: &[(String, super::results::Outcome)]) -> Reconciled {
    use super::results::Outcome as O;
    let mut file: BTreeMap<TestId, (u32, u32)> = BTreeMap::new();
    for (id, outcome) in results {
        let Some((bin, test)) = id.split_once(' ') else { continue };
        let c = file.entry((bin.to_string(), test.to_string())).or_default();
        match outcome {
            O::Passed | O::Flaky => c.0 += 1,
            O::Failed => c.1 += 1,
            O::Skipped => {}
        }
    }
    let mut out = Reconciled {
        differences: unmask(stress, &file),
        ..Reconciled::default()
    };
    let notes = &mut out.differences;
    for ((bin, test), (passed, failed)) in &file {
        let t = stress.tests.entry((bin.clone(), test.clone())).or_default();
        if t.passed != *passed || t.failed() != *failed {
            notes.push(format!(
                "{bin} {test}: the log shows {} passed, {} failed; the results file shows {passed} passed, {failed} failed",
                t.passed,
                t.failed()
            ));
        }
        t.passed = *passed;
        t.unlisted_failures = failed.saturating_sub(u32::try_from(t.failures.len()).unwrap_or(u32::MAX));
    }
    for ((bin, test), t) in &stress.tests {
        if !file.contains_key(&(bin.clone(), test.clone())) {
            notes.push(format!(
                "{bin} {test}: in the log ({} passed, {} failed) and not in the results file; the log's count stays",
                t.passed,
                t.failed()
            ));
            out.missing_from_file.push((bin.clone(), test.clone()));
        }
    }
    out
}

/// Why a green read cannot stand when the counts come from the results file (ER-33): a test with fewer results than asked iterations, or
/// one the log shows and the file lacks, was not measured as asked.
pub fn counts_gap(stress: &StressLog, asked: u32, missing_from_file: &[TestId], source: &str) -> Option<String> {
    if let Some((bin, test)) = missing_from_file.first() {
        return Some(format!(
            "{bin} {test} is in the log and not in the results file ({} such tests)",
            missing_from_file.len()
        ));
    }
    let short: Vec<String> = stress
        .tests
        .iter()
        .filter(|(_, t)| t.not_run(asked) > 0)
        .map(|((bin, test), t)| format!("{bin} {test}: {} of {asked} results", t.passed + t.failed()))
        .collect();
    (!short.is_empty()).then(|| format!("fewer results than asked in {source}: {}", short.join("; ")))
}

/// The verdict of a stress log, for `asked` iterations, from a job that ended `job_failed` (or not).
pub fn judge(stress: &StressLog, asked: u32, job_failed: bool, job_error: Option<&str>) -> Verdict {
    if stress.tests.values().any(|t| t.failed() > 0) || stress.summary.is_some_and(|s| s.failed > 0) {
        return Verdict::Red;
    }
    let why = match stress.summary {
        None => "the log has no stress run summary (the run did not reach or finish the tests)".to_string(),
        Some(_) if stress.tests.is_empty() => "the filter selected no test".to_string(),
        Some(s) if s.total != asked || s.done != asked => format!("{} of {asked} iterations ran (the run planned {})", s.done, s.total),
        Some(_) if job_failed => format!(
            "every iteration passed but the job failed outside the tests: {}",
            job_error.unwrap_or("first error not found")
        ),
        Some(_) => return Verdict::Green,
    };
    Verdict::NotMeasured(match (job_failed, job_error) {
        (true, Some(e)) if !why.contains(e) => format!("{why}; the job failed: {e}"),
        _ => why,
    })
}

/// Whether a test was selected and each has a passed result for every iteration asked.
fn every_one_passed(stress: &StressLog, asked: u32) -> bool {
    !stress.tests.is_empty() && stress.tests.values().all(|t| t.passed == asked && t.failed() == 0)
}

/// What the name of run-test.yml's test job begins with; its system stands behind it.
pub const TEST_JOB: &str = "run-test (";

/// The run's one test job, by its name (a matrix of one OS has exactly one): the job that makes the page is listed beside it.
fn test_job(jobs: &[TimedJob]) -> Option<&TimedJob> {
    jobs.iter()
        .find(|j| j.name.starts_with(TEST_JOB) && !matches!(j.outcome, JobOutcome::Skipped))
}

/// Whether `job` is over, whatever the rest of its run still does. A word that this reader doesn't know is no end.
fn has_ended(job: &TimedJob) -> bool {
    matches!(job.outcome, JobOutcome::Passed | JobOutcome::Failed | JobOutcome::Cancelled)
}

/// What is known of a run.
enum Reading<R> {
    /// The test job is over, or the whole run is.
    Over(Box<R>),
    /// The test job goes on, or waits for a runner.
    Going(Box<R>),
}

impl<R> Reading<R> {
    /// The report, whether the job is over or not.
    fn known(self) -> R {
        let (Reading::Over(report) | Reading::Going(report)) = self;
        *report
    }
}

/// Reads run `run`, asked for `asked` iterations. Its tests are judged as soon as their job has ended; the page of the run may still be made.
///
/// # Errors
/// The server could not be asked, or the test job has ended and its log or its results can't be read yet.
pub fn read(client: &mut Client, run: u64, asked: u32) -> Result<RunReport, String> {
    let info = client.run(run)?.ok_or_else(|| format!("the server has no run {run}"))?;
    Ok(reading(client, &info, asked)?.known())
}

/// [`read`] for a run that the server has just told of.
fn reading(client: &mut Client, info: &RunInfo, asked: u32) -> Result<Reading<RunReport>, String> {
    let run = info.id;
    let nothing = |artifact: Option<bool>, why: &str, verdict: String| {
        Box::new(RunReport {
            run,
            job: None,
            job_url: None,
            job_error: None,
            stress: StressLog::default(),
            artifact,
            asked,
            head: info.head_sha.clone(),
            counts: Counts::Log(why.to_string()),
            differences: Vec::new(),
            ran: Err(why.to_string()),
            not_measured: CouldNotLook::Unknown(why.to_string()),
            only_blind: false,
            built: Err(Unlisted::NotThere(why.to_string())),
            release_path: None,
            tool: None,
            page_to_come: false,
            verdict: Verdict::NotMeasured(verdict),
        })
    };
    let jobs = client
        .all_jobs(run)?
        .ok_or_else(|| format!("the server has no job list for run {run}"))?;
    let job = test_job(&jobs);
    if !info.finished() && !job.is_some_and(has_ended) {
        let why = format!("run {run} has not finished ({})", info.status);
        return Ok(Reading::Going(nothing(None, "the run has not finished", why)));
    }
    let artifact = crate::log_text::or_warn(
        client.run_artifacts(run, ARTIFACT),
        &format!("whether run {run} has kept its results is not known"),
    )
    .flatten()
    .map(|a| a.iter().any(|x| x.name == ARTIFACT));
    let Some(job) = job else {
        let why = format!("run {run} has no job that ran (conclusion {:?})", info.conclusion);
        return Ok(Reading::Over(nothing(artifact, "the run has no job that ran", why)));
    };
    let log = client.log(job.id)?;
    let job_failed = job.outcome == JobOutcome::Failed;
    let mut stress = log.as_deref().map(read_stress).unwrap_or_default();
    // The counts come from the results file when it is there, the log only as the fallback that names itself.
    let files = read_artifact(client, run);
    // The job has only just ended, and the server may not have stored everything yet. The log alone is no result then.
    if !info.finished() && job.outcome != JobOutcome::Cancelled {
        let unread = match (&log, &files) {
            (None, _) => Some("its log is not there"),
            (_, Err(why)) => Some(why.as_str()),
            _ => None,
        };
        if let Some(why) = unread {
            return Err(format!(
                "the tests of run {run} have ended, and what they did can't be read yet: {why}"
            ));
        }
    }
    let results = files.as_ref().map_err(String::clone).and_then(|zip| results_of(zip, run));
    let not_measured = files
        .as_ref()
        .map_or_else(|why| CouldNotLook::Unknown(why.clone()), |zip| not_measured_of(zip));
    let built = match &files {
        Ok(zip) => built_of(zip),
        Err(why) => Err(Unlisted::NotThere(why.clone())),
    };
    let (counts, differences, gap) = match &results {
        Ok(r) => {
            let found = reconcile(&mut stress, r);
            let gap = counts_gap(&stress, asked, &found.missing_from_file, "the results file");
            (Counts::Results, found.differences, gap)
        }
        // The log alone (no results file): a test with fewer results than asked is not measured either.
        Err(why) => (Counts::Log(why.clone()), Vec::new(), counts_gap(&stress, asked, &[], "the job log")),
    };
    let ran = results.map(|r| ran_names(&r));
    // A test's failure is the error, else what the step said.
    let job_error = job_failed.then(|| {
        first_failure(&stress).unwrap_or_else(|| super::step_log::first_error(log.as_deref(), job.failed_spans.first()).to_string())
    });
    // Every test has all its passes: when the job failed, it failed for the tests that could not look (`ci test-results collect`).
    let whole = job_failed && gap.is_none() && stress.summary.is_some() && every_one_passed(&stress, asked);
    let verdict = match (&log, &job.outcome) {
        (None, _) => Verdict::NotMeasured(format!("the log of job {} could not be read", job.id)),
        (_, JobOutcome::Cancelled) => Verdict::NotMeasured(format!("job {:?} was cancelled", job.name)),
        // Skipped, unfinished or a word this reader does not know: no pass, whatever the log says (ER-33).
        (_, o) if !matches!(o, JobOutcome::Passed | JobOutcome::Failed) => {
            Verdict::NotMeasured(format!("job {:?} ended neither as passed nor as failed ({o:?})", job.name))
        }
        _ => match (judge(&stress, asked, job_failed, job_error.as_deref()), gap) {
            (Verdict::Green, Some(why)) => Verdict::NotMeasured(why),
            // A log cut off before nextest's summary (a test that prints much): the job passed and the results file has every iteration.
            (Verdict::NotMeasured(_), None)
                if job.outcome == JobOutcome::Passed
                    && matches!(counts, Counts::Results)
                    && stress.summary.is_none()
                    && every_one_passed(&stress, asked) =>
            {
                Verdict::Green
            }
            (v, _) => v,
        },
    };
    let read_whole = matches!(&not_measured, CouldNotLook::Asked(n) if !n.is_clean() && n.unreadable == 0);
    let only_blind = read_whole && (verdict == Verdict::Green || (whole && job.failed_steps == [COLLECT_STEP]));
    let verdict = match (verdict, &not_measured) {
        (Verdict::Red, _) => Verdict::Red,
        // A job that was cut or cancelled keeps its own reason beside it.
        (Verdict::NotMeasured(why), CouldNotLook::Asked(n)) if !n.is_clean() && !whole => {
            Verdict::NotMeasured(format!("{why}; {}", looked(&stress, n)))
        }
        (_, CouldNotLook::Asked(n)) if !n.is_clean() => Verdict::NotMeasured(looked(&stress, n)),
        (v, _) => v,
    };
    Ok(Reading::Over(Box::new(RunReport {
        run,
        job: Some(job.name.clone()),
        job_url: Some(job.html_url.clone()).filter(|u| !u.is_empty()),
        job_error,
        stress,
        artifact,
        asked,
        head: info.head_sha.clone(),
        counts,
        differences,
        ran,
        not_measured,
        only_blind,
        built,
        release_path: log.as_deref().and_then(release_path),
        tool: log.as_deref().and_then(tool_line),
        page_to_come: !info.finished(),
        verdict,
    })))
}

/// Whose tool the step [`TESTS_STEP`] of run-test.yml started, as it printed it (read as [`release_path`] reads its line).
fn tool_line(log: &str) -> Option<String> {
    log.lines()
        .find_map(|raw| Some(plain(raw).strip_prefix("::notice::run-test: ./dev is ")?.trim_end().to_string()))
}

/// What the step `The release path was taken` of run-test.yml printed. The runner writes the step's own text into the log too (`echo "::notice::...`),
/// and a test's output is indented: only a line that starts with the notice is the proof.
fn release_path(log: &str) -> Option<String> {
    let of = |raw: &str| {
        plain(raw)
            .strip_prefix("::notice::release path taken on ")
            .map(|t| t.trim_end().to_string())
    };
    log.lines().find_map(of)
}

/// [`read`] for a rehearsal of the release path: without its proof in the log a green run is not measured (ER-33).
pub fn read_rehearsal(client: &mut Client, run: u64, asked: u32) -> Result<RunReport, String> {
    read(client, run, asked).map(proven)
}

/// A rehearsal's report: green only with its proof.
fn proven(mut report: RunReport) -> RunReport {
    if report.verdict == Verdict::Green && report.release_path.is_none() {
        let why =
            "the tests passed, but the log has no line \"release path taken on\", so nothing shows that the job took the path of a release";
        report.verdict = Verdict::NotMeasured(why.to_string());
    }
    report
}

/// `<binary id>@stress-<n> <test>` as a `--stress-count` run may write the class of a test: the name without the stress suffix, which is
/// the name the filter and `--new` use. (The one real run of the tool shows whether nextest writes the suffix; a name without it is kept.)
fn without_stress_suffix(id: &str) -> String {
    match id.split_once(' ') {
        Some((class, test)) => format!("{} {test}", class.split_once("@stress-").map_or(class, |(c, _)| c)),
        None => id.to_string(),
    }
}

/// The results of run `run`, by name: every test case of the JUnit in [`ARTIFACT`] with how it ended. Names are `<binary id> <test>`, the one
/// name the log and the results share (`results_adapt`), without a stress suffix; a stress run lists a test once per iteration.
pub fn read_results(client: &mut Client, run: u64) -> Result<Vec<(String, super::results::Outcome)>, String> {
    results_of(&read_artifact(client, run)?, run)
}

/// The zip of [`ARTIFACT`] of run `run`.
fn read_artifact(client: &mut Client, run: u64) -> Result<Vec<u8>, String> {
    let list = client
        .run_artifacts(run, ARTIFACT)?
        .ok_or_else(|| format!("the server has no run {run}"))?;
    let a = list
        .iter()
        .find(|a| a.name == ARTIFACT && !a.expired)
        .ok_or_else(|| format!("run {run} has no artifact {ARTIFACT}"))?;
    client
        .artifact_zip(a.id, super::results::MAX_FILE_BYTES)?
        .ok_or_else(|| format!("the download of artifact {ARTIFACT} is gone (expired)"))
}

/// The tests that said they could not look, from the zip of [`ARTIFACT`].
fn not_measured_of(zip: &[u8]) -> CouldNotLook {
    match super::artifact::zip_names(zip) {
        Ok(names) if !names.iter().any(|n| n == NOT_MEASURED) => CouldNotLook::NotAsked,
        Ok(_) => match super::artifact::unzip_one(zip, NOT_MEASURED, super::results::MAX_FILE_BYTES) {
            Ok(text) => CouldNotLook::Asked(paddock_env::not_measured::Read::of(&String::from_utf8_lossy(&text))),
            Err(why) => CouldNotLook::Unknown(why),
        },
        Err(why) => CouldNotLook::Unknown(why),
    }
}

/// Why there is no list of what a system built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unlisted {
    /// The run gave none.
    NotThere(String),
    /// Its file is there and is no whole list: the step that makes it ended, and the tests come after it.
    Broken(String),
}

impl std::fmt::Display for Unlisted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Unlisted::NotThere(why) | Unlisted::Broken(why)) = self;
        write!(f, "{why}")
    }
}

/// The tests that the system built, from the zip of [`ARTIFACT`].
fn built_of(zip: &[u8]) -> Result<Listing, Unlisted> {
    let names = super::artifact::zip_names(zip).map_err(Unlisted::NotThere)?;
    if !names.iter().any(|n| n == LISTED) {
        return Err(Unlisted::NotThere(format!(
            "the run wrote no {LISTED}: its workflow is from before that list. Next: merge main into the branch and run it again"
        )));
    }
    let text = super::artifact::unzip_one(zip, LISTED, super::results::MAX_FILE_BYTES).map_err(Unlisted::NotThere)?;
    Listing::parse(&String::from_utf8_lossy(&text)).map_err(Unlisted::Broken)
}

/// `<n> passed, <m> not measured (<names>)`: nextest counts a test that could not look as passed, so its passes are taken off here.
fn looked(stress: &StressLog, read: &paddock_env::not_measured::Read) -> String {
    let blind = |bin: &str, test: &str| read.records.iter().any(|r| is_of(r, bin, test));
    let passed = stress
        .tests
        .iter()
        .filter(|((bin, test), t)| t.passed > 0 && t.failed() == 0 && !blind(bin, test))
        .count();
    format!("{passed} passed, {}", read.summary())
}

fn results_of(zip: &[u8], run: u64) -> Result<Vec<(String, super::results::Outcome)>, String> {
    use super::results::{Line, MAX_FILE_BYTES, Tool};
    let xml = super::artifact::unzip_one(zip, "junit.xml", MAX_FILE_BYTES).map_err(|e| format!("artifact {ARTIFACT}: {e}"))?;
    let mut out = Vec::new();
    for line in super::results_adapt::adapt(Tool::Nextest, &String::from_utf8_lossy(&xml)) {
        match line {
            Line::Test { id, outcome, .. } => out.push((without_stress_suffix(&id), outcome)),
            Line::Problem { why, .. } => return Err(format!("junit.xml of run {run}: {why}")),
            _ => {}
        }
    }
    Ok(out)
}

/// The names of the tests that ran: every case that was not skipped.
fn ran_names(results: &[(String, super::results::Outcome)]) -> Vec<String> {
    results
        .iter()
        .filter(|(_, o)| *o != super::results::Outcome::Skipped)
        .map(|(n, _)| n.clone())
        .collect()
}

/// The tests that ran, by name, from the results file of run `run` (see [`read_results`]).
pub fn read_ran(client: &mut Client, run: u64) -> Result<Vec<String>, String> {
    read_results(client, run).map(|r| ran_names(&r))
}

impl RunReport {
    /// Where the run's page will stand, while it is being made: the address of the run, which the test job's begins with.
    fn page(&self) -> Option<&str> {
        let job = self.job_url.as_deref().filter(|_| self.page_to_come)?;
        Some(job.split_once("/jobs/").map_or(job, |(run, _)| run))
    }

    /// The text lines.
    pub fn text(&self) -> String {
        let mut t = format!(
            "run {}: {}\n",
            self.run,
            match (&self.job, &self.job_url) {
                (Some(j), Some(u)) => format!("job {j:?}, log {u}"),
                (Some(j), None) => format!("job {j:?}"),
                _ => "no job ran".to_string(),
            }
        );
        if self.job.is_some() {
            t.push_str(&format!("tool: {}\n", self.tool.as_deref().unwrap_or("not named in the log")));
        }
        let mut blind = self.not_measured.tests();
        for ((bin, test), r) in &self.stress.tests {
            t.push_str(&format!(
                "{bin} {test}: {} passed, {} failed, {} not run of {}\n",
                r.passed,
                r.failed(),
                r.not_run(self.asked),
                self.asked
            ));
            blind.retain(|n| {
                let here = is_of(n, bin, test);
                if here {
                    t.push_str(&format!("  could not look: {}\n", n.reason));
                }
                !here
            });
            for f in &r.failures {
                t.push_str(&format!(
                    "  {} in iteration {}/{}: {}\n",
                    f.status,
                    f.iteration,
                    self.asked,
                    f.error.as_deref().unwrap_or("first error not in the log; read the job log")
                ));
            }
        }
        // A name that no line above has: a test that calls from a thread of its own.
        for n in blind {
            t.push_str(&format!("{} {}\n  could not look: {}\n", n.package, n.test, n.reason));
        }
        if let Some(line) = self.job.as_ref().and(self.not_measured.unread()) {
            t.push_str(&format!("{line}\n"));
        }
        t.push_str(&match &self.counts {
            Counts::Results => format!("counts: the results file of artifact {ARTIFACT} (junit.xml)\n"),
            Counts::Log(why) => format!("counts: the job log (no results file: {why})\n"),
        });
        for d in &self.differences {
            t.push_str(&format!("counts differ: {d}\n"));
        }
        match self.stress.summary {
            Some(s) => t.push_str(&format!(
                "iterations: {}/{} ran, {} passed, {} failed\n",
                s.done, self.asked, s.passed, s.failed
            )),
            None => t.push_str(&format!("iterations: no summary in the log (asked {})\n", self.asked)),
        }
        if let Some(p) = &self.release_path {
            t.push_str(&format!("release path taken on {p}\n"));
        }
        if let Some(e) = &self.job_error {
            t.push_str(&format!("job failed: {e}\n"));
        }
        t.push_str(&match self.artifact {
            Some(true) => format!("results: artifact {ARTIFACT} of run {}\n", self.run),
            Some(false) => format!("results: artifact {ARTIFACT} is missing from run {}\n", self.run),
            None => format!("results: the artifact list of run {} could not be read\n", self.run),
        });
        if let Some(page) = self.page() {
            t.push_str(&format!("page: still being made; it will stand at {page}\n"));
        }
        t.push_str(&match &self.verdict {
            Verdict::Green => "verdict: green".to_string(),
            Verdict::Red => "verdict: red".to_string(),
            Verdict::NotMeasured(why) => format!("verdict: not measured: {why}"),
        });
        t
    }

    /// The JSON data.
    pub fn data(&self) -> Value {
        let tests: Vec<Value> = self
            .stress
            .tests
            .iter()
            .map(|((bin, test), r)| {
                json!({
                    "binary": bin,
                    "test": test,
                    "passed": r.passed,
                    "failed": r.failed(),
                    "not_run": r.not_run(self.asked),
                    "failures": r.failures.iter().map(|f| json!({"iteration": f.iteration, "status": f.status, "error": f.error})).collect::<Vec<_>>(),
                })
            })
            .collect();
        json!({
            "run": self.run,
            "job": self.job,
            "job_url": self.job_url,
            "job_error": self.job_error,
            "asked": self.asked,
            "head": self.head,
            "release_path": self.release_path,
            "tool": self.tool,
            "page_to_come": self.page_to_come,
            "page_at": self.page(),
            "tests": tests,
            "counts": match &self.counts { Counts::Results => json!("results"), Counts::Log(why) => json!({"log": why}) },
            "count_differences": self.differences,
            "not_measured": match &self.not_measured {
                CouldNotLook::Asked(n) => json!({
                    "tests": n.names(),
                    "reasons": self.not_measured.tests().iter().map(|r| r.reason.as_str()).collect::<Vec<_>>(),
                    "unreadable_lines": n.unreadable,
                }),
                _ => json!({"unknown": self.not_measured.unread()}),
            },
            "ran": match &self.ran { Ok(n) => json!(n), Err(e) => json!({"unreadable": e}) },
            "iterations": self.stress.summary.map(|s| json!({"done": s.done, "total": s.total, "passed": s.passed, "failed": s.failed})),
            "artifact": self.artifact.map(|a| if a { ARTIFACT } else { "" }),
            "verdict": match &self.verdict {
                Verdict::Green => json!("green"),
                Verdict::Red => json!("red"),
                Verdict::NotMeasured(why) => json!({"not_measured": why}),
            },
        })
    }
}

// ---- the command ----

/// The time now in UTC, for the start and end lines (ER-62).
fn utc_now() -> String {
    jiff::Timestamp::from_second(super::time::now_secs()).map_or_else(|_| "unknown time".to_string(), |t| t.to_string())
}

/// The most names that one line shows.
const SHOWN_NAMES: usize = 20;

/// The names, or the first of many and how many follow.
fn some(names: &[String]) -> String {
    let more = names.len().saturating_sub(SHOWN_NAMES);
    let shown = names[..names.len() - more].join(", ");
    if more == 0 { shown } else { format!("{shown} and {more} more") }
}

/// What a run on macOS left out of its filter ([`clean_up`]).
fn kept_off(os: Os, report: &RunReport) -> Option<String> {
    if os != Os::Macos {
        return None;
    }
    let (listed, ran) = match (&report.built, &report.ran) {
        (Ok(listed), Ok(ran)) => (listed, ran.as_slice()),
        // Without a test that ran there is no results file.
        (Ok(listed), Err(_)) if report.stress.tests.is_empty() => (listed, &[][..]),
        (Err(e), _) => return Some(format!("macOS: which tests were left out is not known: {e}")),
        (_, Err(e)) => return Some(format!("macOS: which tests were left out is not known: {e}")),
    };
    let left: Vec<String> = listed
        .taken()
        .map(|(b, t)| format!("{b} {t}"))
        .filter(|name| !ran.contains(name))
        .collect();
    let why = "tests of modules that delete or end something, or whose file isn't known or not read yet, don't run on the user's own Mac. Linux and Windows run them; \
               on macOS the landing's and the nightly's own jobs run some of them in folders apart";
    match left.len() {
        0 => None,
        n if ran.is_empty() => Some(format!(
            "macOS: not measured: started no test, all {n} that the filter takes were left out: {why}: {}",
            some(&left)
        )),
        n => Some(format!("macOS: {n} left out: {why}: {}", some(&left))),
    }
}

/// The answer for a run on macOS that would start none of its tests, all of them in `left`.
fn none_for_the_mac(left: &[String]) -> paddock_cli::CliError {
    let why = format!(
        "not measured: {} left out on the user's Mac, so no run was started: {}. Tests of modules that delete or end something don't run there.",
        match left.len() {
            1 => "1 test".into(),
            n => format!("{n} tests"),
        },
        some(left)
    );
    paddock_cli::CliError::new(Exit::NotMeasured, why).with_hint(
        "Run them with --os linux and --os windows. On macOS the landing's and the nightly's own jobs run some of them in folders apart.",
    )
}

/// `ci run-test`: one run ([`run_one`]) with its report, or with `--new` the runs of the branch's own tests.
pub fn command(a: &RunTestArgs) -> Result<paddock_cli::Report, paddock_cli::CliError> {
    if a.new {
        return new::command(a);
    }
    if a.clippy {
        let (req, tool, report) = start(a, watch::clippy_of, |r| &r.verdict)?;
        let line = last_line(a, &req, (report.run, &report.head), (&report.verdict, None))?;
        let mut data = report.data(&req, &tool);
        data["to_copy"] = json!(line);
        return Ok(paddock_cli::Report::new(data, format!("{}\n{line}", report.text())).with_exit(report.verdict.exit()));
    }
    let (req, tool, report) = run_one(a)?;
    let own = own_tool_hint(&tool, &req.git_ref, &report);
    let mut text = req.only_built().map(|only| format!("{only}\n")).unwrap_or_default() + &report.text();
    let root = a.root.clone().or_else(super::root_here);
    let beside: Vec<String> = kept_off(req.os, &report)
        .into_iter()
        .chain(root.map(|root| new::beside(&crate::git::Git::new(&root), &req, &report.built)))
        .collect();
    for line in beside.iter().filter(|l| !l.is_empty()) {
        text.push_str(&format!("\n{line}"));
    }
    if let Some(own) = &own {
        text.push_str(&format!("\nnext: {own}"));
    }
    let mut data = report.data();
    data["next"] = json!(own);
    data["beside"] = json!(beside);
    data["request"] = json!({
        "os": req.os.input(), "workspace": req.workspace, "packages": req.named(), "filter": req.filter, "stress": req.stress,
        "rehearsal": req.rehearsal, "ref": req.git_ref, "tool": tool.to_string(),
    });
    let line = last_line(a, &req, (report.run, &report.head), (&report.verdict, Some(report.counted())))?;
    data["to_copy"] = json!(line);
    Ok(paddock_cli::Report::new(data, format!("{text}\n{line}")).with_exit(report.verdict.exit()))
}

/// The line to copy about the run that `a` asked for ([`super::last_line`]); `counted` is how many tests ended how.
fn last_line(
    a: &RunTestArgs,
    req: &Request,
    (run, head): (u64, &str),
    (verdict, counted): (&Verdict, Option<String>),
) -> Result<String, paddock_cli::CliError> {
    let token = super::token()?;
    let root = a.root.clone().or_else(super::root_here);
    let git = root.as_deref().map(crate::git::Git::new);
    let end = match verdict {
        Verdict::Green => "green".to_string(),
        Verdict::Red => "red".to_string(),
        Verdict::NotMeasured(why) => format!("not measured: {why}"),
    };
    let end = counted.map_or(end.clone(), |counted| format!("{end} ({counted})"));
    let look = if req.clippy.is_some() { "Clippy" } else { "tests" };
    let what = format!("{look} on {} of {}", req.os.input(), req.workspace);
    let ran = super::last_line::Ran {
        run,
        commit: head,
        branch: &req.git_ref,
        what: &what,
        end: &end,
    };
    let mut http = crate::wait::CurlHttp;
    let mut client = Client::new(&mut http, &a.server, &a.repo, &token);
    Ok(super::last_line::of(&mut client, git.as_ref(), &ran))
}

impl RunReport {
    /// How many tests passed every time, failed at least once, and could not look.
    fn counted(&self) -> String {
        let blind = self.not_measured.tests();
        let (mut passed, mut red) = (0, 0);
        for ((bin, test), runs) in &self.stress.tests {
            if runs.failed() > 0 {
                red += 1;
            } else if runs.passed >= self.asked && !blind.iter().any(|b| is_of(b, bin, test)) {
                passed += 1;
            }
        }
        let blind = match &self.not_measured {
            CouldNotLook::Asked(_) => blind.len().to_string(),
            CouldNotLook::NotAsked | CouldNotLook::Unknown(_) => "not known how many".to_string(),
        };
        format!("{passed} tests passed, {red} red, {blind} could not look")
    }
}

/// [`start`] for tests.
fn run_one(a: &RunTestArgs) -> Result<(Request, Tool, RunReport), paddock_cli::CliError> {
    start(a, watch::tests_of, |r| &r.verdict)
}

/// How often a run that waits for its turn looks: each look asks for the list of runs, and for the jobs of a landing while one goes.
const TURN_INTERVAL: Duration = Duration::from_secs(30);

/// Sends the run to `os` and looks for it by its token. On Linux it takes its turn first, in the queue at `queue_root`: a landing needs that
/// machine too. The Mac and Windows are asked for in the dispatch itself. The place is given back when this returns: the server's list has the
/// run from then on, and a ticket that stays would count it twice.
///
/// # Errors
/// The queue's folder isn't known, or no turn came before the command's end: nothing was sent.
fn send(
    http: &mut dyn crate::http::Http,
    d: &HeldDispatch<'_>,
    (os, queue_root): (Os, &dyn Fn() -> Result<std::path::PathBuf, paddock_cli::CliError>),
    inputs: &[(String, String)],
    clock: &mut dyn crate::wait::Clock,
    mut health: Option<&mut crate::health::Health<'_>>,
    log: &mut dyn std::io::Write,
) -> Result<Result<Sent, String>, paddock_cli::CliError> {
    let _turn = match os {
        Os::Macos | Os::Windows => None,
        Os::Linux => {
            let line = dispatch_queue::Queue::new(dispatch_queue::Line::SingleRuns, queue_root()?);
            let asks = dispatch_queue::Asks {
                http: &mut *http,
                target: &d.target,
                clock: &mut *clock,
                limit: d.until.on_clock(),
                interval: TURN_INTERVAL,
                log: &mut *log,
                health: health.as_deref_mut(),
            };
            Some(dispatch_queue::take_turn(&line, d.git_ref, (WORKFLOW, d.git_ref), asks)?)
        }
    };
    Ok(dispatch_held(http, d, WORKFLOW, inputs, clock, health, log))
}

/// Checks, dispatches through the held dispatch, prints `run <id>`, waits once within `--max` until the job is over and reads it with `follow`.
fn start<R>(a: &RunTestArgs, follow: watch::Follow<R>, verdict: fn(&R) -> &Verdict) -> Result<(Request, Tool, R), paddock_cli::CliError> {
    use paddock_cli::CliError;
    let hint = "Run `./dev ci run-test --help`.";
    let req = parse(a).map_err(|e| CliError::usage(e).with_hint(hint))?;
    // One end for the whole command: the waits, the questions and the search.
    let mut begun = crate::wait::begin(req.max);
    let token = super::token_that_can(crate::process_env::var("GITEA_TOKEN"), "write Actions")?;
    let root = a
        .root
        .clone()
        .or_else(super::root_here)
        .ok_or_else(|| CliError::usage("not inside a repository checkout.").with_hint("Pass --root <checkout>."))?;
    let git = crate::git::Git::new(&root);
    let at = format!("refs/remotes/origin/{}", req.git_ref);
    let tested = git
        .commit_id(&at)
        .map_err(|why| CliError::failure(format!("Whether origin/{} is in this checkout is not known: {why}.", req.git_ref)))?
        .ok_or_else(|| {
            CliError::usage(format!("origin/{} is not in this checkout.", req.git_ref))
                .with_hint("Push the branch, then `git fetch origin`; the run tests the pushed commit.")
        })?;
    let knows_input = check_tree(&|p| git.text_at(&at, p), &req).map_err(|e| CliError::usage(e).with_hint(hint))?;
    clippy::check_packages(&git, &at, &req, req.clippy.as_ref().unwrap_or(&req.packages)).map_err(CliError::usage)?;
    let tool = choose_tool(&req, knows_input, &|| crate::tool_cache::main_hash(&root), &mut |hash| {
        is_published(&mut begun.http, &a.server, &token, req.os, hash)
    })
    .map_err(|e| CliError::failure(format!("not dispatched: {e}.")).with_hint(hint))?;
    let may_run = MayRun::of(req.os, &git, &tested, &req.workspace).map_err(|e| {
        CliError::failure(format!("not dispatched: which tests may run on macOS is not known: {e}."))
            .with_hint("Run `git fetch origin`, then this again.")
    })?;
    let inputs = req.inputs(&tool, &may_run)?;
    // ER-27: one start and one end line, sharing the request as their key.
    let path = if req.rehearsal { " (release rehearsal)" } else { "" };
    let key = format!("{} {} on {} x{}{path}", req.os.input(), req.what(), req.git_ref, req.stress);
    eprintln!("run-test: the job runs with {tool}");
    if let Some(only) = req.only_built() {
        eprintln!("run-test: {only}");
    }
    eprintln!("run-test: start {key} (max {}, {})", crate::wait::fmt_duration(req.max), utc_now());
    let started = std::time::Instant::now();
    let end = |outcome: &str| {
        eprintln!(
            "run-test: end {key}: {outcome} after {} ({})",
            crate::wait::fmt_duration(started.elapsed()),
            utc_now()
        );
    };
    let left = |clock: &crate::wait::SystemClock, what: &str| {
        Some(begun.until.left(clock)).filter(|d| !d.is_zero()).ok_or_else(|| {
            end("not measured");
            CliError::failure(format!("--max {} passed before {what}.", crate::wait::fmt_duration(req.max)))
                .with_hint("Run it again with a longer --max.")
        })
    };
    left(&begun.clock, "the dispatch")?;
    let d = HeldDispatch {
        target: super::dispatch::Target {
            server: &a.server,
            repo: &a.repo,
            token: &token,
        },
        root: &root,
        git_ref: &req.git_ref,
        until: begun.until,
    };
    let mut reach = crate::health::CurlReach;
    let mut health = crate::health::Health::new(crate::health::real_services(&a.server, "run-test", false), &mut reach);
    let sent = send(
        &mut begun.http,
        &d,
        (req.os, &dispatch_queue::queue_root),
        &inputs,
        &mut begun.clock,
        Some(&mut health),
        &mut std::io::stderr(),
    )
    .inspect_err(|_| end("not dispatched"))?;
    let run = match sent {
        Ok(Sent::Yes { run }) => run,
        Ok(Sent::Busy(why)) => {
            end("not dispatched");
            return Err(CliError::failure(format!("not dispatched: {why}.")).with_hint("Run it again later or with a longer --max."));
        }
        Ok(Sent::Refused { why, .. }) => {
            end("not dispatched");
            return Err(CliError::refused(format!("not dispatched: {why}")).with_hint(hint));
        }
        Ok(Sent::Lost(why)) => {
            end("not measured");
            return Err(crate::ci_runs::dispatch::perhaps_sent(&why));
        }
        Err(e) => {
            end("not dispatched");
            eprintln!("::error::run-test: {e}");
            return Err(CliError::failure(e).with_hint("Check GITEA_TOKEN's scope and the network."));
        }
    };
    // The handle first, so a caller that is stopped during the wait still has it (ER-51).
    println!("run {run}");
    left(&begun.clock, "the run was started")?;
    let report = follow(
        &mut begun.http,
        &mut begun.clock,
        begun.until.on_clock(),
        &d.target,
        run,
        &req,
        &mut std::io::stderr(),
    )
    .inspect_err(|_| end("not measured"))?;
    end(match verdict(&report) {
        Verdict::Green => "green",
        Verdict::Red => "red",
        Verdict::NotMeasured(_) => "not measured",
    });
    if let Verdict::NotMeasured(why) = verdict(&report) {
        eprintln!("::error::run-test: run {run} is not measured: {why}. Next: read the job log it names");
    }
    Ok((req, tool, report))
}
