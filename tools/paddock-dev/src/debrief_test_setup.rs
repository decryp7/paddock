//! `./dev debrief test-setup`: gives this worktree what Debrief's host tests need, the way CI's `rust tests` job does (user decision 245,
//! 2026-12-03). Before it, a developer did three things by hand before `cargo nextest` passed: put the pinned libduckdb where the build
//! finds it, build the plugins binary and point `DEBRIEF_PLUGINS` at it, and build the store worker.
//!
//! What it does, in CI's order (the `libduckdb` step of `.gitea/workflows/debrief.yml`'s `rust-test` job, `scripts/ci/libduckdb-env.sh`,
//! then the workspace build the `Tests (workspace)` step starts):
//!
//! 1. libduckdb: the version `crates/debrief-store-duck/scripts/fetch-libduckdb.sh` pins (its `VERSION=`), fetched by that same script
//!    (pinned SHA-256 per platform, checked before unpacking) into `<build folder>/libduckdb`, unless that folder already holds a verified
//!    copy whose header fits the pinned version ([`header_fits`]). A copy of another version, or
//!    none, is fetched again; nothing is trusted that cannot confirm itself (ER-33).
//! 2. `cargo build -p debrief-store-worker -p debrief-plugins` in `apps/debrief`, through `run` (ER-24), into the
//!    worktree's recorded build folder (`./dev worktree build-dir debrief`, ER-51) handed to cargo as configuration, never as
//!    `CARGO_TARGET_DIR` (sccache). On a busy machine a step waits before it starts, so a build that cannot have anything to do is not
//!    started: after a good build a stamp in the build folder records the library
//!    and packages, dated just before the build started, and the build is skipped only while both binaries exist, the stamp says the same
//!    and no file of the app, `crates/`, the lock or the toolchain pin is newer than the stamp (the same mtime test cargo makes; a file it
//!    cannot read, or no stamp, builds). Anything else goes to cargo.
//! 3. `apps/debrief/.cargo/dev-test.toml` (git-ignored, included by the committed `.cargo/config.toml`; the one writer of Debrief's
//!    machine-local cargo settings since user decision 263, which retired `cargo xtask libduckdb` and its `libduckdb.toml`): `build.target-dir`,
//!    `DUCKDB_LIB_DIR`, `DUCKDB_INCLUDE_DIR` and `DEBRIEF_PLUGINS`, so a plain `cargo nextest run` in `apps/debrief` finds all of it, in any
//!    shell. It is written only when its text changes. `--print` prints the same as `KEY=value` lines and writes nothing.
//!
//! `--lib-only` is step 1 and the config without `DEBRIEF_PLUGINS`: the `libduckdb` entry of docs/prerequisites.toml.
//!
//! Everything is written below the worktree or its recorded build folder; HOME and the primary checkout are never touched (ER-45), and no
//! machine path is in this code (ER-62): the folders come from the worktree and the build-folder tool.

#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::log_text::or_warn;
use crate::look::{done_with, listing};
use clap::Args;
use paddock_cli::{CliError, Report};
use paddock_env::{There, there};
use paddock_run::launch::Own;
use paddock_run::program::Job;
use paddock_run::runner::{Given, RunOpts};
use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// The workspace name of Debrief's build folder (`./dev worktree build-dir debrief`).
pub const WORKSPACE: &str = "debrief";
/// The app's folder below the repository root.
const APP: &str = "apps/debrief";
/// The pin script CI runs (the one source of the version and the checksums).
const FETCH_SCRIPT: &str = "apps/debrief/crates/debrief-store-duck/scripts/fetch-libduckdb.sh";
/// The file this command owns, below the app's `.cargo` folder.
pub const LOCAL_CONFIG: &str = "dev-test.toml";
/// The packages the host tests need built (a workspace test run builds the plugins; the store worker is built by the test that needs it).
const PACKAGES: [&str; 2] = ["debrief-store-worker", "debrief-plugins"];
/// The file in the build folder that says a good build was made (see the module comment).
const STAMP: &str = "debrief-test-setup.stamp";
/// The paths below the repository root whose files the build reads.
const INPUTS: [&str; 4] = ["apps/debrief", "crates", "Cargo.lock", "rust-toolchain.toml"];
/// Most output of the fetch script kept.
const FETCH_OUTPUT: usize = 64 * 1024;

