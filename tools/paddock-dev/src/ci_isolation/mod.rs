//! `dev ci isolation`: the CI kit's job isolation on a host runner (ADR 0025 and its 2026-11-10 amendment; Rust tooling
//! plan, package RT-1). `conformance/ci/job-tmpdir.sh` and `ci-home.sh` answer the same before the tool exists.
//!
//! ```text
//! dev ci isolation acquire | release | status | slots | temp
//! dev ci isolation path <kind> [<name>] [--source <dir>] | source-key <dir>
//! dev ci isolation owns <folder> [<kind>] | port <name> | pattern <regex> | sweep-slot [all]
//! dev ci isolation tmpdir setup | remove | sweep
//! ```
//!
//! The contract (its cases: `conformance/test/job-isolation.test.mjs`): a value
//! command (`path`, `temp`, `owns`, `port`, `pattern`, `slots`, `status`) prints exactly its value on standard output; every
//! message goes to standard error; `acquire` appends the same lines to `$GITHUB_ENV`; failures are one `::error::job-isolation:`
//! annotation with the cause and the next step. Exit codes: 0, 1 for a failure (also what a refused `owns` or `pattern` answers),
//! 2 for a usage error.
//!
//! The engine holds no Paddock names. The kept folders and port blocks are read from `kept-folders.txt` and `ports.txt`
//! (`--tables <dir>`, else `PADDOCK_CI_TABLES`, else `conformance/ci` of the repository found from the current folder).
//! `PADDOCK_DEV` is the program run for `ci slot ...` (tests); the default is this binary, so no wrapper or build is involved.
//!
//! Parts: [`table`] (the data files, [`table::glob_of`], the retired-layout rule), [`home`] (the CI home and paths),
//! [`folders`] (the folders of a slot, what is due), [`slotflow`] (acquire, release, status, the sweep), [`pattern`] (process
//! patterns), [`tmpdir`] (the job's temp and socket folders), `unused` (the build files that no job uses any more).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod folders;
pub mod git_copies;
pub mod home;
pub mod pattern;
pub mod remove_named;
pub mod slotflow;
pub mod table;
pub mod tmpdir;
mod unused;
pub mod volume;

use clap::Args;
use paddock_ci_config::settings::{PADDOCK_CI_ASSUME_WINDOWS, PADDOCK_CI_TABLES};
use paddock_cli::note;
use paddock_env::{There, there};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;

/// The command line of `dev ci isolation`.
#[derive(Args)]
pub struct IsolationArgs {
    /// The folder with `kept-folders.txt` and `ports.txt` (default: `PADDOCK_CI_TABLES`, else `conformance/ci` of the repository).
    #[arg(long)]
    pub tables: Option<PathBuf>,
    /// The command (`acquire`, `release`, `status`, `slots`, `path`, `temp`, `owns`, `port`, `pattern`, `sweep-slot`, `tmpdir`)
    /// and its arguments.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub args: Vec<String>,
}

/// Why a command ended without its value: the text for standard error (empty for a silent refusal) and the exit code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stop {
    /// Exit code.
    pub code: i32,
    /// What to print on standard error; empty when the answer is only the exit code.
    pub text: String,
}

impl Stop {
    /// `::error::job-isolation: <msg>`, exit 1 (the script's `die`).
    pub fn die(msg: impl AsRef<str>) -> Stop {
        Stop::die_as("job-isolation", msg)
    }

    /// The same for another tool name (`job-tmpdir`).
    pub fn die_as(who: &str, msg: impl AsRef<str>) -> Stop {
        Stop {
            code: 1,
            text: format!("::error::{who}: {}", msg.as_ref()),
        }
    }

    /// Exit `code` with nothing to say.
    pub fn silent(code: i32) -> Stop {
        Stop { code, text: String::new() }
    }

    /// A line exactly as given, exit `code`.
    pub fn line(code: i32, text: impl Into<String>) -> Stop {
        Stop { code, text: text.into() }
    }
}

/// A result that may end the command.
pub type R<T> = Result<T, Stop>;

/// The process's environment as the command sees it, and where its data lives. Built once; tests build their own.
pub struct Ctx {
    env: HashMap<String, String>,
    /// The folder with the two data files.
    pub tables: PathBuf,
    /// This program (what `PADDOCK_DEV` falls back to, and what a sweep runs under `idle-run`), or why its place is not known.
    pub exe: Result<PathBuf, String>,
    /// Read Git-bash paths (`/c/x`) as drive paths. `cfg!(windows)` by default; a test sets it to exercise them on any OS.
    pub windows: bool,
}

