//! `dev ci setup-windows-tests prepare|clean`: the machine side of paddock-setup's Windows tests (`crates/paddock-setup/tests/vm/windows.rs`,
//! user decisions 301 and 308), run by `.gitea/workflows/setup-windows-tests.yml` on the Windows runner. The tests are the only ones of the
//! elevated updater's refusals (a hard link, a junction, a wrong key, a downgrade, hostile folders). They make folders under
//! `%ProgramFiles%` and values under HKLM, so they need an administrator, and this command is the one place that decides whether a
//! machine may run them and what they leave behind (ER-14, ER-51).
//!
//! - Every step first asks [`refusal`]: only a Windows job of Gitea Actions (`GITEA_ACTIONS=true`, the runner, a service outside any
//!   login session, ER-60), and only as an administrator. Anything else is `not measured`, exit 6, never a pass (ER-33).
//! - `clean` ends the programs that run from our folders (`paddock_proc::installed::stop_all_here`, found by their image path under the folder), removes
//!   the folders `%ProgramFiles%\PaddockSetupTest-*`, the HKLM Run values `PaddockSetupTest*` and the HKCU Uninstall key `PaddockSetupTest`,
//!   and nothing else. A folder that stays is an error. It is a step with `if: always()`, so it also runs after a failed or cancelled
//!   test step; it is safe to run twice.
//! - `prepare` first does the same sweep (a killed run of an earlier job may have left its folders), then builds the three test programs
//!   (`PADDOCK_SETUP_EXE` with the fixture key, `PADDOCK_SETUP_EXE_E2E` and `..._E2E_NEWER` with a throw-away key made by the
//!   `sign_update` example of paddock-setup), the fake installer and the three signatures, and appends the variables the tests read
//!   to `$GITHUB_ENV`. The stopper is in every build now (`paddock_proc::installed` is in the tree), so `PADDOCK_SETUP_EXE_STOP` is the first program.

use crate::ci_tool::{NETWORK_ENV, Output, ToolCall};
use clap::{Args, ValueEnum};
use paddock_cli::{CliError, Exit, Report};
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The prefix of every folder, registry value and key the tests make.
pub const PREFIX: &str = "PaddockSetupTest";
/// The product, identifier and main binary the test builds bake in (`self_test_names_the_baked_values` reads them).
pub const PRODUCT: &str = "PaddockSetupTest";
const IDENTIFIER: &str = "net.decryptology.paddock-setup-test";
const MAIN: &str = "paddock-setup.exe";
/// The version the test builds report as installed, and the newer one for the downgrade test.
const INSTALLED_VERSION: &str = "0.1.0";
const NEWER_VERSION: &str = "9.9.9";
/// HKLM Run, where `clean-run` tests put values; HKCU Uninstall, where the `guard` test puts its key.
const RUN_KEY: &str = r"HKLM\Software\Microsoft\Windows\CurrentVersion\Run";
const UNINSTALL_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\PaddockSetupTest";
/// The hang detector of one cargo build: one hour, not a speed limit and not measured (the job has no green run yet, ER-12).
const BUILD_TIMEOUT: Duration = Duration::from_secs(60 * 60);
/// How often a folder is removed again while a program (Defender's scan of one that just started) still holds it: bounded, not a fast poll.
const REMOVE_TRIES: u32 = 24;
const REMOVE_EVERY: Duration = Duration::from_millis(500);
/// `whoami /groups` names the token's integrity level: High (an elevated administrator) or System (the service account).
const INTEGRITY_HIGH: &str = "S-1-16-12288";
const INTEGRITY_SYSTEM: &str = "S-1-16-16384";

/// What a run does.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Check the machine, sweep, build and sign the inputs, write the variables to `$GITHUB_ENV`.
    Prepare,
    /// Remove everything the tests make.
    Clean,
}

/// Arguments of `dev ci setup-windows-tests`.
#[derive(Args, Debug)]
pub struct SetupWindowsTestsArgs {
    /// `prepare` or `clean`.
    #[arg(value_enum)]
    pub step: Step,
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    pub root: Option<PathBuf>,
}

/// Why this machine must not run the tests, or `None` when it may: not Windows, not a Gitea Actions job (a developer's PC), not an
/// administrator.
pub fn refusal(os: &str, env: &HashMap<String, String>, elevated: bool) -> Option<String> {
    if os != "windows" {
        return Some("these tests run on Windows only".into());
    }
    if env.get("GITEA_ACTIONS").map(String::as_str) != Some("true") {
        return Some("these tests create folders under Program Files and values under HKLM: they run only in a CI job, never on a developer machine (ER-14)".into());
    }
    if !elevated {
        return Some("the runner account is not an administrator, so the tests cannot make folders under Program Files".into());
    }
    None
}

/// Whether `whoami /groups` shows a token with the High or System integrity level (an elevated administrator, or the service account).
pub fn elevated_from_whoami(groups: &str) -> bool {
    groups.contains(INTEGRITY_HIGH) || groups.contains(INTEGRITY_SYSTEM)
}

/// One of the three test programs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    /// The variable the tests read.
    pub var: &'static str,
    /// The file in the output folder.
    pub file: &'static str,
    /// Built with the throw-away key (else the fixture key).
    pub throwaway_key: bool,
    /// The version the program reports as installed.
    pub version: &'static str,
}

/// The three programs: the plain one, the e2e one and the e2e one that looks newer (the downgrade refusal).
pub const VARIANTS: [Variant; 3] = [
    Variant {
        var: "PADDOCK_SETUP_EXE",
        file: "setup.exe",
        throwaway_key: false,
        version: INSTALLED_VERSION,
    },
    Variant {
        var: "PADDOCK_SETUP_EXE_E2E",
        file: "setup-e2e.exe",
        throwaway_key: true,
        version: INSTALLED_VERSION,
    },
    Variant {
        var: "PADDOCK_SETUP_EXE_E2E_NEWER",
        file: "setup-e2e-newer.exe",
        throwaway_key: true,
        version: NEWER_VERSION,
    },
];