/// Arguments of `dev debrief test-setup`.
#[derive(Args, Debug)]
pub struct TestSetupArgs {
    /// Print the environment the tests need as `KEY=value` lines and write no config file (the libduckdb fetch and the build still run).
    #[arg(long)]
    pub print: bool,
    /// Only the pinned libduckdb and the config that points cargo at it (no build): the `libduckdb` prerequisite of
    /// docs/prerequisites.toml, which `ts-debrief-wire` needs to link.
    #[arg(long, conflicts_with = "print")]
    pub lib_only: bool,
}

/// The two things the setup starts. Behind a trait so the tests run the whole flow with invented data and no network.
pub trait Steps {
    /// Runs the pin script `script` with the cache folder `cache`; its standard output (the `export` lines) or why it failed.
    fn fetch(&self, script: &Path, cache: &Path) -> Result<String, String>;
    /// The newest modification time among the files the build reads (the app, `crates/`, the lock file, the toolchain pin: tracked or
    /// new and not ignored) below `root`; `None` when there is none.
    fn newest_input(&self, root: &Path) -> Result<Option<std::time::SystemTime>, String>;
    /// `cargo build -p <package>...` in `app`, into `target`, with `lib` as `DUCKDB_LIB_DIR` and `DUCKDB_INCLUDE_DIR`.
    fn build(&self, app: &Path, target: &Path, lib: &Path, packages: &[&str]) -> Result<(), String>;
}

/// The folders the setup works in.
#[derive(Debug, Clone)]
pub struct Places {
    /// The worktree root.
    pub worktree: PathBuf,
    /// The worktree's recorded build folder for Debrief (also cargo's target folder).
    pub target: PathBuf,
}

impl Places {
    fn app(&self) -> PathBuf {
        self.worktree.join(APP)
    }
    fn script(&self) -> PathBuf {
        self.worktree.join(FETCH_SCRIPT)
    }
    fn cache(&self) -> PathBuf {
        self.target.join("libduckdb")
    }
    fn config(&self) -> PathBuf {
        self.app().join(".cargo").join(LOCAL_CONFIG)
    }
    fn stamp(&self) -> PathBuf {
        self.target.join(STAMP)
    }
    fn debug_exe(&self, name: &str) -> PathBuf {
        self.target.join("debug").join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
    }
}

/// What a run did, for its report and the tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// The pinned libduckdb version.
    pub version: String,
    /// The folder holding the library and its headers.
    pub lib_dir: PathBuf,
    /// The libduckdb was already there and verified (no fetch).
    pub lib_present: bool,
    /// The plugins binary (`DEBRIEF_PLUGINS`).
    pub plugins: PathBuf,
    /// The store worker binary.
    pub worker: PathBuf,
    /// Cargo ran (the stamp did not show that nothing could have changed).
    pub built: bool,
    /// The config file was written (its text changed).
    pub config_written: bool,
    /// The `KEY=value` pairs the tests need, in order.
    pub env: Vec<(String, String)>,
}

/// `VERSION=` of the pin script: the first such line, with a plain version in it.
pub fn pinned_version(script: &str) -> Result<String, String> {
    script
        .lines()
        .find_map(|l| l.strip_prefix("VERSION="))
        .map(str::trim)
        .filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-'))
        .map(str::to_owned)
        .ok_or_else(|| format!("{FETCH_SCRIPT} has no VERSION= line. Next: restore the pin script from origin/main"))
}