impl Ctx {
    /// A context over explicit values.
    pub fn new(env: HashMap<String, String>, tables: PathBuf, exe: Result<PathBuf, String>) -> Ctx {
        Ctx {
            env,
            tables,
            exe,
            windows: cfg!(windows),
        }
    }

    /// The context of this process: the tables are the folder `flag`, else `PADDOCK_CI_TABLES`, else those of the repository above the current
    /// folder.
    pub fn here(env: HashMap<String, String>, flag: Option<PathBuf>) -> Result<Ctx, Stop> {
        let set = || env.get(PADDOCK_CI_TABLES.name).filter(|t| !t.is_empty()).map(PathBuf::from);
        let tables = match flag.or_else(set) {
            Some(tables) => tables,
            None => tables_above(&std::env::current_dir().map_err(|why| {
                Stop::die(format!(
                    "the current folder is not known ({why}), so its tables are not either. Set {} to the folder with kept-folders.txt and ports.txt.",
                    PADDOCK_CI_TABLES.name
                ))
            })?),
        };
        Ok(Ctx::new(env, tables, crate::tool_cache::self_exe().map_err(|why| why.to_string())))
    }

    /// This program, to start it again.
    pub fn exe(&self) -> R<&std::path::Path> {
        match &self.exe {
            Ok(exe) => Ok(exe),
            Err(why) => Err(Stop::die(format!(
                "where this program lies is not known: {why}. Set PADDOCK_DEV to it."
            ))),
        }
    }

    /// A copy of the environment (for a command that runs as a later step of the job).
    pub fn env_snapshot(&self) -> HashMap<String, String> {
        self.env.clone()
    }

    /// A variable that is set and not empty (the script's `${X:-}` tests).
    pub fn get(&self, key: &str) -> Option<&str> {
        self.env.get(key).map(String::as_str).filter(|v| !v.is_empty())
    }

    /// A variable that must be set and not empty (`${X:?msg}`).
    pub fn need(&self, key: &str, msg: &str) -> R<&str> {
        self.get(key).ok_or_else(|| Stop::die(msg))
    }

    /// `kept-folders.txt`, parsed.
    pub fn kept(&self) -> R<table::Kept> {
        let p = self.tables.join("kept-folders.txt");
        let text = std::fs::read_to_string(&p).map_err(|e| {
            Stop::die(format!(
                "cannot read {}: {e}. Pass --tables <folder with kept-folders.txt and ports.txt>.",
                p.display()
            ))
        })?;
        table::parse_kept(&text).map_err(Stop::die)
    }

    /// A whole number from a variable (digits only: `+5` and `5 ` are not numbers here), or `None` when unset, empty or not one.
    pub fn digits(&self, key: &str) -> Option<u64> {
        self.get(key)
            .filter(|v| v.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|v| v.parse().ok())
    }

    /// `ports.txt`, parsed.
    pub fn ports(&self) -> R<Vec<table::PortBlock>> {
        let p = self.tables.join("ports.txt");
        std::fs::read_to_string(&p).map(|t| table::parse_ports(&t)).map_err(|e| {
            Stop::die(format!(
                "cannot read {}: {e}. Pass --tables <folder with kept-folders.txt and ports.txt>.",
                p.display()
            ))
        })
    }
}

/// Standard output and standard error of the command.
pub struct Sinks<'a> {
    /// Values.
    pub out: &'a mut dyn Write,
    /// Messages.
    pub err: &'a mut dyn Write,
}

impl Sinks<'_> {
    /// A message line on standard error.
    pub fn say(&mut self, text: impl AsRef<str>) {
        note(self.err, text.as_ref());
    }

    /// A value line on standard output.
    pub fn value(&mut self, text: impl AsRef<str>) {
        note(self.out, text.as_ref());
    }
}

const USAGE: &str = "usage: dev ci isolation acquire|release|status|slots|path <kind> [<name>] [--source <dir>]|temp|owns <folder> [<kind>]|source-key <dir>|port <name>|pattern <regex>|sweep-slot [all]|remove-named <name>...|tmpdir setup|remove|sweep";