/// The `PADDOCK_SETUP_*` build environment of one test program (`crates/paddock-setup/build.rs` and `src/lib.rs` read them). The key
/// loses any whitespace, as the release staging does.
pub fn build_env(key: &str, version: &str) -> BTreeMap<String, String> {
    [
        ("PADDOCK_SETUP_IDENTIFIER", IDENTIFIER.to_string()),
        ("PADDOCK_SETUP_PRODUCT", PRODUCT.to_string()),
        ("PADDOCK_SETUP_MAIN", MAIN.to_string()),
        ("PADDOCK_SETUP_TEST_VERSION", version.to_string()),
        ("PADDOCK_SETUP_UPDATE_KEY", key.split_whitespace().collect()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

/// The executable of `name` of the `kind` target in cargo's `--message-format=json` output; lines that are not messages are skipped.
pub fn artifact_from(output: &str, name: &str, kind: &str) -> Option<String> {
    output
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|m| m["reason"] == "compiler-artifact" && m["target"]["name"] == name)
        .filter(|m| m["target"]["kind"].as_array().is_some_and(|k| k.iter().any(|k| k == kind)))
        .filter_map(|m| m["executable"].as_str().map(str::to_string))
        .next_back()
}

/// The names under HKLM Run in `reg query` output: each value line is `    <name>    REG_SZ    <data>` (the type is the second word).
pub fn run_value_names(reg_query: &str) -> Vec<String> {
    reg_query
        .lines()
        .filter_map(|l| {
            let l = l.trim_start();
            let at = l.find("    REG_")?;
            (l.starts_with(char::is_alphanumeric) || l.starts_with('_')).then(|| l[..at].trim_end().to_string())
        })
        .collect()
}

/// `$GITHUB_ENV` lines of the variables: `NAME=value`, one per line.
pub fn env_lines(vars: &BTreeMap<String, String>) -> String {
    vars.iter().map(|(k, v)| format!("{k}={v}\n")).collect()
}

/// Whether `dir` is a folder the tests make: `PaddockSetupTest-<pid>-<name>` (case does not matter on Windows).
pub fn is_test_folder(dir: &Path) -> bool {
    dir.file_name().is_some_and(|n| {
        n.to_string_lossy()
            .to_ascii_lowercase()
            .starts_with(&format!("{}-", PREFIX.to_ascii_lowercase()))
    })
}

/// What the steps need from the machine.
pub trait Machine {
    /// Whether the account is an administrator (see [`elevated_from_whoami`]).
    fn elevated(&self) -> bool;
    /// `%ProgramFiles%`.
    fn program_files(&self) -> PathBuf;
    /// The folders directly in `root` (the sweep keeps only [`is_test_folder`] ones).
    fn test_folders(&self, root: &Path) -> Vec<PathBuf>;
    /// Ends the programs that run from `dir`; the cause when one could not be ended.
    fn stop_programs_in(&self, dir: &Path) -> Result<(), String>;
    /// Removes `dir` (bounded retries); whether it is gone.
    fn remove_dir(&self, dir: &Path) -> bool;
    /// The value names under HKLM Run.
    fn run_values(&self) -> Vec<String>;
    /// Deletes one HKLM Run value; whether it is gone.
    fn delete_run_value(&self, name: &str) -> bool;
    /// Deletes the HKCU Uninstall key of the guard test when it exists; whether it is gone.
    fn delete_uninstall_key(&self) -> bool;
    /// `cargo <args>` in `crates` with extra environment; the output (stdout and stderr) of the build, or the cause.
    fn cargo(&self, args: &[&str], env: &BTreeMap<String, String>) -> Result<String, String>;
    /// Runs a built program with arguments.
    fn run_program(&self, exe: &Path, args: &[String]) -> Result<(), String>;
    /// Copies a file.
    fn copy(&self, from: &Path, to: &Path) -> Result<(), String>;
    /// Reads a text file.
    fn read(&self, path: &Path) -> Result<String, String>;
    /// Makes a folder.
    fn make_dir(&self, dir: &Path) -> Result<(), String>;
}

/// What a sweep found and did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Swept {
    /// Folders removed.
    pub folders: Vec<PathBuf>,
    /// Folders still there.
    pub left: Vec<PathBuf>,
    /// Run values removed.
    pub values: Vec<String>,
    /// Run values still there.
    pub values_left: Vec<String>,
    /// Whether the uninstall key is gone (or was never there).
    pub key_gone: bool,
    /// Programs that could not be ended, with the cause.
    pub not_ended: Vec<String>,
}

impl Swept {
    /// Whether everything of ours is gone.
    pub fn clean(&self) -> bool {
        self.left.is_empty() && self.values_left.is_empty() && self.key_gone
    }
}

/// Removes what the tests make, and only that: programs under our folders, the folders, the Run values and the Uninstall key by our names.
pub fn sweep(machine: &dyn Machine) -> Swept {
    let mut out = Swept::default();
    // per-item: each folder is a separate test's own; the programs inside it are ended before it is removed.
    for dir in machine
        .test_folders(&machine.program_files())
        .into_iter()
        .filter(|d| is_test_folder(d))
    {
        if let Err(why) = machine.stop_programs_in(&dir) {
            out.not_ended.push(format!("{}: {why}", dir.display()));
        }
        if machine.remove_dir(&dir) {
            out.folders.push(dir);
        } else {
            out.left.push(dir);
        }
    }
    // per-item: a registry value is one `reg delete`; at most a few are ever left.
    for name in machine.run_values().into_iter().filter(|n| n.starts_with(PREFIX)) {
        if machine.delete_run_value(&name) {
            out.values.push(name);
        } else {
            out.values_left.push(name);
        }
    }
    out.key_gone = machine.delete_uninstall_key();
    out
}

/// The sweep's lines: what was removed, and one `::error::` per thing left.
fn report_sweep(s: &Swept, out: &mut dyn Write) {
    let _ = writeln!(
        out,
        "setup-windows-tests: removed {} folder(s), {} run value(s)",
        s.folders.len(),
        s.values.len()
    );
    for n in &s.not_ended {
        let _ = writeln!(out, "::warning::a program could not be ended ({n}); the folder may stay");
    }
}

fn failure_text(s: &Swept) -> String {
    let mut left: Vec<String> = s.left.iter().map(|d| format!("the folder {}", d.display())).collect();
    left.extend(s.values_left.iter().map(|v| format!("the Run value {v}")));
    if !s.key_gone {
        left.push(format!("the key {UNINSTALL_KEY}"));
    }
    crate::log_text::error_line(
        &format!("{} could not be removed (a program inside it may still run).", left.join(", ")),
        "end that program, or reboot the runner, and run `./dev ci setup-windows-tests clean` again",
    )
}

/// The not-measured result.
fn not_measured(why: &str) -> Report {
    Report::new(
        json!({"outcome": "not measured", "why": why}),
        crate::log_text::error_line(
            &format!("not measured: {why}."),
            "run the tests on the Windows CI runner (.gitea/workflows/setup-windows-tests.yml)",
        ),
    )
    .with_exit(Exit::NotMeasured)
}

/// `clean`: the sweep; a thing left is a failure.
pub fn clean(machine: &dyn Machine, env: &HashMap<String, String>, os: &str, out: &mut dyn Write) -> Report {
    if let Some(why) = refusal(os, env, os == "windows" && machine.elevated()) {
        return not_measured(&why);
    }
    let s = sweep(machine);
    report_sweep(&s, out);
    if s.clean() {
        Report::new(
            json!({"outcome": "clean", "folders": s.folders.len(), "values": s.values.len()}),
            "setup-windows-tests: clean",
        )
    } else {
        Report::new(json!({"outcome": "left behind"}), failure_text(&s)).with_exit(Exit::Failure)
    }
}

/// The variables of a prepared run: the programs, the fake installer and the three signatures, as files under `out`.
fn prepare_inputs(machine: &dyn Machine, root: &Path, out: &Path) -> Result<BTreeMap<String, String>, String> {
    machine.make_dir(out)?;
    let built = |text: &str, name: &str, kind: &str| {
        artifact_from(text, name, kind)
            .map(PathBuf::from)
            .ok_or_else(|| format!("cargo reported no {kind} {name}: read its output above"))
    };
    let json = "--message-format=json-render-diagnostics";
    // The key of the e2e programs: made first, because the programs bake its public half in.
    let example = machine.cargo(
        &["build", "-p", "paddock-setup", "--example", "sign_update", json],
        &BTreeMap::new(),
    )?;
    let sign_update = built(&example, "sign_update", "example")?;
    let keys = out.join("keys");
    machine.run_program(&sign_update, &["make-key".into(), "--dir".into(), keys.display().to_string()])?;
    let fixture_key = machine.read(&root.join("crates/paddock-updater/tests/fixtures/key.pub"))?;
    let throwaway_key = machine.read(&keys.join("update.pub"))?;
    let mut vars = BTreeMap::new();
    // per-item: three builds of one program with three baked-in configurations; one cargo run each, not a loop over data.
    for v in &VARIANTS {
        let key = if v.throwaway_key { &throwaway_key } else { &fixture_key };
        let text = machine.cargo(
            &["build", "-p", "paddock-setup", "--bin", "paddock-setup", json],
            &build_env(key, v.version),
        )?;
        let dest = out.join(v.file);
        machine.copy(&built(&text, "paddock-setup", "bin")?, &dest)?;
        vars.insert(v.var.to_string(), dest.display().to_string());
    }
    vars.insert("PADDOCK_SETUP_EXE_STOP".into(), vars["PADDOCK_SETUP_EXE"].clone());
    let text = machine.cargo(
        &["build", "-p", "paddock-setup", "--example", "fake_installer", json],
        &BTreeMap::new(),
    )?;
    let installer = out.join(format!("{PRODUCT}_{NEWER_VERSION}_x64-setup.exe"));
    machine.copy(&built(&text, "fake_installer", "example")?, &installer)?;
    machine.run_program(
        &sign_update,
        &[
            "sign".into(),
            "--dir".into(),
            keys.display().to_string(),
            "--installer".into(),
            installer.display().to_string(),
            "--product".into(),
            PRODUCT.into(),
        ],
    )?;
    vars.insert("PADDOCK_SETUP_E2E_INSTALLER".into(), installer.display().to_string());
    for (var, file) in [
        ("PADDOCK_SETUP_E2E_SIGNATURE", "signature.txt"),
        ("PADDOCK_SETUP_E2E_SIGNATURE_9_9_8", "signature-9.9.8.txt"),
        ("PADDOCK_SETUP_E2E_SIGNATURE_OTHER", "signature-other.txt"),
    ] {
        vars.insert(var.into(), keys.join(file).display().to_string());
    }
    vars.insert("PADDOCK_SETUP_VM".into(), "1".into());
    Ok(vars)
}

/// `prepare`: refusal, sweep, inputs; the variables go to `$GITHUB_ENV` through `write_env`.
pub fn prepare(
    machine: &dyn Machine,
    env: &HashMap<String, String>,
    os: &str,
    root: &Path,
    out_dir: &Path,
    write_env: &mut dyn FnMut(&str) -> Result<(), String>,
    out: &mut dyn Write,
) -> Report {
    if let Some(why) = refusal(os, env, os == "windows" && machine.elevated()) {
        return not_measured(&why);
    }
    let s = sweep(machine);
    report_sweep(&s, out);
    if !s.clean() {
        return Report::new(json!({"outcome": "left behind"}), failure_text(&s)).with_exit(Exit::Failure);
    }
    match prepare_inputs(machine, root, out_dir).and_then(|vars| {
        write_env(&env_lines(&vars))?;
        Ok(vars)
    }) {
        Ok(vars) => {
            for k in vars.keys() {
                let _ = writeln!(out, "setup-windows-tests: {k} is set");
            }
            Report::new(
                json!({"outcome": "prepared", "variables": vars.keys().collect::<Vec<_>>()}),
                "setup-windows-tests: prepared",
            )
        }
        Err(why) => Report::new(
            json!({"outcome": "failed", "why": why}),
            crate::log_text::error_line(
                &format!("preparing the Windows tests failed: {why}."),
                "read the build output above and fix the first error",
            ),
        )
        .with_exit(Exit::Failure),
    }
}

/// The real machine.
struct Real {
    env: HashMap<String, String>,
    crates: PathBuf,
}

impl Real {
    fn tool(&self, program: &str) -> ToolCall {
        ToolCall::new(program).pass(NETWORK_ENV.iter().copied())
    }

    fn reg(&self, args: &[&str]) -> Option<(bool, String)> {
        self.tool("reg")
            .args(args.iter().copied())
            .timeout(Duration::from_secs(60))
            .run(&self.env, &mut std::io::sink())
            .ok()
            .map(|r| (r.success, r.stdout))
    }
}

impl Machine for Real {
    fn elevated(&self) -> bool {
        self.tool("whoami")
            .args(["/groups"])
            .timeout(Duration::from_secs(60))
            .run(&self.env, &mut std::io::sink())
            .is_ok_and(|r| r.success && elevated_from_whoami(&r.stdout))
    }

    fn program_files(&self) -> PathBuf {
        PathBuf::from(self.env.get("ProgramFiles").cloned().unwrap_or_else(|| r"C:\Program Files".into()))
    }

    fn test_folders(&self, root: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.path())
            .collect()
    }

    #[cfg(windows)]
    fn stop_programs_in(&self, dir: &Path) -> Result<(), String> {
        let images: Vec<String> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.to_ascii_lowercase().ends_with(".exe"))
            .collect();
        let report = paddock_proc::installed::stop_all_here(dir, &images, &paddock_proc::installed::Bounds::default());
        match report.exit_code() {
            0 => Ok(()),
            code => Err(format!("the stopper ended with {code}")),
        }
    }

    #[cfg(not(windows))]
    fn stop_programs_in(&self, _dir: &Path) -> Result<(), String> {
        Ok(())
    }

    fn remove_dir(&self, dir: &Path) -> bool {
        // `rmdir /s /q`, as the tests' own clean-up does: it removes a junction or a link inside without following it.
        for _ in 0..REMOVE_TRIES {
            let _ = self
                .tool("cmd")
                .args(["/c", "rmdir", "/s", "/q"])
                .args([dir.display().to_string()])
                .timeout(Duration::from_secs(60))
                .run(&self.env, &mut std::io::sink());
            if !dir.exists() {
                return true;
            }
            std::thread::sleep(REMOVE_EVERY); // conformance: hang-guard — a scanner may hold a just-started program's folder; 24 tries x 0.5 s bound the wait to 12 s
        }
        !dir.exists()
    }

    fn run_values(&self) -> Vec<String>;
    /// Deletes one HKLM Run value; whether it is gone.
    fn delete_run_value(&self, name: &str) -> bool;
    /// Deletes the HKCU Uninstall key of the guard test when it exists; whether it is gone.
    fn delete_uninstall_key(&self) -> bool;
    /// `cargo <args>` in `crates` with extra environment; the output (stdout and stderr) of the build, or the cause.
    fn cargo(&self, args: &[&str], env: &BTreeMap<String, String>) -> Result<String, String>;
    /// Runs a built program with arguments.
    fn run_program(&self, exe: &Path, args: &[String]) -> Result<(), String>;
    /// Copies a file.
    fn copy(&self, from: &Path, to: &Path) -> Result<(), String>;
    /// Reads a text file.
    fn read(&self, path: &Path) -> Result<String, String>;
    /// Makes a folder.
    fn make_dir(&self, dir: &Path) -> Result<(), String>;
}