/// `MAJOR.MINOR.PATCH` of the library a header folder holds: `duckdb_v2.h` (`DUCKDB_V2_API_VERSION_*`, DuckDB 2.x, whose `duckdb.h`
/// still names the stable C API's version) else `duckdb.h` (`DUCKDB_API_VERSION_*`).
/// Read as `header_version` in `scripts/ci/libduckdb-env.sh` reads it.
///
/// # Errors
/// Why the version is not known: there is no header, it cannot be read, or it does not name all three parts.
pub fn header_version(dir: &Path) -> Result<String, String> {
    let read = |name: &str| (dir.join(name), std::fs::read_to_string(dir.join(name)));
    let ((file, text), prefix) = match read("duckdb_v2.h") {
        (_, Err(e)) if e.kind() == std::io::ErrorKind::NotFound => (read("duckdb.h"), "DUCKDB_API_VERSION"),
        v2 => (v2, "DUCKDB_V2_API_VERSION"),
    };
    let text = text.map_err(|e| format!("{}: {e}", file.display()))?;
    let part = |name: &str| {
        let key = format!("#define {prefix}_{name} ");
        text.lines()
            .find_map(|l| l.strip_prefix(&key))
            .and_then(|r| r.split_whitespace().next())
            .filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
            .ok_or_else(|| format!("{} has no {prefix}_{name}", file.display()))
    };
    Ok(format!("{}.{}.{}", part("MAJOR")?, part("MINOR")?, part("PATCH")?))
}

/// Whether a library whose header says `header` can be the pinned release: the first two numbers are the same.
///
/// The header names the version of the interface, not of the library: DuckDB 2.0.1 ships a header that says 2.0.0. The exact release is
/// held by the check sum that the pin script compares before it writes `.verified`, and by the version in the folder's name.
pub fn header_fits(header: &str, pinned: &str) -> bool {
    let series = |v: &str| {
        let mut parts = v.splitn(3, '.');
        let first_two = (parts.next()?.to_owned(), parts.next()?.to_owned());
        parts.next().map(|_| first_two)
    };
    series(header).is_some_and(|h| series(pinned) == Some(h))
}

/// The verified libduckdb folder of version `version` already under `cache` (`<cache>/<version>/<asset>/` holding `.verified` and a
/// header that fits it, [`header_fits`]), if there is one. A copy that cannot be looked at is not used, and a warning says why. `fetch-libduckdb.sh` looks at
/// `.verified` alone: it fetches a copy again whose `.verified` can't be seen, and leaves one whose header can't be read.
pub fn present_lib(cache: &Path, version: &str) -> Option<PathBuf> {
    let folder = cache.join(version);
    let entries = match there(listing(&folder)) {
        There::Yes(entries) => entries,
        There::No => return None,
        There::NotKnown(e) => {
            return or_warn(
                Err(e),
                &format!("whether {} holds a copy of libduckdb is not known", folder.display()),
            );
        }
    };
    let verified = |p: &Path| match there(p.join(".verified").metadata()) {
        There::Yes(m) => m.is_file(),
        There::No => false,
        There::NotKnown(e) => or_warn(Err(e), &format!("whether {} was verified is not known", p.display())).unwrap_or(false),
    };
    let mut found: Vec<PathBuf> = entries
        .iter()
        .map(std::fs::DirEntry::path)
        .filter(|p| verified(p))
        .filter(|p| {
            or_warn(header_version(p), "the version of a copy of libduckdb is not known")
                .is_some_and(|header| header_fits(&header, version))
        })
        .collect();
    found.sort();
    found.into_iter().next()
}

/// What the stamp records: the library and the packages the build was made for.
fn stamp_text(lib: &Path) -> String {
    format!("libduckdb {}\npackages {}\n", lib.display(), PACKAGES.join(" "))
}

