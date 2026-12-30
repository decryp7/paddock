//! `./dev coverage-profiles <folder>`: looks at the raw coverage profiles that the tests of a `cargo llvm-cov ... --no-report` run left,
//! before `cargo llvm-cov report --failure-mode all` merges them (roadmap 1823).
//!
//! Every instrumented program writes its counters into a `*.profraw` file when it ends. A program that somebody ends in that moment
//! leaves a cut or an empty file. One cut file fails the whole merge in its default mode (runs 9011 and 12570), so the report leaves
//! out what it can't read. An empty file fails nothing: it is skipped without a word, in every mode. This command says what both were, so that
//! nothing is left out in silence:
//!
//! - it names each damaged and each empty profile. The name says which program it was: `crates-<process>-<program>_<n>.profraw`, where the
//!   number of the program is the same for each of its starts;
//! - it always prints one line with the counts, also when nothing is wrong, and says how many files it looked at;
//! - more than [`MAX_UNUSABLE`] are "not measured", and so are a folder without profiles, one that can't be read, a folder without one whole
//!   profile and an answer of `llvm-profdata` that this file does not know.
//!
//! Whether a profile is whole is `llvm-profdata`'s to say, the one of the toolchain that wrote it, in one call for all files
//! (4 to 5 s for 7100 files of 2.2 GB on the Linux runner; docs/benchmarks.md). It says nothing about empty files, so those are read from their size.
//!
//! A program that was ended before it began to write leaves no file. Nobody can count those here, and the line says so.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use clap::Args;
use paddock_cli::{CliError, Exit, Report};
use paddock_env::command::no_prompts;
use paddock_proc::{Limits, command as program, run_bounded, run_bounded_with_input};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The most damaged and empty profiles together that a coverage run may leave out. Measured on the Linux runner on 26 December 2026 (runs
/// 12578 and 12581): the whole suite of `crates/` left 1 to 5 of about 7500 (0 to 3 damaged, 0 to 3 empty) while one test ended its
/// children as they wrote, and none after that was repaired. The percentage moved by 0.02 points.
pub const MAX_UNUSABLE: usize = 10;

/// How many files of one kind are named; the count is always complete.
const NAMED: usize = 25;

/// Where a merge writes that nobody wants.
const NOWHERE: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

/// How `llvm-profdata` says that a file is damaged (LLVM's `InstrProf.cpp`, the texts of its error codes). Another reason, such as a
/// profile of another LLVM version, is no damage and is not counted as one: it makes the answer unknown.
const DAMAGE: [&str; 6] = [
    "invalid instrumentation profile data",
    "malformed instrumentation profile data",
    "unrecognized instrumentation profile encoding format",
    "truncated profile data",
    "too much profile data",
    "empty raw profile file",
];

/// The profiles of a folder.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Look {
    /// How many files there are.
    pub files: usize,
    /// The damaged ones, each with what `llvm-profdata` says about it.
    pub damaged: BTreeMap<String, String>,
    /// The ones without a byte.
    pub empty: Vec<String>,
}

/// The names of the damaged files in what `llvm-profdata merge --failure-mode=all` printed about `asked`, with the reasons.
///
/// # Errors
///
/// The first line that is not such a warning about one of the files: what it means for the others is not known.
pub fn read_answer(printed: &str, asked: &[String]) -> Result<BTreeMap<String, String>, String> {
    let one = |line: &str| -> Option<(String, String)> {
        let rest = line.strip_prefix("warning: ")?;
        let name = asked
            .iter()
            .find(|n| rest.strip_prefix(n.as_str()).is_some_and(|r| r.starts_with(": ")))?;
        let why = &rest[name.len() + 2..];
        DAMAGE.iter().any(|d| why.starts_with(d)).then(|| (name.clone(), why.to_string()))
    };
    printed
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| one(l).ok_or_else(|| format!("llvm-profdata said something that is not known here: \"{l}\"")))
        .collect()
}

/// Looks at every `*.profraw` of `folder` (not of the folders below it, as `cargo llvm-cov` does), with this `llvm-profdata`.
///
/// # Errors
///
/// What could not be found out, so that the profiles are not known.
pub fn look(folder: &Path, llvm_profdata: &Path) -> Result<Look, String> {
    let (whole, empty) = files_of(folder)?;
    let files = whole.len() + empty.len();
    let damaged = if whole.is_empty() {
        BTreeMap::new()
    } else {
        ask(folder, llvm_profdata, &whole)?
    };
    Ok(Look { files, damaged, empty })
}

/// The names of the profiles of `folder`: those with content and the empty ones, each sorted.
fn files_of(folder: &Path) -> Result<(Vec<String>, Vec<String>), String> {
    let unread = |e: std::io::Error| format!("the folder {} can't be read: {e}", folder.display());
    let (mut whole, mut empty) = (Vec::new(), Vec::new());
    // per-item: one look at the size of each profile; there is no call that gives the sizes of a whole folder.
    for entry in std::fs::read_dir(folder).map_err(unread)? {
        let entry = entry.map_err(unread)?;
        if entry.path().extension().is_none_or(|e| e != "profraw") {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|n| format!("the name of the profile {} is no text", n.display()))?;
        let size = entry
            .metadata()
            .map_err(|e| format!("the size of the profile {name} can't be read: {e}"))?
            .len();
        if size == 0 { empty.push(name) } else { whole.push(name) }
    }
    whole.sort();
    empty.sort();
    Ok((whole, empty))
}

