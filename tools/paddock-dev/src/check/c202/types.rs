//! The forms of [`super::BY_TYPE`], which the text of a file can't tell from the same methods of `Option`: `./dev check dropped-errors`.
//!
//! Clippy knows the types. It runs over the shared crates, or over the developer tool ([`Area`]), with a `clippy.toml` of its own that bans the four methods of `Result`, writes its
//! finds as JSON, and [`judge`] judges each of them with the functions of C202: a conversion passes by its name, a comment with a reason
//! excuses its place, and tests and their helpers are not looked at. As `disallowed-methods` in `crates/clippy.toml` the same ban could do
//! none of these three.
//!
//! **It reads what one system builds**, with every feature on: `cfg(windows)` code is seen only by a run on Windows (or with `--windows`), so
//! the job `crate` of ci.yml runs it on each system. Of build scripts it only names the places: C202 reads none.
//! `--force-warn` puts the lint above every `allow` in the code: an exception to another ban of `disallowed_methods` hides nothing here.
//!
//! **When it could not look, it says "not measured"** (exit 7), never "no finds": Clippy failed or was ended, its answer is cut short, a crate that
//! C202 reads is not among those it read, or it no longer finds the four planted places of a small crate of its own ([`CONTROL`]).
//!
//! Without `--target-dir` it has a build folder of its own (`dropped-errors` in the folder that cargo has for that workspace, where the clean-up of that
//! folder reaches it), so that it can run beside another Clippy. After one it can take that one's folder: the crates of others are built there already,
//! and only ours are read again, because of the other `clippy.toml`.

use super::{BY_TYPE, File, Finding, Form, Held, Kind, Perhaps, Site, TOOL, crate_of, held, judge_site, part_of, read, read_crates, root};
use crate::check::Ctx;
use crate::check::config::Config;
use crate::check::inline_waiver::CommentView;
use crate::check::tree::Tree;
use paddock_cli::{CliError, Exit, Report};
use paddock_proc::waiting_lock::{LockWait, NamedLock};
use paddock_proc::{Limits, command as program, run_bounded};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

/// The most that one answer of Clippy may hold; an answer that is cut there lacks its end, and [`said`] refuses it.
const MAX_OUTPUT: usize = 256 << 20;

/// How many of the last lines of a run that failed are shown. A number of its own: a check does not use `crate::ci_tool` (C178, layers.toml).
const TAIL_LINES: usize = 40;

/// The target that `--windows` reads.
const WINDOWS: &str = "x86_64-pc-windows-msvc";

/// The small crate that shows that Clippy still finds what it is asked for: each method on a result, one of them below an `allow`, and
/// then each on an `Option`.
const CONTROL: &str = "pub fn on_a_result(r: Result<u8, String>) -> u8 {
    let a = r.clone().unwrap_or(1);
    let b = r.clone().unwrap_or_default();
    let c = r.clone().is_ok_and(|n| n > 1);
    #[allow(clippy::disallowed_methods)]
    let d = r.map_or(1, |n| n);
    a + b + d + u8::from(c)
}

pub fn on_an_option(r: Option<u8>) -> u8 {
    r.unwrap_or(1) + r.unwrap_or_default() + r.map_or(1, |n| n) + u8::from(r.is_some_and(|n| n > 1))
}
";

/// The lines of [`CONTROL`] that have to be found.
const CONTROL_LINES: [usize; 4] = [2, 3, 4, 6];

/// The workspace that one look covers: Clippy reads one at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Area {
    /// The shared crates, `crates/`.
    Crates,
    /// The GPUI kit, `kit/`.
    Kit,
    /// The developer tool.
    Tool,
}

impl Area {
    /// Its folder, from the root of the repository.
    fn folder(self) -> &'static str {
        match self {
            Area::Crates => "crates",
            Area::Kit => "kit",
            Area::Tool => TOOL,
        }
    }

    fn text(self) -> &'static str {
        match self {
            Area::Crates => "the shared crates",
            Area::Kit => "the kit",
            Area::Tool => "the developer tool",
        }
    }

    fn holds(self, rel: &str) -> bool {
        rel.strip_prefix(self.folder()).is_some_and(|below| below.starts_with('/'))
    }
}