/// What a sweep found and did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Swept {
    /// Folders removed.
    pub folders: Vec<PathBuf>,
    /// Folders still there.
    pub left: Vec<PathBuf>,
    /// Run values removed.
    pub values: Vec<String>,
    /// Run values still there.
    pub values_left: Vec<String>,
    /// Whether the uninstall key is gone (or was never there).
    pub key_gone: bool,
    /// Programs that could not be ended, with the cause.
    pub not_ended: Vec<String>,
}

impl Swept {
    /// Whether everything of ours is gone.
    pub fn clean(&self) -> bool {
        self.left.is_empty() && self.values_left.is_empty() && self.key_gone
    }
}

/// Removes what the tests make, and only that: programs under our folders, the folders, the Run values and the Uninstall key by our names.
pub fn sweep(machine: &dyn Machine) -> Swept {
    let mut out = Swept::default();
    // per-item: each folder is a separate test's own; the programs inside it are ended before it is removed.
    for dir in machine
        .test_folders(&machine.program_files())
        .into_iter()
        .filter(|d| is_test_folder(d))
    {
        if let Err(why) = machine.stop_programs_in(&dir) {
            out.not_ended.push(format!("{}: {why}", dir.display()));
        }
        if machine.remove_dir(&dir) {
            out.folders.push(dir);
        } else {
            out.left.push(dir);
        }
    }
    // per-item: a registry value is one `reg delete`; at most a few are ever left.
    for name in machine.run_values().into_iter().filter(|n| n.starts_with(PREFIX)) {
        if machine.delete_run_value(&name) {
            out.values.push(name);
        } else {
            out.values_left.push(name);
        }
    }
    out.key_gone = machine.delete_uninstall_key();
    out
}