/// Why the build must run, or `None` when it cannot have anything to do: both binaries exist, the stamp holds `want` and is not older
/// than the newest input. An unknown newest input (nothing readable) builds: a check that cannot see its input is not a pass (ER-33).
pub fn build_reason(
    exes_present: bool,
    stamp: Option<(&str, std::time::SystemTime)>,
    want: &str,
    newest_input: Option<std::time::SystemTime>,
) -> Option<&'static str> {
    if !exes_present {
        return Some("a binary is missing");
    }
    let Some((text, made)) = stamp else {
        return Some("no record of a good build");
    };
    if text != want {
        return Some("the library or the packages changed");
    }
    match newest_input {
        Some(newest) if newest <= made => None,
        Some(_) => Some("a source file is newer than the last good build"),
        None => Some("the build's inputs could not be read"),
    }
}

/// The folder `DUCKDB_LIB_DIR` names in the pin script's output (`export DUCKDB_LIB_DIR='<dir>' ...`).
pub fn exported_lib_dir(output: &str) -> Option<PathBuf> {
    let rest = output.split("DUCKDB_LIB_DIR='").nth(1)?;
    let dir = rest.split('\'').next().filter(|d| !d.is_empty())?;
    Some(PathBuf::from(dir))
}

/// A TOML basic string (the escapes TOML needs; the tests read the result back through the toml parser, ER-42).
fn toml_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The whole of `.cargo/dev-test.toml`: the one writer of Debrief's machine-local cargo settings (user decision 263, 2026-12-04: it
/// replaced `.cargo/libduckdb.toml`, which `cargo xtask libduckdb` wrote). `plugins` is `None` until the plugins binary is built (the
/// `libduckdb` prerequisite's `--lib-only` run), so the library settings and `DEBRIEF_PLUGINS` come from one function. The command owns the
/// file and rewrites it only when this text changes.
pub fn render_config(target: &Path, lib: &Path, plugins: Option<&Path>) -> String {
    let slashes = |p: &Path| p.to_string_lossy().replace('\\', "/");
    let plugins_line = plugins.map_or(String::new(), |p| format!("DEBRIEF_PLUGINS = {}\n", toml_string(&slashes(p))));
    format!(
        "# Written by `./dev debrief test-setup`; run it again to update, delete the file to stop using it. Machine-local: git-ignored,\n\
         # included last by .cargo/config.toml, so its build folder is the one the setup built into. A DUCKDB_LIB_DIR or DEBRIEF_PLUGINS\n\
         # set in the environment takes precedence over these defaults (cargo's [env] never overrides a variable that is set).\n\
         [build]\n\
         target-dir = {}\n\
         \n\
         [env]\n\
         DUCKDB_LIB_DIR = {}\n\
         DUCKDB_INCLUDE_DIR = {}\n\
         {plugins_line}",
        toml_string(&slashes(target)),
        toml_string(&slashes(lib)),
        toml_string(&slashes(lib)),
    )
}

/// Step 1: libduckdb. A verified copy of the pinned version under the build folder, or the pin script's fetch (its SHA-256 check).
/// Returns the pinned version, the folder and whether it was already there.
pub fn libduckdb(places: &Places, steps: &dyn Steps) -> Result<(String, PathBuf, bool), CliError> {
    let script_path = places.script();
    let script = std::fs::read_to_string(&script_path).map_err(|e| {
        CliError::failure(format!("Cannot read {}: {e}.", script_path.display()))
            .with_hint("Run it inside a full worktree (`./dev worktree add`).")
    })?;
    let version = pinned_version(&script).map_err(CliError::failure)?;
    match present_lib(&places.cache(), &version) {
        Some(dir) => Ok((version, dir, true)),
        None => {
            let out = steps.fetch(&script_path, &places.cache()).map_err(|why| {
                CliError::failure(format!("Could not get libduckdb {version}: {why}."))
                    .with_hint(format!("Check the network, then run it again; the pin is in {FETCH_SCRIPT}."))
            })?;
            let dir = exported_lib_dir(&out).ok_or_else(|| {
                CliError::failure(format!(
                    "{FETCH_SCRIPT} printed no DUCKDB_LIB_DIR, so libduckdb {version} cannot be located."
                ))
                .with_hint("Run the script by hand and read its message.")
            })?;
            let got = header_version(&dir);
            if !got.as_ref().is_ok_and(|header| header_fits(header, &version)) {
                return Err(CliError::failure(format!(
                    "The header of the libduckdb in {} says {}, not the pinned {version}: tests would run against another DuckDB than the app ships.",
                    dir.display(),
                    got.unwrap_or_else(|why| format!("no known version ({why})"))
                ))
                .with_hint("Delete that folder and run it again."));
            }
            Ok((version, dir, false))
        }
    }
}