/// A place where Clippy found a method of [`super::BY_TYPE`] called on a result.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Found {
    /// The file, from the root of the repository.
    pub file: String,
    /// The 1-based line and column.
    pub at: (usize, usize),
}

/// What the finds of Clippy are, judged by this check.
#[derive(Debug)]
pub struct ByType {
    /// A finding for each place in product code that is no conversion; one with a reason is marked with it.
    pub findings: Vec<Finding>,
    /// How many finds were conversions or only borrowed.
    pub nothing_lost: usize,
    /// How many finds stand in top modules of the tool that are not held yet ([`super::CONFIG`] counts these modules).
    pub not_held: usize,
    /// How many finds stand in tests or their helpers.
    pub in_tests: usize,
    /// The build scripts with finds, and how many: C202 does not judge them.
    pub in_build_scripts: BTreeMap<String, usize>,
}

/// Judges the finds of Clippy in `area` like the other forms. `built`: the files Clippy read as the root of a crate.
///
/// # Errors
/// The answer would not cover the area: why.
pub fn judge(ctx: &Ctx, area: Area, found: &BTreeSet<Found>, built: &BTreeSet<String>) -> Result<ByType, String> {
    let all = ctx.tree_files();
    let crates = read_crates(ctx, &all.iter().filter(|f| read(f) && area.holds(f)).map(|f| crate_of(f)).collect());
    if let Some(f) = crates.not_read.first() {
        return Err(format!("{}:{}: {}", f.file, f.line, f.message));
    }
    let product: BTreeMap<&str, &File> = crates.product().map(|f| (&*f.rel, f)).collect();
    if product.is_empty() {
        return Err(format!("the tree has no file of {}", area.text()));
    }
    let not_built: Vec<&str> = product.keys().copied().filter(|f| root(f) && !built.contains(*f)).collect();
    if !not_built.is_empty() {
        return Err(format!("Clippy did not read {}", not_built.join(", ")));
    }
    let mut parts: BTreeMap<_, Vec<&File>> = BTreeMap::new();
    for file in product.values() {
        parts.entry(part_of(&file.rel)).or_default().push(file);
    }
    // A shared crate that is not held is a finding of C202 itself, and so is a module whose head could not be read.
    let not_held: BTreeSet<_> = parts
        .iter()
        .filter(|((_, module), files)| module.is_some() && matches!(held(files), Held::No(_)))
        .map(|(part, _)| *part)
        .collect();
    let mut out = ByType {
        findings: Vec::new(),
        nothing_lost: 0,
        not_held: 0,
        in_tests: 0,
        in_build_scripts: BTreeMap::new(),
    };
    for f in found {
        let Some(file) = product.get(&*f.file) else {
            if all.binary_search(&f.file).is_err() {
                return Err(format!("Clippy names a file that the tree does not have: {}", f.file));
            }
            if build_script(&f.file) {
                *out.in_build_scripts.entry(f.file.clone()).or_default() += 1;
            } else {
                out.in_tests += 1;
            }
            continue;
        };
        if file.scanned.tests.iter().any(|[from, to]| (*from..*to).contains(&f.at)) {
            out.in_tests += 1;
            continue;
        }
        let site = match file.scanned.perhaps.iter().find(|p| p.at == f.at) {
            Some(Perhaps { site: None, .. }) => {
                out.nothing_lost += 1;
                continue;
            }
            Some(Perhaps { site: Some(site), .. }) => site.clone(),
            // A macro writes it, or a path calls it by another name than `Result`: the text does not show the method here.
            None => Site {
                line: f.at.0,
                form: Form::NotShown,
                of: None,
            },
        };
        if not_held.contains(&part_of(&f.file)) {
            out.not_held += 1;
            continue;
        }
        out.findings
            .push(judge_site(&f.file, &CommentView::of(&file.text, Kind::Rust), &site));
    }
    Ok(out)
}

/// Whether a file is the build script of a crate.
fn build_script(rel: &str) -> bool {
    rel.ends_with("/build.rs") && !rel.contains("/src/")
}

/// The `clippy.toml` of this run.
fn configuration() -> String {
    let bans: Vec<String> = BY_TYPE
        .iter()
        .map(|(name, _)| format!("    {{ path = \"core::result::Result::{name}\" }},\n"))
        .collect();
    format!("disallowed-methods = [\n{}]\n", bans.concat())
}