/// The sweep's lines: what was removed, and one `::error::` per thing left.
fn report_sweep(s: &Swept, out: &mut dyn Write) {
    let _ = writeln!(
        out,
        "setup-windows-tests: removed {} folder(s), {} run value(s)",
        s.folders.len(),
        s.values.len()
    );
    for n in &s.not_ended {
        let _ = writeln!(out, "::warning::a program could not be ended ({n}); the folder may stay");
    }
}

fn failure_text(s: &Swept) -> String {
    let mut left: Vec<String> = s.left.iter().map(|d| format!("the folder {}", d.display())).collect();
    left.extend(s.values_left.iter().map(|v| format!("the Run value {v}")));
    if !s.key_gone {
        left.push(format!("the key {UNINSTALL_KEY}"));
    }
    crate::log_text::error_line(
        &format!("{} could not be removed (a program inside it may still run).", left.join(", ")),
        "end that program, or reboot the runner, and run `./dev ci setup-windows-tests clean` again",
    )
}

/// The not-measured result.
fn not_measured(why: &str) -> Report {
    Report::new(
        json!({"outcome": "not measured", "why": why}),
        crate::log_text::error_line(
            &format!("not measured: {why}."),
            "run the tests on the Windows CI runner (.gitea/workflows/setup-windows-tests.yml)",
        ),
    )
    .with_exit(Exit::NotMeasured)
}

/// `clean`: the sweep; a thing left is a failure.
pub fn clean(machine: &dyn Machine, env: &HashMap<String, String>, os: &str, out: &mut dyn Write) -> Report {
    if let Some(why) = refusal(os, env, os == "windows" && machine.elevated()) {
        return not_measured(&why);
    }
    let s = sweep(machine);
    report_sweep(&s, out);
    if s.clean() {
        Report::new(
            json!({"outcome": "clean", "folders": s.folders.len(), "values": s.values.len()}),
            "setup-windows-tests: clean",
        )
    } else {
        Report::new(json!({"outcome": "left behind"}), failure_text(&s)).with_exit(Exit::Failure)
    }
}