/// `conformance/ci` of the repository above the folder `cwd`.
fn tables_above(cwd: &std::path::Path) -> PathBuf {
    let mut at = Some(cwd);
    while let Some(d) = at {
        let c = d.join("conformance/ci");
        // One that cannot be looked at is taken too: reading it says why, where the table of a folder above would be another one.
        if !matches!(there(c.join("kept-folders.txt").metadata()), There::No) {
            return c;
        }
        at = d.parent();
    }
    cwd.join("conformance/ci")
}

/// Runs the command line `args` (the part after `ci isolation`) and returns the exit code.
pub fn dispatch(ctx: &Ctx, args: &[String], io: &mut Sinks<'_>) -> i32 {
    match run_command(ctx, args, io) {
        Ok(()) => 0,
        Err(stop) => said(stop, io),
    }
}

/// Says why a command ended early, when there is something to say, and gives its exit code.
pub(crate) fn said(stop: Stop, io: &mut Sinks<'_>) -> i32 {
    if !stop.text.is_empty() {
        io.say(&stop.text);
    }
    stop.code
}

fn run_command(ctx: &Ctx, args: &[String], io: &mut Sinks<'_>) -> R<()> {
    let rest = args.get(1..).unwrap_or(&[]);
    match args.first().map(String::as_str) {
        Some("acquire") => slotflow::acquire(ctx, io),
        Some("release") => slotflow::release(ctx, io),
        Some("status") => slotflow::status(ctx, io),
        Some("slots") => {
            io.value(folders::max_slots(ctx)?.to_string());
            Ok(())
        }
        Some("sweep-slot") => slotflow::sweep_slot(ctx, rest.first().map(String::as_str), io),
        Some("remove-named") => remove_named::command(ctx, rest, io),
        Some("path") => home::cmd_path(ctx, rest, io),
        Some("source-key") => {
            let dir = rest.first().ok_or_else(|| Stop::die("usage: dev ci isolation source-key <dir>"))?;
            io.value(home::source_key(
                std::path::Path::new(&paddock_env::winpath::from_git_bash(dir, home::os_of(ctx.windows))),
                ctx.windows,
            )?);
            Ok(())
        }
        Some("temp") => {
            io.value(home::job_temp(ctx)?);
            Ok(())
        }
        Some("owns") => folders::cmd_owns(ctx, rest),
        Some("port") => pattern::cmd_port(ctx, rest, io),
        Some("pattern") => pattern::cmd_pattern(ctx, rest, io),
        Some("tmpdir") => tmpdir::command(ctx, rest.first().map(String::as_str), io),
        _ => Err(Stop::line(2, USAGE)),
    }
}

/// `dev ci isolation` for the real process: its environment, current folder and standard streams' writers.
pub fn run(a: &IsolationArgs, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let env: HashMap<String, String> = crate::process_env::vars().collect();
    let io = &mut Sinks { out, err };
    let mut ctx = match Ctx::here(env, a.tables.clone()) {
        Ok(ctx) => ctx,
        Err(stop) => return said(stop, io),
    };
    // A test hook for the integration tests: Git-bash path handling on any OS.
    ctx.windows |= ctx.get(PADDOCK_CI_ASSUME_WINDOWS.name) == Some("1");
    dispatch(&ctx, &a.args, io)
}

#[cfg(test)]
mod tests {
    use super::testkit::ctx;

    #[test]
    fn numbers_from_the_environment_are_digits_only() {
        assert_eq!(ctx(&[("N", "5")]).digits("N"), Some(5));
        for bad in ["+5", "-5", "5 ", " 5", "5x", "", "0x5"] {
            assert_eq!(ctx(&[("N", bad)]).digits("N"), None, "{bad:?}");
        }
        assert_eq!(ctx(&[]).digits("N"), None);
    }
}

#[cfg(test)]
pub(crate) mod testkit {
    use super::*;

    /// A context over `env` pairs with the repository's real data files.
    pub fn ctx(pairs: &[(&str, &str)]) -> Ctx {
        let tables = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/ci");
        Ctx::new(
            pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            tables,
            Ok(PathBuf::from("not-there/paddock-dev")),
        )
    }

    /// Runs a command, returns (code, stdout, stderr).
    pub fn go(ctx: &Ctx, args: &[&str]) -> (i32, String, String) {
        let (mut o, mut e) = (Vec::new(), Vec::new());
        let argv: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let code = dispatch(ctx, &argv, &mut Sinks { out: &mut o, err: &mut e });
        (code, String::from_utf8(o).unwrap(), String::from_utf8(e).unwrap())
    }
}