/// What one run of Clippy said.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Said {
    /// The files that are the root of a crate it read.
    pub built: BTreeSet<PathBuf>,
    /// Its finds, each file as Clippy names it: from the folder of the workspace, or whole.
    pub found: BTreeSet<(PathBuf, (usize, usize))>,
}

/// Reads the messages of `cargo clippy --message-format=json`.
///
/// # Errors
/// The answer is not whole: a line that is no message, or no message that the build ended well.
pub fn said(text: &str) -> Result<Said, String> {
    let mut out = Said::default();
    let mut ended_well = false;
    for (n, line) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        let message: Value =
            serde_json::from_str(line).map_err(|why| format!("line {} of its answer is no message of cargo: {why}", n + 1))?;
        match message["reason"].as_str() {
            Some("compiler-artifact") => out.built.extend(message["target"]["src_path"].as_str().map(PathBuf::from)),
            Some("build-finished") => ended_well = message["success"] == true,
            Some("compiler-message") if message["message"]["code"]["code"] == "clippy::disallowed_methods" => {
                let place = message["message"]["spans"]
                    .as_array()
                    .and_then(|spans| spans.iter().find(|s| s["is_primary"] == true))
                    .and_then(place_of)
                    .ok_or_else(|| format!("line {} of its answer names no place", n + 1))?;
                out.found.insert(place);
            }
            _ => {}
        }
    }
    if ended_well {
        Ok(out)
    } else {
        Err(format!(
            "its answer does not end with the word that the build ended well (what goes over {MAX_OUTPUT} bytes is cut off)"
        ))
    }
}

/// The file, line and column of a span.
fn place_of(span: &Value) -> Option<(PathBuf, (usize, usize))> {
    let number = |key: &str| span[key].as_u64().and_then(|n| usize::try_from(n).ok());
    Some((
        PathBuf::from(span["file_name"].as_str()?),
        (number("line_start")?, number("column_start")?),
    ))
}

/// The folder of this look inside a build folder: one of its own, because it runs Clippy with other lints than the push check.
pub const FOLDER: &str = "dropped-errors";

/// Runs a command to its end and gives its standard output; else why there is none. The real one is [`start`].
pub type Start<'a> = &'a dyn Fn(Command) -> Result<String, String>;

/// Starts cargo for real.
pub fn start(c: Command) -> Result<String, String> {
    let out = run_bounded(c, Limits::hang_guarded().max_output(MAX_OUTPUT)).map_err(|why| format!("it did not run: {why}"))?;
    if out.success() {
        return Ok(out.stdout().text()?);
    }
    let errors = first_errors(&out.stdout().last_words());
    let text = out.stderr().last_words();
    let end: Vec<&str> = text.lines().rev().take(TAIL_LINES).collect();
    let end: Vec<&str> = end.into_iter().rev().collect();
    Err(format!("it failed ({:?}).\n{errors}{}", out.outcome, end.join("\n")))
}

/// How Clippy is started.
pub struct Clippy<'a> {
    /// What it reads.
    pub area: Area,
    /// The folder of that workspace.
    pub workspace: PathBuf,
    /// The build folder; another Clippy may have used it before, but doesn't at the same time.
    pub target: PathBuf,
    /// Read what Windows builds, from another system (`cargo xwin`).
    pub windows: bool,
    /// What runs cargo.
    pub start: Start<'a>,
}