/// The variables of a prepared run: the programs, the fake installer and the three signatures, as files under `out`.
fn prepare_inputs(machine: &dyn Machine, root: &Path, out: &Path) -> Result<BTreeMap<String, String>, String> {
    machine.make_dir(out)?;
    let built = |text: &str, name: &str, kind: &str| {
        artifact_from(text, name, kind)
            .map(PathBuf::from)
            .ok_or_else(|| format!("cargo reported no {kind} {name}: read its output above"))
    };
    let json = "--message-format=json-render-diagnostics";
    // The key of the e2e programs: made first, because the programs bake its public half in.
    let example = machine.cargo(
        &["build", "-p", "paddock-setup", "--example", "sign_update", json],
        &BTreeMap::new(),
    )?;
    let sign_update = built(&example, "sign_update", "example")?;
    let keys = out.join("keys");
    machine.run_program(&sign_update, &["make-key".into(), "--dir".into(), keys.display().to_string()])?;
    let fixture_key = machine.read(&root.join("crates/paddock-updater/tests/fixtures/key.pub"))?;
    let throwaway_key = machine.read(&keys.join("update.pub"))?;
    let mut vars = BTreeMap::new();
    // per-item: three builds of one program with three baked-in configurations; one cargo run each, not a loop over data.
    for v in &VARIANTS {
        let key = if v.throwaway_key { &throwaway_key } else { &fixture_key };
        let text = machine.cargo(
            &["build", "-p", "paddock-setup", "--bin", "paddock-setup", json],
            &build_env(key, v.version),
        )?;
        let dest = out.join(v.file);
        machine.copy(&built(&text, "paddock-setup", "bin")?, &dest)?;
        vars.insert(v.var.to_string(), dest.display().to_string());
    }
    vars.insert("PADDOCK_SETUP_EXE_STOP".into(), vars["PADDOCK_SETUP_EXE"].clone());
    let text = machine.cargo(
        &["build", "-p", "paddock-setup", "--example", "fake_installer", json],
        &BTreeMap::new(),
    )?;
    let installer = out.join(format!("{PRODUCT}_{NEWER_VERSION}_x64-setup.exe"));
    machine.copy(&built(&text, "fake_installer", "example")?, &installer)?;
    machine.run_program(
        &sign_update,
        &[
            "sign".into(),
            "--dir".into(),
            keys.display().to_string(),
            "--installer".into(),
            installer.display().to_string(),
            "--product".into(),
            PRODUCT.into(),
        ],
    )?;
    vars.insert("PADDOCK_SETUP_E2E_INSTALLER".into(), installer.display().to_string());
    for (var, file) in [
        ("PADDOCK_SETUP_E2E_SIGNATURE", "signature.txt"),
        ("PADDOCK_SETUP_E2E_SIGNATURE_9_9_8", "signature-9.9.8.txt"),
        ("PADDOCK_SETUP_E2E_SIGNATURE_OTHER", "signature-other.txt"),
    ] {
        vars.insert(var.into(), keys.join(file).display().to_string());
    }
    vars.insert("PADDOCK_SETUP_VM".into(), "1".into());
    Ok(vars)
}

/// `prepare`: refusal, sweep, inputs; the variables go to `$GITHUB_ENV` through `write_env`.
pub fn prepare(
    machine: &dyn Machine,
    env: &HashMap<String, String>,
    os: &str,
    root: &Path,
    out_dir: &Path,
    write_env: &mut dyn FnMut(&str) -> Result<(), String>,
    out: &mut dyn Write,
) -> Report {
    if let Some(why) = refusal(os, env, os == "windows" && machine.elevated()) {
        return not_measured(&why);
    }
    let s = sweep(machine);
    report_sweep(&s, out);
    if !s.clean() {
        return Report::new(json!({"outcome": "left behind"}), failure_text(&s)).with_exit(Exit::Failure);
    }
    match prepare_inputs(machine, root, out_dir).and_then(|vars| {
        write_env(&env_lines(&vars))?;
        Ok(vars)
    }) {
        Ok(vars) => {
            for k in vars.keys() {
                let _ = writeln!(out, "setup-windows-tests: {k} is set");
            }
            Report::new(
                json!({"outcome": "prepared", "variables": vars.keys().collect::<Vec<_>>()}),
                "setup-windows-tests: prepared",
            )
        }
        Err(why) => Report::new(
            json!({"outcome": "failed", "why": why}),
            crate::log_text::error_line(
                &format!("preparing the Windows tests failed: {why}."),
                "read the build output above and fix the first error",
            ),
        )
        .with_exit(Exit::Failure),
    }
}

/// The real machine.
struct Real {
    env: HashMap<String, String>,
    crates: PathBuf,
}

impl Real {
    fn tool(&self, program: &str) -> ToolCall {
        ToolCall::new(program).pass(NETWORK_ENV.iter().copied())
    }

    fn reg(&self, args: &[&str]) -> Option<(bool, String)> {
        self.tool("reg")
            .args(args.iter().copied())
            .timeout(Duration::from_secs(60))
            .run(&self.env, &mut std::io::sink())
            .ok()
            .map(|r| (r.success, r.stdout))
    }
}

impl Machine for Real {
    fn elevated(&self) -> bool {
        self.tool("whoami")
            .args(["/groups"])
            .timeout(Duration::from_secs(60))
            .run(&self.env, &mut std::io::sink())
            .is_ok_and(|r| r.success && elevated_from_whoami(&r.stdout))
    }

    fn program_files(&self) -> PathBuf {
        PathBuf::from(self.env.get("ProgramFiles").cloned().unwrap_or_else(|| r"C:\Program Files".into()))
    }