/// Writes `.cargo/dev-test.toml` when its text changed; `true` when it was written.
fn write_config(places: &Places, lib: &Path, plugins: Option<&Path>) -> Result<bool, CliError> {
    let text = render_config(&places.target, lib, plugins);
    let file = places.config();
    if crate::look::text(&file).as_deref() == Some(text.as_str()) {
        return Ok(false);
    }
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|e| CliError::failure(format!("Cannot make {}: {e}.", parent.display())))?;
    }
    std::fs::write(&file, text).map_err(|e| CliError::failure(format!("Cannot write {}: {e}.", file.display())))?;
    Ok(true)
}

/// `--lib-only`: step 1 and the config without `DEBRIEF_PLUGINS`; nothing is built. This is the `libduckdb` prerequisite
/// (docs/prerequisites.toml): what `ts-debrief-wire` needs to link. Returns the version, the folder, whether it was present and whether
/// the config was written.
pub fn lib_only(places: &Places, steps: &dyn Steps) -> Result<(String, PathBuf, bool, bool), CliError> {
    let (version, lib_dir, present) = libduckdb(places, steps)?;
    let written = write_config(places, &lib_dir, None)?;
    Ok((version, lib_dir, present, written))
}

/// Runs the setup in `places` with `steps`.
pub fn setup(places: &Places, steps: &dyn Steps, print_only: bool) -> Result<Outcome, CliError> {
    // 1. libduckdb: a verified copy of the pinned version, or the pin script's fetch (its SHA-256 check).
    let (version, lib_dir, lib_present) = libduckdb(places, steps)?;

    // 2. The store worker and the plugins, into the recorded build folder: cargo's own up-to-date check decides what is rebuilt; a build
    // that cannot have anything to do is not started at all (see the module comment).
    let worker = places.debug_exe("debrief-store-worker");
    let plugins = places.debug_exe("debrief-plugins");
    let want = stamp_text(&lib_dir);
    let read = std::fs::metadata(places.stamp()).and_then(|m| Ok((std::fs::read_to_string(places.stamp())?, m.modified()?)));
    let stamp = match there(read) {
        There::Yes(stamp) => Some(stamp),
        There::No => None,
        There::NotKnown(e) => or_warn(Err(e), "what the last build was made of is not known, so it is built again"),
    };
    let newest = steps.newest_input(&places.worktree);
    let newest = or_warn(newest, "how new the build's inputs are is not known, so it is built again").flatten();
    // A program that cannot be looked at is built again.
    let is_built = |exe: &Path| matches!(there(exe.metadata()), There::Yes(m) if m.is_file());
    let reason = build_reason(
        is_built(&worker) && is_built(&plugins),
        stamp.as_ref().map(|(t, m)| (t.as_str(), *m)),
        &want,
        newest,
    );
    let built = reason.is_some();
    if built {
        let started = std::time::SystemTime::now();
        steps.build(&places.app(), &places.target, &lib_dir, &PACKAGES).map_err(|why| {
            CliError::failure(format!("The Debrief build for the tests failed: {why}.")).with_hint("Read the build output above.")
        })?;
        for exe in [&worker, &plugins] {
            let why = match exe.metadata() {
                Ok(m) if m.is_file() => None,
                Ok(_) => Some("it is not a file".to_string()),
                Err(e) => Some(e.to_string()),
            };
            if let Some(why) = why {
                return Err(CliError::failure(format!(
                    "The build ended well but {} is missing, so the tests cannot find it ({why}).",
                    exe.display()
                ))
                .with_hint("Check that the packages still build these binaries (apps/debrief/crates)."));
            }
        }
        // Dated just before the build started: a file saved while it ran is newer, so the next run builds again.
        let wrote = std::fs::write(places.stamp(), &want).and_then(|()| paddock_env::file_time::set_modified(&places.stamp(), started));
        if let Err(e) = wrote {
            // Not fatal: without a stamp the next run asks cargo again.
            crate::log_text::eline(&format!(
                "::warning::debrief test-setup: cannot record the build ({e}); the next run builds again"
            ));
            done_with(&places.stamp());
        }
    }

    // 3. The environment: a config the app's cargo reads, or the lines.
    let slashes = |p: &Path| p.to_string_lossy().replace('\\', "/");
    let env = vec![
        ("DUCKDB_LIB_DIR".to_owned(), slashes(&lib_dir)),
        ("DUCKDB_INCLUDE_DIR".to_owned(), slashes(&lib_dir)),
        ("DEBRIEF_PLUGINS".to_owned(), slashes(&plugins)),
    ];
    let config_written = if print_only {
        false
    } else {
        write_config(places, &lib_dir, Some(&plugins))?
    };
    Ok(Outcome {
        version,
        lib_dir,
        lib_present,
        plugins,
        worker,
        built,
        config_written,
        env,
    })
}