impl Clippy<'_> {
    /// Runs Clippy over the workspace of `manifest`.
    fn run(&self, manifest: &Path) -> Result<Said, String> {
        let mut c = program("cargo");
        if self.windows {
            c.args(["xwin", "clippy", "--target", WINDOWS]);
        } else {
            c.arg("clippy");
        }
        c.arg("--manifest-path").arg(manifest);
        c.args(["--config", &crate::cargo_target::config_value(&self.target.display().to_string())]);
        c.args([
            "--workspace",
            "--lib",
            "--bins",
            "--all-features",
            "--locked",
            "--message-format=json",
            "--",
        ]);
        // A lint that the code itself denies would end the build before this look has its answer; Clippy's own step is red for that.
        c.args(["--cap-lints", "warn"]);
        c.args(["-A", "clippy::all", "--force-warn", "clippy::disallowed_methods"]);
        // The folder decides which toolchain and which settings of cargo hold.
        c.current_dir(&self.workspace).env("CLIPPY_CONF_DIR", &self.target);
        said(&(self.start)(c)?)
    }

    /// The folder for this look alone.
    fn lock(&self) -> Result<NamedLock, String> {
        std::fs::create_dir_all(&self.target).map_err(|why| format!("{} can't be made: {why}", self.target.display()))?;
        LockWait::new(&self.target.join("look.lock"), "a look for dropped errors")
            .take(&mut |line| eprintln!("dropped-errors: {line}"))
            .map_err(|why| format!("{why}. Or give another `--target-dir`"))
    }

    /// Writes the configuration and [`CONTROL`], and has Clippy find the places planted there.
    fn control(&self) -> Result<(), String> {
        let dir = self.target.join("control");
        for (file, text) in [
            (self.target.join("clippy.toml"), configuration()),
            (
                dir.join("Cargo.toml"),
                "[package]\nname = \"control\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[workspace]\n".into(),
            ),
            (
                dir.join("Cargo.lock"),
                "version = 4\n\n[[package]]\nname = \"control\"\nversion = \"0.0.0\"\n".into(),
            ),
            (dir.join("src/lib.rs"), CONTROL.into()),
        ] {
            write_if_new(&file, &text).map_err(|why| format!("{} can't be written: {why}", file.display()))?;
        }
        let said = self.run(&dir.join("Cargo.toml"))?;
        let lines: Vec<usize> = said.found.iter().map(|(_, (line, _))| *line).collect();
        if lines == CONTROL_LINES {
            Ok(())
        } else {
            Err(format!("of its own planted places in lines {CONTROL_LINES:?} it found {lines:?}"))
        }
    }

    /// The finds over the workspace in the repository at `root`, and the roots of the crates that Clippy read.
    ///
    /// # Errors
    /// Clippy could not look, or its answer is not whole: why.
    pub fn look(&self, root: &Path) -> Result<(BTreeSet<Found>, BTreeSet<String>), String> {
        // Held from the control to the end: another look would write the configuration that this one reads.
        let _held = self.lock()?;
        self.control().map_err(|why| format!("Clippy over the control crate: {why}"))?;
        let said = self
            .run(&self.workspace.join("Cargo.toml"))
            .map_err(|why| format!("Clippy over {}: {why}", self.area.text()))?;
        let below = |file: &Path| -> Option<String> {
            let whole = self.workspace.join(file);
            // A file elsewhere is not one of ours, and `None` says so.
            let rel = whole.strip_prefix(root).ok()?;
            Some(rel.to_str()?.replace('\\', "/"))
        };
        let built = said.built.iter().filter_map(|f| below(f)).collect();
        let found = said.found.iter().map(|(file, at)| Found {
            file: below(file).unwrap_or_else(|| file.display().to_string()),
            at: *at,
        });
        Ok((found.collect(), built))
    }
}