    fn test_folders(&self, root: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.path())
            .collect()
    }

    #[cfg(windows)]
    fn stop_programs_in(&self, dir: &Path) -> Result<(), String> {
        let images: Vec<String> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.to_ascii_lowercase().ends_with(".exe"))
            .collect();
        let report = paddock_proc::installed::stop_all_here(dir, &images, &paddock_proc::installed::Bounds::default());
        match report.exit_code() {
            0 => Ok(()),
            code => Err(format!("the stopper ended with {code}")),
        }
    }

    #[cfg(not(windows))]
    fn stop_programs_in(&self, _dir: &Path) -> Result<(), String> {
        Ok(())
    }

    fn remove_dir(&self, dir: &Path) -> bool {
        for _ in 0..REMOVE_TRIES {
            if std::fs::remove_dir_all(dir).is_ok() || !dir.exists() {
                return true;
            }
            std::thread::sleep(REMOVE_EVERY); // conformance: hang-guard — a scanner may hold a just-started program's folder; 24 tries x 0.5 s bound the wait to 12 s
        }
        !dir.exists()
    }

    fn run_values(&self) -> Vec<String> {
        self.reg(&["query", RUN_KEY])
            .map(|(_, text)| run_value_names(&text))
            .unwrap_or_default()
    }

    fn delete_run_value(&self, name: &str) -> bool {
        self.reg(&["delete", RUN_KEY, "/v", name, "/f"]).is_some_and(|(ok, _)| ok)
    }

    fn delete_uninstall_key(&self) -> bool {
        // `reg query` fails when the key is absent: nothing to delete.
        match self.reg(&["query", UNINSTALL_KEY]) {
            Some((false, _)) => true,
            _ => self.reg(&["delete", UNINSTALL_KEY, "/f"]).is_some_and(|(ok, _)| ok),
        }
    }

    fn cargo(&self, args: &[&str], env: &BTreeMap<String, String>) -> Result<String, String> {
        let temp = self
            .env
            .get("RUNNER_TEMP")
            .or_else(|| self.env.get("TEMP"))
            .cloned()
            .unwrap_or_default();
        let log = PathBuf::from(temp).join(format!("setup-windows-tests-cargo-{}.log", std::process::id()));
        let mut call = self
            .tool("cargo")
            .args(args.iter().copied())
            .pass(crate::child_env::PASS.iter().copied())
            .pass(["RUST*", "CARGO*", "SCCACHE*"])
            .env("CARGO_INCREMENTAL", "0")
            .cwd(&self.crates)
            .timeout(BUILD_TIMEOUT)
            .output(Output::File(log.clone()));
        for (k, v) in env {
            call = call.env(k, v);
        }
        let ran = call.run(&self.env, &mut std::io::sink());
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_file(&log);
        match ran {
            Ok(r) if r.success => Ok(text),
            Ok(r) => Err(format!(
                "cargo {} ended with {}: {}",
                args.join(" "),
                r.how,
                crate::ci_tool::tail(&text, crate::ci_tool::TAIL_LINES)
            )),
            Err(e) => Err(e),
        }
    }

    fn run_program(&self, exe: &Path, args: &[String]) -> Result<(), String> {
        let r = self
            .tool(&exe.display().to_string())
            .args(args.iter().cloned())
            .timeout(Duration::from_secs(120))
            .run(&self.env, &mut std::io::sink())?;
        if r.success {
            Ok(())
        } else {
            Err(format!("{} ended with {}: {}", exe.display(), r.how, r.stderr.trim()))
        }
    }

    fn copy(&self, from: &Path, to: &Path) -> Result<(), String> {
        std::fs::copy(from, to)
            .map(|_| ())
            .map_err(|e| format!("copy {} to {}: {e}", from.display(), to.display()))
    }

    fn read(&self, path: &Path) -> Result<String, String> {
        std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn make_dir(&self, dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))
    }
}