/// Has `llvm-profdata` merge the files into nothing and reads what it says about them. The names go in by its standard input: 7500 of
/// them are too long for a command line on Windows.
fn ask(folder: &Path, llvm_profdata: &Path, files: &[String]) -> Result<BTreeMap<String, String>, String> {
    let mut cmd = program(llvm_profdata);
    cmd.args(["merge", "-sparse", "--failure-mode=all", "-f", "-", "-o", NOWHERE])
        .current_dir(folder);
    let out = run_bounded_with_input(cmd, (files.join("\n") + "\n").into_bytes(), Limits::hang_guarded())
        .map_err(|e| format!("{} can't be started: {e}", llvm_profdata.display()))?;
    let printed = out.stderr().text().map_err(|e| e.to_string())?;
    if !out.success() {
        return Err(format!("llvm-profdata failed: {}", crate::log_text::describe_output(&out)));
    }
    read_answer(&(printed + &out.stdout().text().map_err(|e| e.to_string())?), files)
}

/// The `llvm-profdata` of the toolchain that compiles in the current folder, where `cargo llvm-cov` finds it too.
fn llvm_profdata() -> Result<PathBuf, String> {
    let mut cmd = program("rustc");
    cmd.args(["--print", "target-libdir"]);
    no_prompts(&mut cmd);
    let out = run_bounded(cmd, Limits::hang_guarded()).map_err(|e| format!("rustc can't be started: {e}"))?;
    let libs = PathBuf::from(out.printed().map_err(|e| e.to_string())?.trim());
    let tool = libs
        .with_file_name("bin")
        .join(format!("llvm-profdata{}", std::env::consts::EXE_SUFFIX));
    match paddock_env::there(tool.metadata()) {
        paddock_env::There::Yes(_) => Ok(tool),
        paddock_env::There::No => Err(format!(
            "{} is not there; it is part of the toolchain's component llvm-tools",
            tool.display()
        )),
        paddock_env::There::NotKnown(e) => Err(format!("{} can't be looked at: {e}", tool.display())),
    }
}

/// What is said about the profiles of `folder`, and whether the coverage can be measured from them.
pub fn judge(folder: &Path, look: &Look) -> (Exit, Vec<String>) {
    let mut lines = Vec::new();
    lines.extend(named("damaged", look.damaged.iter().map(|(name, why)| format!("{name} ({why})"))));
    lines.extend(named("empty", look.empty.iter().cloned()));
    let (damaged, empty) = (look.damaged.len(), look.empty.len());
    let whole = look.files.saturating_sub(damaged + empty);
    lines.push(format!(
        "coverage profiles in {}: looked at {}, of which {damaged} damaged, {empty} empty, {whole} whole. The report leaves out the damaged and empty \
         ones (at most {MAX_UNUSABLE}). A program that was ended before it wrote leaves no file and is not counted.",
        folder.display(),
        look.files
    ));
    let why = if look.files == 0 {
        Some((
            "there is no profile in the folder".to_string(),
            "check the folder, and that the tests ran before with `cargo llvm-cov ... --no-report`",
        ))
    } else if whole == 0 {
        Some((
            "no profile is whole".to_string(),
            "check that llvm-profdata and the programs come from the same toolchain",
        ))
    } else if damaged + empty > MAX_UNUSABLE {
        Some((
            format!("{} profiles can't be read, more than {MAX_UNUSABLE}", damaged + empty),
            "find the test that ends these programs while they write (the last number but one in the name is the same for one program), and start \
             them without a profile, as crates/paddock-proc/src/testchild.rs does",
        ))
    } else {
        None
    };
    let Some((why, next)) = why else {
        return (Exit::Ok, lines);
    };
    lines.push(not_measured(&why, next));
    (Exit::NotMeasured, lines)
}

/// One line for each of the first [`NAMED`] files, and one for the rest.
fn named(kind: &str, files: impl ExactSizeIterator<Item = String>) -> Vec<String> {
    let rest = files.len().saturating_sub(NAMED);
    let mut lines: Vec<String> = files.take(NAMED).map(|f| format!("{kind} coverage profile: {f}")).collect();
    if rest > 0 {
        lines.push(format!("and {rest} more {kind} coverage profiles"));
    }
    lines
}

fn not_measured(why: &str, next: &str) -> String {
    format!("::error::coverage: not measured: {why}. Next step: {next}.")
}

/// Arguments of `coverage-profiles`.
#[derive(Args)]
pub struct CoverageProfilesArgs {
    /// The folder with the `*.profraw` files (`target/llvm-cov-target`).
    pub folder: PathBuf,
}

/// `coverage-profiles`.
pub fn command(a: &CoverageProfilesArgs) -> Result<Report, CliError> {
    Ok(report(&a.folder, llvm_profdata()))
}

/// What `coverage-profiles` answers about `folder` with this `llvm-profdata`, or why there is none.
pub fn report(folder: &Path, llvm_profdata: Result<PathBuf, String>) -> Report {
    match llvm_profdata.and_then(|tool| look(folder, &tool)) {
        Ok(seen) => {
            let (exit, lines) = judge(folder, &seen);
            let data = json!({ "files": seen.files, "damaged": seen.damaged, "empty": seen.empty });
            Report::new(data, lines.join("\n")).with_exit(exit)
        }
        // A report and not an error: `error: ` in front of the line would hide the annotation.
        Err(why) => Report::new(
            json!({ "why": why }),
            not_measured(&why, "repair that and run the coverage step again"),
        )
        .with_exit(Exit::NotMeasured),
    }
}