/// Writes `text` unless the file holds it: a newer file makes cargo build again.
fn write_if_new(file: &Path, text: &str) -> std::io::Result<()> {
    // conformance: dropped-error — what can not be read is written anew, and that says why it fails
    if matches!(std::fs::read(file), Ok(held) if held == text.as_bytes()) {
        return Ok(());
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(file, text)
}

/// The errors among the messages of a run that failed.
fn first_errors(text: &str) -> String {
    let of = |line: &str| -> Option<String> {
        // conformance: dropped-error — the run has failed already, and this only looks for its reason
        let message: Value = serde_json::from_str(line).ok()?;
        let message = &message["message"];
        (message["level"] == "error").then(|| message["rendered"].as_str().unwrap_or_default().to_owned())
    };
    text.lines().filter_map(of).take(5).collect()
}

/// The build folder that cargo uses for the workspace: what a machine or a CI job has set, or its default.
fn cargo_folder(workspace: &Path, start: Start<'_>) -> Result<PathBuf, String> {
    let mut c = program("cargo");
    c.args(["metadata", "--no-deps", "--format-version", "1", "--locked"])
        .current_dir(workspace);
    let said = start(c).map_err(|why| format!("`cargo metadata`: {why}"))?;
    let said: Value = serde_json::from_str(&said).map_err(|why| format!("the answer of `cargo metadata` is not JSON: {why}"))?;
    let folder = said["target_directory"]
        .as_str()
        .ok_or("`cargo metadata` names no target_directory")?;
    Ok(PathBuf::from(folder))
}

/// `./dev check dropped-errors`; `start`: what runs cargo.
pub fn command(area: Area, root: Option<PathBuf>, target: Option<PathBuf>, windows: bool, start: Start<'_>) -> Result<Report, CliError> {
    let root = crate::repo_root::repo_root(root.as_deref())?;
    let not_measured = |why: String| {
        CliError::new(Exit::NotMeasured, format!("C202 by type: not measured. {why}")).with_hint(match area {
            Area::Crates => "Repair the cause named above and run `./dev check dropped-errors` again: nobody has looked yet.",
            Area::Kit => "Repair the cause named above and run `./dev check dropped-errors --kit` again: nobody has looked yet.",
            Area::Tool => "Repair the cause named above and run `./dev check dropped-errors --tool` again: nobody has looked yet.",
        })
    };
    // Cargo names files by their real place, and on a CI host the folder of the job is a link.
    let root = paddock_env::winpath::real(&root).map_err(|why| not_measured(format!("{} can't be read: {why}", root.display())))?;
    let workspace = root.join(area.folder());
    let target = match target {
        // Cargo starts in the folder of the workspace, where a relative path would mean another folder.
        Some(dir) => std::path::absolute(&dir).map_err(|why| not_measured(format!("{} is no path: {why}", dir.display())))?,
        None => cargo_folder(&workspace, start).map_err(not_measured)?.join(FOLDER),
    };
    let clippy = Clippy {
        area,
        workspace,
        target,
        windows,
        start,
    };
    let (found, built) = clippy.look(&root).map_err(not_measured)?;
    let tree = Tree::open(&root);
    if !tree.listing_complete() {
        return Err(not_measured(format!(
            "these could not be read: {}",
            tree.unlisted().iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")
        )));
    }
    let config = Config::bare("paddock");
    let ctx = Ctx::new(&tree, Rc::clone(&tree.files()), None, &config, None, crate::check::today_utc());
    let judged = judge(&ctx, area, &found, &built).map_err(not_measured)?;
    let reads = if windows { "windows" } else { std::env::consts::OS };
    Ok(report(area, &judged, reads, found.len(), built.len()))
}

fn report(area: Area, judged: &ByType, reads: &str, found: usize, built: usize) -> Report {
    let (excused, open): (Vec<&Finding>, Vec<&Finding>) = judged.findings.iter().partition(|f| f.inline_waiver.is_some());
    let mut text: Vec<String> = excused
        .iter()
        .map(|f| {
            let why = f.inline_waiver.as_deref().unwrap_or_default();
            format!("waived {} {}:{}  {} ({why})", f.check, f.file, f.line, f.message)
        })
        .collect();
    text.extend(open.iter().map(|f| {
        format!(
            "::error file={},line={}::{} {}:{} {} Fix: {}",
            f.file, f.line, f.check, f.file, f.line, f.message, f.fix
        )
    }));
    text.extend(
        judged
            .in_build_scripts
            .iter()
            .map(|(file, n)| format!("not judged {file}: {n} in a build script")),
    );
    text.push(format!(
        "C202 by type, {}, what {reads} builds: Clippy read {built} files as the root of a crate and found {found} places: {} open, {} with a reason, {} where nothing is lost, {} in modules that are not held yet, {} in tests, {} in build scripts.",
        area.text(),
        open.len(),
        excused.len(),
        judged.nothing_lost,
        judged.not_held,
        judged.in_tests,
        judged.in_build_scripts.values().sum::<usize>()
    ));
    let data = json!({
        "open": open.iter().map(|f| f.json()).collect::<Vec<_>>(),
        "excused": excused.iter().map(|f| f.json()).collect::<Vec<_>>(),
        "found": found, "built": built, "nothingLost": judged.nothing_lost, "notHeld": judged.not_held, "inTests": judged.in_tests,
        "inBuildScripts": judged.in_build_scripts,
    });
    Report::new(data, text.join("\n")).with_exit(if open.is_empty() { Exit::Ok } else { Exit::Findings })
}