/// `dev ci setup-windows-tests`, against the real machine.
pub fn command(a: &SetupWindowsTestsArgs) -> Result<Report, CliError> {
    let env: HashMap<String, String> = crate::process_env::vars().collect();
    let root = match &a.root {
        Some(r) => r.clone(),
        None => {
            let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("current folder: {e}")))?;
            crate::worktree::git::git_at(&cwd)
                .text(&["rev-parse", "--show-toplevel"])
                .map(|t| PathBuf::from(t.trim()))
                .map_err(|e| CliError::failure(format!("setup-windows-tests: {e}")))?
        }
    };
    let real = Real {
        env: env.clone(),
        crates: root.join("crates"),
    };
    let os = std::env::consts::OS;
    let mut stdout = std::io::stdout();
    Ok(match a.step {
        Step::Clean => clean(&real, &env, os, &mut stdout),
        Step::Prepare => {
            let temp = env.get("RUNNER_TEMP").or_else(|| env.get("TEMP")).cloned().unwrap_or_default();
            let out_dir = PathBuf::from(temp).join(format!("paddock-setup-tests-{}", std::process::id()));
            let github_env = env.get("GITHUB_ENV").cloned();
            let mut write_env = |lines: &str| -> Result<(), String> {
                let file = github_env.as_deref().ok_or("GITHUB_ENV is not set: this step runs in a job")?;
                let mut f = std::fs::OpenOptions::new()
                    .append(true)
                    .create(true)
                    .open(file)
                    .map_err(|e| format!("{file}: {e}"))?;
                f.write_all(lines.as_bytes()).map_err(|e| format!("{file}: {e}"))
            };
            prepare(&real, &env, os, &root, &out_dir, &mut write_env, &mut stdout)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn ci_env() -> HashMap<String, String> {
        [("GITEA_ACTIONS".to_string(), "true".to_string())].into_iter().collect()
    }

    /// A machine in memory: folders, Run values, the Uninstall key, and the calls made.
    struct Fake {
        elevated: bool,
        folders: RefCell<Vec<PathBuf>>,
        stuck: Vec<PathBuf>,
        values: RefCell<Vec<String>>,
        key: RefCell<bool>,
        calls: RefCell<Vec<String>>,
        files: RefCell<HashMap<PathBuf, String>>,
        stop_fails: bool,
    }

    impl Fake {
        fn new(elevated: bool) -> Fake {
            Fake {
                elevated,
                folders: RefCell::new(vec![
                    PathBuf::from("PF/PaddockSetupTest-12-refuse"),
                    PathBuf::from("PF/PaddockSetupTest-12-hold"),
                ]),
                stuck: Vec::new(),
                values: RefCell::new(vec![
                    "PaddockSetupTestMine12".into(),
                    "PaddockSetupTestOther12".into(),
                    "SecurityHealth".into(),
                ]),
                key: RefCell::new(true),
                calls: RefCell::new(Vec::new()),
                files: RefCell::new(HashMap::new()),
                stop_fails: false,
            }
        }
        fn log(&self, s: impl Into<String>) {
            self.calls.borrow_mut().push(s.into());
        }
    }

    impl Machine for Fake {
        fn elevated(&self) -> bool {
            self.log("elevated");
            self.elevated
        }
        fn program_files(&self) -> PathBuf {
            PathBuf::from("PF")
        }
        fn test_folders(&self, _root: &Path) -> Vec<PathBuf> {
            self.folders.borrow().clone()
        }
        fn stop_programs_in(&self, dir: &Path) -> Result<(), String> {
            self.log(format!("stop {}", dir.display()));
            if self.stop_fails {
                Err("the stopper ended with 11".into())
            } else {
                Ok(())
            }
        }
        fn remove_dir(&self, dir: &Path) -> bool {
            self.log(format!("remove {}", dir.display()));
            if self.stuck.iter().any(|s| s == dir) {
                return false;
            }
            self.folders.borrow_mut().retain(|f| f != dir);
            true
        }
        fn run_values(&self) -> Vec<String> {
            self.values.borrow().clone()
        }
        fn delete_run_value(&self, name: &str) -> bool {
            self.log(format!("delete value {name}"));
            self.values.borrow_mut().retain(|v| v != name);
            true
        }
        fn delete_uninstall_key(&self) -> bool {
            self.log("delete uninstall key");
            *self.key.borrow_mut() = false;
            true
        }
        fn cargo(&self, args: &[&str], env: &BTreeMap<String, String>) -> Result<String, String> {
            self.log(format!(
                "cargo {} [{}]",
                args.join(" "),
                env.get("PADDOCK_SETUP_TEST_VERSION").cloned().unwrap_or_default()
            ));
            let (name, kind) = if args.contains(&"sign_update") {
                ("sign_update", "example")
            } else if args.contains(&"fake_installer") {
                ("fake_installer", "example")
            } else {
                ("paddock-setup", "bin")
            };
            Ok(format!(
                "{{\"reason\":\"compiler-artifact\",\"target\":{{\"name\":\"{name}\",\"kind\":[\"{kind}\"]}},\"executable\":\"T/{name}.exe\"}}\n"
            ))
        }
        fn run_program(&self, exe: &Path, args: &[String]) -> Result<(), String> {
            self.log(format!("run {} {}", exe.display(), args.first().cloned().unwrap_or_default()));
            Ok(())
        }
        fn copy(&self, from: &Path, to: &Path) -> Result<(), String> {
            self.log(format!("copy {} {}", from.display(), to.display()));
            Ok(())
        }
        fn read(&self, path: &Path) -> Result<String, String> {
            Ok(self
                .files
                .borrow()
                .get(path)
                .cloned()
                .unwrap_or_else(|| format!("KEY-{}", path.file_name().unwrap().to_string_lossy())))
        }
        fn make_dir(&self, _dir: &Path) -> Result<(), String> {
            Ok(())
        }
    }

    fn run_clean(m: &Fake, env: &HashMap<String, String>, os: &str) -> (Report, String) {
        let mut out = Vec::new();
        let r = clean(m, env, os, &mut out);
        (r, String::from_utf8(out).unwrap())
    }

    #[test]
    fn only_an_elevated_windows_job_of_gitea_actions_may_run_the_tests() {
        assert_eq!(refusal("windows", &ci_env(), true), None);
        assert!(refusal("macos", &ci_env(), true).unwrap().contains("Windows only"));
        assert!(
            refusal("windows", &HashMap::new(), true)
                .unwrap()
                .contains("never on a developer machine")
        );
        assert!(refusal("windows", &ci_env(), false).unwrap().contains("not an administrator"));
    }

    #[test]
    fn the_token_is_elevated_at_the_high_or_system_integrity_level_only() {
        assert!(elevated_from_whoami(
            "Mandatory Label\\High Mandatory Level  Label  S-1-16-12288  Mandatory group"
        ));
        assert!(elevated_from_whoami(
            "Mandatory Label\\System Mandatory Level  Label  S-1-16-16384  Mandatory group"
        ));
        assert!(!elevated_from_whoami(
            "Mandatory Label\\Medium Mandatory Level  Label  S-1-16-8192  Mandatory group\nBUILTIN\\Administrators  Alias  S-1-5-32-544  Group used for deny only"
        ));
        assert!(!elevated_from_whoami(""));
    }

    /// Positive control (ER-33): a machine that is not an administrator is `not measured`, exit 6, and nothing was touched.
    #[test]
    fn a_machine_that_is_not_an_administrator_is_not_measured_exit_6_and_nothing_is_touched() {
        for (os, env, elevated) in [
            ("windows", ci_env(), false),
            ("windows", HashMap::new(), true),
            ("linux", ci_env(), true),
        ] {
            let m = Fake::new(elevated);
            let (r, out) = run_clean(&m, &env, os);
            assert_eq!(r.exit, Exit::NotMeasured, "{os} {env:?} {elevated}");
            assert!(r.text.starts_with("::error::not measured:"), "{}", r.text);
            assert!(out.is_empty());
            assert!(
                m.calls.borrow().iter().all(|c| c == "elevated"),
                "no sweep step ran: {:?}",
                m.calls.borrow()
            );
            assert_eq!(m.folders.borrow().len(), 2);
        }
    }

    #[test]
    fn the_sweep_ends_programs_then_removes_our_folders_values_and_key_and_nothing_else() {
        let m = Fake::new(true);
        m.folders.borrow_mut().push(PathBuf::from("PF/Other app"));
        let (r, out) = run_clean(&m, &ci_env(), "windows");
        assert_eq!(r.exit, Exit::Ok, "{}", r.text);
        assert!(out.contains("removed 2 folder(s), 2 run value(s)"), "{out}");
        // The folders named by the test's prefix are ours; another program's folder and another Run value stay.
        assert_eq!(m.folders.borrow().as_slice(), [PathBuf::from("PF/Other app")]);
        assert_eq!(m.values.borrow().as_slice(), ["SecurityHealth".to_string()]);
        assert!(!*m.key.borrow());
        let calls = m.calls.borrow().clone();
        let stop = calls
            .iter()
            .position(|c| c.starts_with("stop PF/PaddockSetupTest-12-refuse"))
            .unwrap();
        let remove = calls
            .iter()
            .position(|c| c.starts_with("remove PF/PaddockSetupTest-12-refuse"))
            .unwrap();
        assert!(stop < remove, "the programs inside end before the folder goes: {calls:?}");
    }

    #[test]
    fn a_second_sweep_finds_nothing_and_a_folder_that_will_not_go_is_an_error_naming_it() {
        let m = Fake::new(true);
        assert_eq!(run_clean(&m, &ci_env(), "windows").0.exit, Exit::Ok);
        let (again, out) = run_clean(&m, &ci_env(), "windows");
        assert_eq!(again.exit, Exit::Ok);
        assert!(out.contains("removed 0 folder(s), 0 run value(s)"), "{out}");
        let mut stuck = Fake::new(true);
        stuck.stuck = vec![PathBuf::from("PF/PaddockSetupTest-12-hold")];
        stuck.stop_fails = true;
        let (r, out) = run_clean(&stuck, &ci_env(), "windows");
        assert_eq!(r.exit, Exit::Failure);
        assert!(
            r.text.contains("PaddockSetupTest-12-hold") && r.text.contains("Next step:"),
            "{}",
            r.text
        );
        assert!(out.contains("::warning::a program could not be ended"), "{out}");
        assert_eq!(stuck.folders.borrow().len(), 1, "the other folder was still removed");
    }

    #[test]
    fn the_run_values_are_read_from_reg_query_output() {
        let text = "\nHKEY_LOCAL_MACHINE\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\n    SecurityHealth    REG_EXPAND_SZ    C:\\x.exe\n    PaddockSetupTestMine99    REG_SZ    \"C:\\Program Files\\PaddockSetupTest-9-run\\app.exe\" --hidden\n\n";
        assert_eq!(run_value_names(text), ["SecurityHealth", "PaddockSetupTestMine99"]);
    }

    #[test]
    fn the_three_programs_bake_their_key_and_version_and_the_throwaway_key_is_made_first() {
        let m = Fake::new(true);
        let mut written = String::new();
        let mut out = Vec::new();
        let r = prepare(
            &m,
            &ci_env(),
            "windows",
            Path::new("R"),
            Path::new("O"),
            &mut |l| {
                written.push_str(l);
                Ok(())
            },
            &mut out,
        );
        assert_eq!(r.exit, Exit::Ok, "{}", r.text);
        let calls = m.calls.borrow().clone();
        let make = calls.iter().position(|c| c.starts_with("run T/sign_update.exe make-key")).unwrap();
        let first_build = calls.iter().position(|c| c.contains("--bin paddock-setup")).unwrap();
        let sign = calls.iter().position(|c| c.starts_with("run T/sign_update.exe sign")).unwrap();
        assert!(make < first_build && first_build < sign, "{calls:?}");
        assert_eq!(
            calls.iter().filter(|c| c.starts_with("cargo build -p paddock-setup --bin")).count(),
            3
        );
        assert!(
            calls.iter().any(|c| c.ends_with("[9.9.9]")) && calls.iter().filter(|c| c.ends_with("[0.1.0]")).count() == 2,
            "{calls:?}"
        );
        for var in [
            "PADDOCK_SETUP_VM=1",
            "PADDOCK_SETUP_EXE=",
            "PADDOCK_SETUP_EXE_STOP=",
            "PADDOCK_SETUP_EXE_E2E=",
            "PADDOCK_SETUP_EXE_E2E_NEWER=",
            "PADDOCK_SETUP_E2E_INSTALLER=",
            "PADDOCK_SETUP_E2E_SIGNATURE=",
            "PADDOCK_SETUP_E2E_SIGNATURE_9_9_8=",
            "PADDOCK_SETUP_E2E_SIGNATURE_OTHER=",
        ] {
            assert!(written.lines().any(|l| l.starts_with(var)), "{var} in {written}");
        }
    }

    #[test]
    fn prepare_on_a_machine_that_may_not_run_them_builds_nothing() {
        let m = Fake::new(false);
        let mut out = Vec::new();
        let r = prepare(
            &m,
            &ci_env(),
            "windows",
            Path::new("R"),
            Path::new("O"),
            &mut |_| unreachable!("no variables are written"),
            &mut out,
        );
        assert_eq!(r.exit, Exit::NotMeasured);
        assert!(m.calls.borrow().iter().all(|c| c == "elevated"));
    }

    #[test]
    fn a_failed_build_is_one_error_line_and_exit_1_and_no_variables_are_written() {
        struct Broken(Fake);
        impl Machine for Broken {
            fn elevated(&self) -> bool {
                true
            }
            fn program_files(&self) -> PathBuf {
                self.0.program_files()
            }
            fn test_folders(&self, r: &Path) -> Vec<PathBuf> {
                self.0.test_folders(r)
            }
            fn stop_programs_in(&self, d: &Path) -> Result<(), String> {
                self.0.stop_programs_in(d)
            }
            fn remove_dir(&self, d: &Path) -> bool {
                self.0.remove_dir(d)
            }
            fn run_values(&self) -> Vec<String> {
                self.0.run_values()
            }
            fn delete_run_value(&self, n: &str) -> bool {
                self.0.delete_run_value(n)
            }
            fn delete_uninstall_key(&self) -> bool {
                self.0.delete_uninstall_key()
            }
            fn cargo(&self, _: &[&str], _: &BTreeMap<String, String>) -> Result<String, String> {
                Err("cargo build ended with exit 101: error[E0432]".into())
            }
            fn run_program(&self, e: &Path, a: &[String]) -> Result<(), String> {
                self.0.run_program(e, a)
            }
            fn copy(&self, f: &Path, t: &Path) -> Result<(), String> {
                self.0.copy(f, t)
            }
            fn read(&self, p: &Path) -> Result<String, String> {
                self.0.read(p)
            }
            fn make_dir(&self, d: &Path) -> Result<(), String> {
                self.0.make_dir(d)
            }
        }
        let m = Broken(Fake::new(true));
        let mut out = Vec::new();
        let r = prepare(
            &m,
            &ci_env(),
            "windows",
            Path::new("R"),
            Path::new("O"),
            &mut |_| unreachable!(),
            &mut out,
        );
        assert_eq!(r.exit, Exit::Failure);
        assert!(
            r.text
                .starts_with("::error::preparing the Windows tests failed: cargo build ended with exit 101")
                && r.text.contains("Next step:"),
            "{}",
            r.text
        );
    }

    #[test]
    fn the_build_environment_and_the_artifact_reader() {
        let env = build_env(" AB\nCD ", "0.1.0");
        assert_eq!(env["PADDOCK_SETUP_UPDATE_KEY"], "ABCD");
        assert_eq!(env["PADDOCK_SETUP_PRODUCT"], "PaddockSetupTest");
        assert_eq!(env["PADDOCK_SETUP_IDENTIFIER"], "net.decryptology.paddock-setup-test");
        assert_eq!(env["PADDOCK_SETUP_MAIN"], "paddock-setup.exe");
        let out = "text\n{\"reason\":\"compiler-artifact\",\"target\":{\"name\":\"paddock-setup\",\"kind\":[\"lib\"]},\"executable\":null}\n{\"reason\":\"compiler-artifact\",\"target\":{\"name\":\"paddock-setup\",\"kind\":[\"bin\"]},\"executable\":\"C:\\\\t\\\\paddock-setup.exe\"}\n";
        assert_eq!(
            artifact_from(out, "paddock-setup", "bin").as_deref(),
            Some("C:\\t\\paddock-setup.exe")
        );
        assert_eq!(artifact_from(out, "nothing", "bin"), None);
    }
}