/// When the newest of `files` below `root` was written. Git still lists a file that was deleted in the folder: that one counts for nothing.
fn newest_of(root: &Path, files: impl IntoIterator<Item = String>) -> Result<Option<std::time::SystemTime>, String> {
    let mut newest: Option<std::time::SystemTime> = None;
    for f in files {
        // per-item: a stat of one file; git has listed them all at once, and a stat has no bulk form
        match there(std::fs::metadata(root.join(&f)).and_then(|m| m.modified())) {
            There::Yes(at) => newest = newest.max(Some(at)),
            There::No => {}
            There::NotKnown(e) => return Err(format!("{f:?} cannot be looked at: {e}")),
        }
    }
    Ok(newest)
}

/// The real steps: the pin script through `sh`, and cargo through `run`.
struct Real {
    root: PathBuf,
    env: HashMap<String, String>,
    /// The program that builds.
    cargo: String,
    /// Set by a Ctrl+C or SIGTERM: the build is ended with everything it started.
    stop: Arc<AtomicBool>,
}

impl Steps for Real {
    fn fetch(&self, script: &Path, cache: &Path) -> Result<String, String> {
        let mut cmd = paddock_proc::command("sh");
        cmd.arg(script).arg(cache);
        let limits = crate::ci_tool::build_limits().max_output(FETCH_OUTPUT);
        let out = paddock_proc::run_bounded(cmd, limits).map_err(|e| format!("cannot run sh: {e}"))?;
        match out.outcome {
            paddock_proc::Outcome::Exited(s) if s.success() => Ok(out.stdout().text()?),
            paddock_proc::Outcome::Exited(s) => Err(format!("the fetch script ended with {s}: {}", out.stderr().last_words().trim())),
            _ => Err(format!("the fetch script {}", out.unfinished().unwrap_or_default())),
        }
    }

    fn newest_input(&self, root: &Path) -> Result<Option<std::time::SystemTime>, String> {
        // One git call lists every tracked or new file (ER-20); the files are then only stat-ed.
        let mut args = vec!["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--"];
        args.extend(INPUTS);
        let files = crate::worktree::git::git_at(root).paths(&args).map_err(|e| e.to_string())?;
        newest_of(root, files)
    }

    fn build(&self, app: &Path, target: &Path, lib: &Path, packages: &[&str]) -> Result<(), String> {
        let mut command: Vec<String> = vec![self.cargo.clone(), "build".into(), "-q".into()];
        for p in packages {
            command.extend(["-p".to_owned(), (*p).to_owned()]);
        }
        command.extend(["--config".into(), crate::cargo_target::config_value(&target.to_string_lossy())]);
        let job = Job {
            name: "debrief-test-setup",
            given: Given {
                argv: paddock_run::safe::Argv::new(command),
                command: Box::new(|words| {
                    let mut cmd = paddock_proc::command(&words[0]);
                    cmd.args(&words[1..]).current_dir(app);
                    cmd.env("DUCKDB_LIB_DIR", lib).env("DUCKDB_INCLUDE_DIR", lib);
                    cmd
                }),
                target: Arc::new(Own),
                started: None,
            },
            opts: RunOpts::default(),
            row: None,
        };
        let around = crate::run_step::around(&self.root, &self.env);
        let over = crate::run_step::run(&self.root, &self.env, &around, job, &self.stop);
        if over.end.exit == 0 {
            Ok(())
        } else {
            Err(format!("`cargo build`: {}", over.why))
        }
    }
}

/// `debrief test-setup`, against the real machine.
pub fn command(a: &TestSetupArgs) -> Result<Report, CliError> {
    let env: HashMap<String, String> = crate::process_env::vars().collect();
    let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("Cannot read the current folder: {e}.")))?;
    let repo = crate::worktree::git::Repo::discover(&cwd)
        .map_err(|e| CliError::failure(format!("{e}")).with_hint("Run it inside your own worktree."))?;
    let (worktree, target) = crate::worktree::build_dir::folder(&repo, WORKSPACE, &|k| env.get(k).cloned())?;
    let places = Places {
        worktree: worktree.clone(),
        target,
    };
    let started = std::time::Instant::now();
    let stop = crate::stop_signals::stop_flag();
    let steps = Real {
        root: worktree,
        env,
        cargo: "cargo".into(),
        stop,
    };
    if a.lib_only {
        let (version, lib_dir, present, written) = lib_only(&places, &steps)?;
        let secs = started.elapsed().as_secs_f64();
        return Ok(Report::new(
            json!({"version": version, "libduckdb": lib_dir.display().to_string(), "libduckdb_present": present, "config_written": written, "seconds": secs}),
            format!(
                "debrief test-setup --lib-only: libduckdb {version} {} ({}); {} {} ({secs:.1} s)",
                if present { "present" } else { "fetched" },
                lib_dir.display(),
                places.config().display(),
                if written { "written" } else { "unchanged" },
            ),
        ));
    }
    let o = setup(&places, &steps, a.print)?;
    let secs = started.elapsed().as_secs_f64();
    let mut text = String::new();
    if a.print {
        for (k, v) in &o.env {
            text.push_str(&format!("{k}={v}\n"));
        }
    } else {
        text.push_str(&format!(
            "debrief test-setup: libduckdb {} {} ({}), store worker and plugins {} in {}; {} {} ({secs:.1} s)",
            o.version,
            if o.lib_present { "present" } else { "fetched" },
            o.lib_dir.display(),
            if o.built { "built" } else { "up to date" },
            places.target.display(),
            places.config().display(),
            if o.config_written { "written" } else { "unchanged" },
        ));
    }
    Ok(Report::new(
        json!({
            "version": o.version,
            "libduckdb": o.lib_dir.display().to_string(),
            "libduckdb_present": o.lib_present,
            "built": o.built,
            "plugins": o.plugins.display().to_string(),
            "store_worker": o.worker.display().to_string(),
            "config_written": o.config_written,
            "seconds": secs,
        }),
        text,
    ))
}

#[cfg(test)]
mod tests;
