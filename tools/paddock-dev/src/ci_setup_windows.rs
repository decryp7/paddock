//! `dev ci setup-windows-tests prepare|clean`: the machine side of paddock-setup's Windows tests (`crates/paddock-setup/tests/vm/windows.rs`,
//! user decisions 301 and 308), run by `.gitea/workflows/setup-windows-tests.yml` on the Windows runner. The tests are the only ones of the
//! elevated updater's refusals (a hard link, a junction, a wrong key, a downgrade, hostile folders). They make folders under
//! `%ProgramFiles%` and values under HKLM, so they need an administrator, and this command is the one place that decides whether a
//! machine may run them and what they leave behind (ER-14, ER-51).
//!
//! - Every step first asks [`refusal`]: only a Windows job of Gitea Actions (`GITEA_ACTIONS=true`, the runner, a service outside any
//!   login session, ER-60) may run them, never a developer's PC. Anything else is `not measured`, exit 6, never a pass (ER-33).
//! - The runner's token is not elevated (a filtered administrator, Medium integrity: run 9884), so no step needs an administrator (user decisions
//!   312 and 313, `docs/plans/setup-vm-tests-unelevated.md`). The tests that need none run now; each step prints [`NOT_MEASURED_ELEVATED`]: what an
//!   elevated machine would prove (G1 to G7 of the plan) is never claimed.
//! - `clean` ends the programs that run from our folders (`paddock_proc::installed::stop_all_here`, found by their image path under the folder), removes
//!   the folders `%ProgramFiles%\PaddockSetupTest-*`, the HKLM Run values `PaddockSetupTest*` and the HKCU Uninstall key `PaddockSetupTest`,
//!   and nothing else. A folder that stays is an error. It is a step with `if: always()`, so it also runs after a failed or cancelled
//!   test step; it is safe to run twice.
//! - `prepare` first does the same sweep (a killed run of an earlier job may have left its folders), then builds the three test programs
//!   (`PADDOCK_SETUP_EXE` with the fixture key, `PADDOCK_SETUP_EXE_E2E` and `..._E2E_NEWER` with a throw-away key made by the
//!   `sign_update` example of paddock-setup), the fake installer and the three signatures, and appends the variables the tests read
//!   to `$GITHUB_ENV`. The stopper is in every build now (`paddock_proc::installed` is in the tree), so `PADDOCK_SETUP_EXE_STOP` is the first program.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::ci_tool::{NETWORK_ENV, Output, ToolCall};
use crate::log_text::{eline, or_warn};
use crate::look::{done_with, listing};
use clap::{Args, ValueEnum};
use paddock_ci_config::settings::declared;
use paddock_cli::{CliError, Exit, Report, note};
use paddock_env::{There, there};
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
/// The private keys the Windows tests make for the registry seam S1 (`HKCU\Software\PaddockSetupTest\...`).
const HIVE_KEY: &str = r"HKCU\Software\PaddockSetupTest";
const UNINSTALL_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\PaddockSetupTest";
/// The first pause before a folder is removed again, while a program (Defender's scan of one that just started) still holds it.
const REMOVE_AGAIN: Duration = Duration::from_millis(500);

/// What a run does.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Check the machine, sweep, build and sign the inputs, write the variables to `$GITHUB_ENV`.
    Prepare,
    /// Remove everything the tests make.
    Clean,
    /// Read the not-measured file the test step wrote (`PADDOCK_NOT_MEASURED_FILE`) and say what was not measured: a warning, never a silent pass.
    Report,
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

/// Why this machine must not run the tests, or `None` when it may: not Windows, or not a Gitea Actions job (a developer's PC).
pub fn refusal(os: &str, env: &HashMap<String, String>) -> Option<String> {
    if os != "windows" {
        return Some("these tests run on Windows only".into());
    }
    if env.get("GITEA_ACTIONS").map(String::as_str) != Some("true") {
        return Some(
            "these tests make folders and registry values: they run only in a CI job, never on a developer machine (ER-14)".into(),
        );
    }
    None
}

/// Printed by every step (ER-33): what only an elevated machine can prove is never claimed by these tests (plan section 5).
pub const NOT_MEASURED_ELEVATED: &str = "::notice::elevated properties not measured: G1 a real wrong owner, G2 real Program Files inheritance, G3 acceptance of the O:BA descriptors, G4 file symlinks, G5 stop-all (any session): not measured without SeDebugPrivilege, G6 the real HKLM views, G7 mutex squatting at the Administrators boundary, G8 the guard's installer account against a second account, G9 an ACE for the elevated administrator's own SID (docs/plans/setup-vm-tests-unelevated.md)";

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

/// The three programs (all built with the cargo feature `test-seams`, S1 of the plan, never a shipped build): the plain one, the e2e one and the e2e one that looks newer (the downgrade refusal).
pub const VARIANTS: [Variant; 3] = [
    Variant {
        var: declared::PADDOCK_SETUP_EXE.name,
        file: "setup.exe",
        throwaway_key: false,
        version: INSTALLED_VERSION,
    },
    Variant {
        var: declared::PADDOCK_SETUP_EXE_E2E.name,
        file: "setup-e2e.exe",
        throwaway_key: true,
        version: INSTALLED_VERSION,
    },
    Variant {
        var: declared::PADDOCK_SETUP_EXE_E2E_NEWER.name,
        file: "setup-e2e-newer.exe",
        throwaway_key: true,
        version: NEWER_VERSION,
    },
];

/// The `PADDOCK_SETUP_*` build environment of one test program (`crates/paddock-setup/build.rs` and `src/lib.rs` read them). The key
/// loses any whitespace, as the release staging does.
pub fn build_env(key: &str, version: &str) -> BTreeMap<String, String> {
    [
        (declared::PADDOCK_SETUP_IDENTIFIER.name, IDENTIFIER.to_string()),
        (declared::PADDOCK_SETUP_PRODUCT.name, PRODUCT.to_string()),
        (declared::PADDOCK_SETUP_MAIN.name, MAIN.to_string()),
        (declared::PADDOCK_SETUP_TEST_VERSION.name, version.to_string()),
        (declared::PADDOCK_SETUP_UPDATE_KEY.name, key.split_whitespace().collect()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

/// The executable of `name` of the `kind` target in cargo's `--message-format=json` output; lines that are not messages are skipped.
pub fn artifact_from(output: &str, name: &str, kind: &str) -> Option<String> {
    output
        .lines()
        // conformance: dropped-error — cargo's own words stand between its messages, and a program that no message names is an error of the caller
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

/// `%SystemRoot%\System32\<program>` (the Windows tool, never a namesake of Git's `usr\bin` earlier on the PATH).
pub fn system32_program(env: &HashMap<String, String>, program: &str) -> String {
    let root = env
        .get("SystemRoot")
        .or_else(|| env.get("windir"))
        .map(String::as_str)
        .unwrap_or(r"C:\Windows");
    format!(r"{}\System32\{program}", root.trim_end_matches(['\\', '/']))
}

/// What the steps need from the machine.
pub trait Machine {
    /// `%ProgramFiles%`.
    fn program_files(&self) -> PathBuf;
    /// The folders directly in `root` (the sweep keeps only [`is_test_folder`] ones).
    fn test_folders(&self, root: &Path) -> Result<Vec<PathBuf>, String>;
    /// Ends the programs that run from `dir`; the cause when one could not be ended.
    fn stop_programs_in(&self, dir: &Path) -> Result<(), String>;
    /// Removes `dir` (bounded retries); whether it is gone.
    fn remove_dir(&self, dir: &Path) -> bool;
    /// The value names under HKLM Run.
    fn run_values(&self) -> Result<Vec<String>, String>;
    /// Deletes one HKLM Run value; whether it is gone, or why that is not known.
    fn delete_run_value(&self, name: &str) -> Result<bool, String>;
    /// Deletes a key of the tests with all below it when it exists; whether it is gone, or why that is not known.
    fn delete_key(&self, key: &str) -> Result<bool, String>;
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

/// Tries `remove` until the folder is `gone`, with pauses that together last as long as anything of ours is waited for: whoever holds the folder
/// may take long. `remove` says whether its program hung; that is not worth another try. The answer is whether the folder is gone.
fn remove_until(gone: impl Fn() -> bool, remove: impl Fn() -> bool, mut sleep: impl FnMut(Duration)) -> bool {
    let mut pauses = paddock_env::patience::pauses(REMOVE_AGAIN);
    loop {
        let hung = remove();
        if gone() {
            return true;
        }
        match pauses.next().filter(|_| !hung) {
            Some(pause) => sleep(pause),
            None => return false,
        }
    }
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
    /// The keys of the tests that are still there.
    pub keys_left: Vec<&'static str>,
    /// What nobody could look at, and why. It may be there or not.
    pub not_known: Vec<String>,
    /// Programs that could not be ended, with the cause.
    pub not_ended: Vec<String>,
}

impl Swept {
    /// Whether everything of ours is gone.
    pub fn clean(&self) -> bool {
        self.not_known.is_empty() && self.nothing_left()
    }

    /// Whether nothing of ours was seen to stay.
    fn nothing_left(&self) -> bool {
        self.left.is_empty() && self.values_left.is_empty() && self.keys_left.is_empty()
    }
}

/// Removes what the tests make, and only that: programs under our folders, the folders, the Run values and the Uninstall key by our names.
pub fn sweep(machine: &dyn Machine) -> Swept {
    let mut out = Swept::default();
    // per-item: each folder is a separate test's own; the programs inside it are ended before it is removed.
    let folders = machine.test_folders(&machine.program_files()).unwrap_or_else(|why| {
        out.not_known.push(format!("which folders of the tests are there ({why})"));
        Vec::new()
    });
    for dir in folders.into_iter().filter(|d| is_test_folder(d)) {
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
    let values = machine.run_values().unwrap_or_else(|why| {
        out.not_known.push(format!("which Run values of the tests are there ({why})"));
        Vec::new()
    });
    for name in values.into_iter().filter(|n| n.starts_with(PREFIX)) {
        match machine.delete_run_value(&name) {
            Ok(true) => out.values.push(name),
            Ok(false) => out.values_left.push(name),
            Err(why) => out.not_known.push(format!("whether the Run value {name} is gone ({why})")),
        }
    }
    for key in [UNINSTALL_KEY, HIVE_KEY] {
        match machine.delete_key(key) {
            Ok(true) => {}
            Ok(false) => out.keys_left.push(key),
            Err(why) => out.not_known.push(format!("whether the key {key} is gone ({why})")),
        }
    }
    out
}

/// The sweep's lines: what was removed, and one `::error::` per thing left.
fn report_sweep(s: &Swept, out: &mut dyn Write) {
    note(
        out,
        &format!(
            "setup-windows-tests: removed {} folder(s), {} run value(s)",
            s.folders.len(),
            s.values.len()
        ),
    );
    note(out, NOT_MEASURED_ELEVATED);
    for n in &s.not_ended {
        note(out, &format!("::warning::a program could not be ended ({n}); the folder may stay"));
    }
}

/// One `::error::` for each kind of thing that is wrong, with the step that helps there.
fn failure_text(s: &Swept) -> String {
    const AGAIN: &str = "and run `./dev ci setup-windows-tests clean` again";
    let mut said = Vec::new();
    if !s.left.is_empty() {
        let folders: Vec<String> = s.left.iter().map(|d| d.display().to_string()).collect();
        said.push(crate::log_text::error_line(
            &format!("could not remove {} (a program inside may still run).", folders.join(", ")),
            &format!("end that program, or restart the runner, {AGAIN}."),
        ));
    }
    let values = s.values_left.iter().map(|v| format!("`reg delete \"{RUN_KEY}\" /v {v} /f`"));
    let left: Vec<String> = values
        .chain(s.keys_left.iter().map(|k| format!("`reg delete \"{k}\" /f`")))
        .collect();
    if !left.is_empty() {
        said.push(crate::log_text::error_line(
            "the tests' entries in the registry could not be deleted.",
            &format!(
                "run {} on the runner, as the account that the runner runs under (HKCU is each account's own), read what it says, {AGAIN}.",
                left.join(" and ")
            ),
        ));
    }
    if !s.not_known.is_empty() {
        said.push(crate::log_text::error_line(
            &format!("not known: {}.", s.not_known.join("; ")),
            &format!("see to it that the runner's account can read that, {AGAIN}."),
        ));
    }
    said.join("\n")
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

/// `clean`: the sweep; a thing left is a failure, and one that nobody could look at is not measured.
pub fn clean(machine: &dyn Machine, env: &HashMap<String, String>, os: &str, out: &mut dyn Write) -> Report {
    if let Some(why) = refusal(os, env) {
        return not_measured(&why);
    }
    match swept(machine, out) {
        Ok(s) => Report::new(
            json!({"outcome": "clean", "folders": s.folders.len(), "values": s.values.len()}),
            "setup-windows-tests: clean",
        ),
        Err(why) => why,
    }
}

/// Sweeps and says what went. `Err` is the answer when not all is gone (a failure), or when that is not known (not measured).
fn swept(machine: &dyn Machine, out: &mut dyn Write) -> Result<Swept, Report> {
    let s = sweep(machine);
    report_sweep(&s, out);
    if s.clean() {
        return Ok(s);
    }
    let (outcome, exit) = if s.nothing_left() {
        ("not known", Exit::NotMeasured)
    } else {
        ("left behind", Exit::Failure)
    };
    Err(Report::new(json!({"outcome": outcome}), failure_text(&s)).with_exit(exit))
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
            &[
                "build",
                "-p",
                "paddock-setup",
                "--features",
                "test-seams",
                "--bin",
                "paddock-setup",
                json,
            ],
            &build_env(key, v.version),
        )?;
        let dest = out.join(v.file);
        machine.copy(&built(&text, "paddock-setup", "bin")?, &dest)?;
        vars.insert(v.var.to_string(), dest.display().to_string());
    }
    vars.insert(
        declared::PADDOCK_SETUP_EXE_STOP.name.into(),
        vars[declared::PADDOCK_SETUP_EXE.name].clone(),
    );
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
    vars.insert(declared::PADDOCK_SETUP_E2E_INSTALLER.name.into(), installer.display().to_string());
    for (var, file) in [
        (declared::PADDOCK_SETUP_E2E_SIGNATURE.name, "signature.txt"),
        (declared::PADDOCK_SETUP_E2E_SIGNATURE_9_9_8.name, "signature-9.9.8.txt"),
        (declared::PADDOCK_SETUP_E2E_SIGNATURE_OTHER.name, "signature-other.txt"),
    ] {
        vars.insert(var.into(), keys.join(file).display().to_string());
    }
    vars.insert(declared::PADDOCK_SETUP_VM.name.into(), "1".into());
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
    if let Some(why) = refusal(os, env) {
        return not_measured(&why);
    }
    if let Err(why) = swept(machine, out) {
        return why;
    }
    match prepare_inputs(machine, root, out_dir).and_then(|vars| {
        write_env(&env_lines(&vars))?;
        Ok(vars)
    }) {
        Ok(vars) => {
            for k in vars.keys() {
                note(out, &format!("setup-windows-tests: {k} is set"));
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

/// The tests whose not-measured records are by design (G4, G5 and G8 of docs/plans/setup-vm-tests-unelevated.md): an unelevated token cannot show them. Any other
/// record, and any line that cannot be read, is a finding of this step (ER-33).
const EXPECTED_NOT_MEASURED: [&str; 3] = [
    "windows::stop_all_ends_a_listed_program_from_the_folder_and_leaves_a_namesake_alone",
    "windows::apply_update_refuses_a_hard_link_a_symlink_a_junction_and_a_file_larger_than_announced",
    "windows::guard_blocks_on_the_installer_accounts_uninstall_key_only",
];

/// What the not-measured file says: the lines to print and the exit. Tests that record by design are a `::warning::` (`not measured: <n> tests (<names>)`, rule 111 and 113 in
/// one place: the reader is `paddock_env::not_measured`) and exit 0; a record of any other test, or an unreadable line, is `not measured` (exit 6): never a pass.
pub fn report_not_measured(read: &paddock_env::not_measured::Read) -> (Exit, Vec<String>) {
    if read.is_clean() {
        return (Exit::Ok, vec!["setup-windows-tests: every test measured what it asked".to_string()]);
    }
    let mut lines = vec![format!("::warning::{}", read.summary())];
    for r in &read.records {
        lines.push(format!(
            "setup-windows-tests: {} {}: {} (next: {})",
            r.package, r.test, r.reason, r.next
        ));
    }
    let unexpected: Vec<&str> = read
        .records
        .iter()
        .map(|r| r.test.as_str())
        .filter(|t| !EXPECTED_NOT_MEASURED.iter().any(|e| t.contains(e)))
        .collect();
    if unexpected.is_empty() && read.unreadable == 0 {
        return (Exit::Ok, lines);
    }
    lines.push(crate::log_text::error_line(
        &format!(
            "not measured beyond what is by design: {} (and {} unreadable line(s)).",
            unexpected.join(", "),
            read.unreadable
        ),
        "read the records above; a test that cannot look must be one of the named G tests, or be fixed",
    ));
    (Exit::NotMeasured, lines)
}

/// `report`: reads the file the test step wrote and prints [`report_not_measured`]; the variable not set, or the file unreadable, is not measured too.
fn report_step(env: &HashMap<String, String>, out: &mut dyn Write) -> Report {
    let var = paddock_env::not_measured::VAR;
    let Some(path) = env.get(var).filter(|p| !p.is_empty()) else {
        return not_measured(&format!(
            "{var} is not set, so the tests could not record what they did not measure"
        ));
    };
    let read = match paddock_env::not_measured::read(Path::new(path)) {
        Ok(r) => r,
        Err(e) => return not_measured(&format!("the not-measured file {path} could not be read ({e})")),
    };
    let (exit, lines) = report_not_measured(&read);
    for l in &lines {
        note(out, l);
    }
    if let Some(summary) = env.get("GITHUB_STEP_SUMMARY").filter(|p| !p.is_empty()) {
        // The job's own summary page: what was not measured, in plain text.
        or_warn(
            paddock_env::append_line(Path::new(summary), lines.join("\n")),
            "setup-windows-tests: the job's summary page does not say what was not measured",
        );
    }
    Report::new(
        json!({"outcome": if exit == Exit::Ok { "reported" } else { "not measured" }, "not_measured": read.names()}),
        lines.last().cloned().unwrap_or_default(),
    )
    .with_exit(exit)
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

    fn reg(&self, args: &[&str]) -> Reg {
        let ran = self
            .tool(&system32_program(&self.env, "reg.exe"))
            .args(args.iter().copied())
            .run(&self.env, &mut std::io::sink())?;
        if ran.gave_up {
            return Err(format!("reg {} {}", args.join(" "), ran.how));
        }
        Ok((ran.success, ran.stdout))
    }
}

/// What reg.exe said: its exit code as yes or no, and its text. `Err`: it did not start, or we ended it before it answered.
type Reg = Result<(bool, Result<String, String>), String>;

/// The names of the Run values. Every Windows has the key, so an exit code that is not 0 says that it could not be read.
fn run_values_of(reg: &dyn Fn(&[&str]) -> Reg) -> Result<Vec<String>, String> {
    let (read, said) = reg(&["query", RUN_KEY])?;
    if !read {
        return Err(format!("reg query {RUN_KEY} ended with an error"));
    }
    said.map(|text| run_value_names(&text))
}

/// Deletes a registry key; whether it is gone, or why that is not known. Only an exit code of `reg query` says that it was absent, which is nothing to delete. Without
/// an answer the deletion is tried, and its answer counts.
fn delete_key(reg: &dyn Fn(&[&str]) -> Reg, key: &str) -> Result<bool, String> {
    match reg(&["query", key]) {
        Ok((false, _)) => return Ok(true),
        Ok((true, _)) => {}
        Err(why) => eline(&format!("::warning::whether {key} is there is not known, so it is deleted: {why}")),
    }
    reg(&["delete", key, "/f"]).map(|(gone, _)| gone)
}

impl Machine for Real {
    fn program_files(&self) -> PathBuf {
        PathBuf::from(self.env.get("ProgramFiles").cloned().unwrap_or_else(|| r"C:\Program Files".into()))
    }

    fn test_folders(&self, root: &Path) -> Result<Vec<PathBuf>, String> {
        let not_known = |e: std::io::Error| format!("{}: {e}", root.display());
        let mut folders = Vec::new();
        for entry in listing(root).map_err(not_known)? {
            // A folder of the tests that is only not looked at would stay, and nobody would hear of it.
            if is_test_folder(&entry.path()) && entry.file_type().map_err(not_known)?.is_dir() {
                folders.push(entry.path());
            }
        }
        Ok(folders)
    }

    #[cfg(windows)]
    fn stop_programs_in(&self, dir: &Path) -> Result<(), String> {
        let images: Vec<String> = listing(dir)
            .map_err(|e| format!("its programs could not be listed: {e}"))?
            .into_iter()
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
        // One that cannot be looked at is not proven gone.
        let gone = || matches!(there(dir.metadata()), There::No);
        // `rmdir /s /q`, as the tests' own clean-up does: it removes a junction or a link inside without following it.
        let hung = || {
            let ran = self
                .tool(&system32_program(&self.env, "cmd.exe"))
                .args(["/c", "rmdir", "/s", "/q"])
                .args([dir.display().to_string()])
                .run(&self.env, &mut std::io::sink());
            or_warn(ran, "the folder is not removed by this try").is_some_and(|r| r.gave_up)
        };
        remove_until(gone, hung, std::thread::sleep)
    }

    fn run_values(&self) -> Result<Vec<String>, String> {
        run_values_of(&|args| self.reg(args))
    }

    fn delete_run_value(&self, name: &str) -> Result<bool, String> {
        self.reg(&["delete", RUN_KEY, "/v", name, "/f"]).map(|(gone, _)| gone)
    }

    fn delete_key(&self, key: &str) -> Result<bool, String> {
        delete_key(&|args| self.reg(args), key)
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
            .builds()
            .output(Output::File(log.clone()));
        for (k, v) in env {
            call = call.env(k, v);
        }
        let ran = call.run(&self.env, &mut std::io::sink());
        let text = std::fs::read_to_string(&log).map_err(|e| format!("cargo's output is not known: {} cannot be read: {e}", log.display()));
        done_with(&log);
        match ran {
            Ok(r) if r.success => text,
            Ok(r) => Err(format!(
                "cargo {} ended with {}: {}",
                args.join(" "),
                r.how,
                text.map_or_else(|why| why, |t| crate::ci_tool::tail(&t, crate::ci_tool::TAIL_LINES))
            )),
            Err(e) => Err(e),
        }
    }

    fn run_program(&self, exe: &Path, args: &[String]) -> Result<(), String> {
        let r = self
            .tool(&exe.display().to_string())
            .args(args.iter().cloned())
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
        Step::Report => report_step(&env, &mut stdout),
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

    /// A folder that somebody holds for a minute goes when it is let go; one that is held for good, or whose removal hangs, stays, and that is said.
    #[test]
    fn a_folder_that_somebody_holds_is_tried_for_five_minutes() {
        let tried = |free_after: u64, hangs: bool| {
            let waited = std::cell::Cell::new(Duration::ZERO);
            let gone = remove_until(
                || waited.get() >= Duration::from_secs(free_after),
                || hangs,
                |p| waited.set(waited.get() + p),
            );
            (gone, waited.get().as_secs())
        };
        assert_eq!(tried(0, false), (true, 0));
        assert_eq!(tried(60, false), (true, 63));
        assert_eq!(tried(300, false), (true, 300));
        assert_eq!(tried(301, false), (false, 300));
        assert_eq!(tried(60, true), (false, 0), "a removal that hangs is not started again");
        assert_eq!(tried(0, true), (true, 0));
    }

    /// A machine in memory: folders, Run values, the Uninstall key, and the calls made.
    struct Fake {
        folders: RefCell<Vec<PathBuf>>,
        stuck: Vec<PathBuf>,
        values: RefCell<Vec<String>>,
        key: RefCell<bool>,
        calls: RefCell<Vec<String>>,
        files: RefCell<HashMap<PathBuf, String>>,
        stop_fails: bool,
        values_fail: bool,
        folders_fail: bool,
        keys_stay: Vec<&'static str>,
        /// What every deletion in the registry says instead.
        reg_says: Option<Result<bool, String>>,
    }

    impl Fake {
        fn new() -> Fake {
            Fake {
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
                values_fail: false,
                folders_fail: false,
                keys_stay: Vec::new(),
                reg_says: None,
            }
        }
        fn log(&self, s: impl Into<String>) {
            self.calls.borrow_mut().push(s.into());
        }
    }

    impl Machine for Fake {
        fn program_files(&self) -> PathBuf {
            PathBuf::from("PF")
        }
        fn test_folders(&self, _root: &Path) -> Result<Vec<PathBuf>, String> {
            if self.folders_fail {
                return Err("PF: Access is denied. (os error 5)".into());
            }
            Ok(self.folders.borrow().clone())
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
        fn run_values(&self) -> Result<Vec<String>, String> {
            if self.values_fail {
                return Err("reg query was ended, because it did not get on".into());
            }
            Ok(self.values.borrow().clone())
        }
        fn delete_run_value(&self, name: &str) -> Result<bool, String> {
            self.log(format!("delete value {name}"));
            if let Some(answer) = &self.reg_says {
                return answer.clone();
            }
            self.values.borrow_mut().retain(|v| v != name);
            Ok(true)
        }
        fn delete_key(&self, key: &str) -> Result<bool, String> {
            self.log(format!("delete key {key}"));
            if let Some(answer) = &self.reg_says {
                return answer.clone();
            }
            if self.keys_stay.contains(&key) {
                return Ok(false);
            }
            if key == UNINSTALL_KEY {
                *self.key.borrow_mut() = false;
            }
            Ok(true)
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
    fn only_a_windows_job_of_gitea_actions_may_run_the_tests_and_no_administrator_is_asked_for() {
        assert_eq!(refusal("windows", &ci_env()), None);
        assert!(refusal("macos", &ci_env()).unwrap().contains("Windows only"));
        assert!(
            refusal("windows", &HashMap::new())
                .unwrap()
                .contains("never on a developer machine")
        );
    }

    /// Positive control (ER-33): a developer's machine or another OS is `not measured`, exit 6, and nothing is touched.
    #[test]
    fn a_machine_that_is_not_a_windows_ci_job_is_not_measured_exit_6_and_nothing_is_touched() {
        for (os, env) in [("windows", HashMap::new()), ("linux", ci_env()), ("macos", HashMap::new())] {
            let m = Fake::new();
            let (r, out) = run_clean(&m, &env, os);
            assert_eq!(r.exit, Exit::NotMeasured, "{os} {env:?}");
            assert!(r.text.starts_with("::error::not measured:"), "{}", r.text);
            assert!(out.is_empty());
            assert!(m.calls.borrow().is_empty(), "no sweep step ran: {:?}", m.calls.borrow());
            assert_eq!(m.folders.borrow().len(), 2);
        }
    }

    /// The elevated properties are never claimed: every step says which it did not measure.
    #[test]
    fn every_step_says_which_elevated_properties_it_did_not_measure() {
        let m = Fake::new();
        let (_, out) = run_clean(&m, &ci_env(), "windows");
        assert!(out.contains(NOT_MEASURED_ELEVATED), "{out}");
        for g in ["G1", "G2", "G3", "G4", "G5", "G6", "G7", "G8", "G9"] {
            assert!(NOT_MEASURED_ELEVATED.contains(g), "{g}");
        }
        let mut out = Vec::new();
        prepare(&m, &ci_env(), "windows", Path::new("R"), Path::new("O"), &mut |_| Ok(()), &mut out);
        assert!(String::from_utf8(out).unwrap().contains(NOT_MEASURED_ELEVATED));
    }

    #[test]
    fn the_sweep_ends_programs_then_removes_our_folders_values_and_key_and_nothing_else() {
        let m = Fake::new();
        m.folders.borrow_mut().push(PathBuf::from("PF/Other app"));
        let (r, out) = run_clean(&m, &ci_env(), "windows");
        assert_eq!(r.exit, Exit::Ok, "{}", r.text);
        assert!(out.contains("removed 2 folder(s), 2 run value(s)"), "{out}");
        // The folders named by the test's prefix are ours; another program's folder and another Run value stay.
        assert_eq!(m.folders.borrow().as_slice(), [PathBuf::from("PF/Other app")]);
        assert_eq!(m.values.borrow().as_slice(), ["SecurityHealth".to_string()]);
        assert!(!*m.key.borrow());
        assert!(
            m.calls.borrow().contains(&format!("delete key {HIVE_KEY}")),
            "a killed test's seam hive is swept too"
        );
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

    /// Run values that could not be read can still be there: not clean, and a person hears it. The rest is swept all the same.
    #[test]
    fn a_sweep_that_could_not_read_the_run_values_is_not_clean() {
        let mut m = Fake::new();
        m.values_fail = true;
        let (r, _) = run_clean(&m, &ci_env(), "windows");
        assert_eq!(r.exit, Exit::NotMeasured);
        assert!(
            r.text
                .starts_with("::error::not known: which Run values of the tests are there (reg query was ended")
                && !r.text.contains("restart"),
            "{}",
            r.text
        );
        assert!(m.folders.borrow().is_empty() && !*m.key.borrow());
    }

    #[test]
    fn a_second_sweep_finds_nothing_and_a_folder_that_will_not_go_is_an_error_naming_it() {
        let m = Fake::new();
        assert_eq!(run_clean(&m, &ci_env(), "windows").0.exit, Exit::Ok);
        let (again, out) = run_clean(&m, &ci_env(), "windows");
        assert_eq!(again.exit, Exit::Ok);
        assert!(out.contains("removed 0 folder(s), 0 run value(s)"), "{out}");
        let mut stuck = Fake::new();
        stuck.stuck = vec![PathBuf::from("PF/PaddockSetupTest-12-hold")];
        stuck.stop_fails = true;
        let (r, out) = run_clean(&stuck, &ci_env(), "windows");
        assert_eq!(r.exit, Exit::Failure);
        assert!(
            r.text.contains("PaddockSetupTest-12-hold") && r.text.contains("restart the runner") && !r.text.contains("not known"),
            "{}",
            r.text
        );
        assert!(out.contains("::warning::a program could not be ended"), "{out}");
        assert_eq!(stuck.folders.borrow().len(), 1, "the other folder was still removed");
    }

    /// A `reg query` that we ended said nothing: the key can still be there, so it is not called gone.
    #[test]
    fn only_an_exit_code_of_reg_query_says_that_a_key_is_absent() {
        let cut = || -> Reg { Err("reg query was ended, because it did not get on".into()) };
        let said = |yes: bool| -> Reg { Ok((yes, Ok(String::new()))) };
        for (query, delete, gone) in [
            (said(false), cut(), Some(true)),
            (said(true), said(true), Some(true)),
            (said(true), said(false), Some(false)),
            (said(true), cut(), None),
            (cut(), said(false), Some(false)),
            (cut(), said(true), Some(true)),
            (cut(), cut(), None),
        ] {
            let shown = format!("{query:?}, {delete:?}");
            let reg = |args: &[&str]| if args[0] == "query" { query.clone() } else { delete.clone() };
            assert_eq!(delete_key(&reg, "HKLM\\X").ok(), gone, "{shown}");
        }
    }

    #[test]
    fn the_run_values_are_read_from_reg_query_output() {
        let text = "\nHKEY_LOCAL_MACHINE\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\n    SecurityHealth    REG_EXPAND_SZ    C:\\x.exe\n    PaddockSetupTestMine99    REG_SZ    \"C:\\Program Files\\PaddockSetupTest-9-run\\app.exe\" --hidden\n\n";
        assert_eq!(run_value_names(text), ["SecurityHealth", "PaddockSetupTestMine99"]);
        let values = |answer: Reg| run_values_of(&|_| answer.clone());
        assert_eq!(values(Ok((true, Ok(text.into())))).unwrap().len(), 2);
        assert_eq!(values(Ok((true, Ok(String::new())))), Ok(vec![]));
        assert!(values(Ok((false, Ok(String::new())))).unwrap_err().contains("ended with an error"));
        assert_eq!(values(Ok((true, Err("cut".into())))), Err("cut".into()));
        assert_eq!(values(Err("it did not start".into())), Err("it did not start".into()));
    }

    #[test]
    fn the_three_programs_bake_their_key_and_version_and_the_throwaway_key_is_made_first() {
        let m = Fake::new();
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
            calls
                .iter()
                .filter(|c| c.starts_with("cargo build -p paddock-setup --features test-seams --bin paddock-setup"))
                .count(),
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
        let m = Fake::new();
        let mut out = Vec::new();
        let r = prepare(
            &m,
            &HashMap::new(),
            "windows",
            Path::new("R"),
            Path::new("O"),
            &mut |_| unreachable!("no variables are written"),
            &mut out,
        );
        assert_eq!(r.exit, Exit::NotMeasured);
        assert!(m.calls.borrow().is_empty());
    }

    #[test]
    fn a_failed_build_is_one_error_line_and_exit_1_and_no_variables_are_written() {
        struct Broken(Fake);
        impl Machine for Broken {
            fn program_files(&self) -> PathBuf {
                self.0.program_files()
            }
            fn test_folders(&self, r: &Path) -> Result<Vec<PathBuf>, String> {
                self.0.test_folders(r)
            }
            fn stop_programs_in(&self, d: &Path) -> Result<(), String> {
                self.0.stop_programs_in(d)
            }
            fn remove_dir(&self, d: &Path) -> bool {
                self.0.remove_dir(d)
            }
            fn run_values(&self) -> Result<Vec<String>, String> {
                self.0.run_values()
            }
            fn delete_run_value(&self, n: &str) -> Result<bool, String> {
                self.0.delete_run_value(n)
            }
            fn delete_key(&self, k: &str) -> Result<bool, String> {
                self.0.delete_key(k)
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
        let m = Broken(Fake::new());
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

    #[test]
    fn the_by_design_not_measured_tests_are_a_warning_and_any_other_is_red() {
        use paddock_env::not_measured::{Read, Record};
        let line = |test: &str| {
            Record {
                test: test.into(),
                package: "paddock-setup".into(),
                reason: "G5".into(),
                next: "elevated machine".into(),
                group: String::new(),
            }
            .line()
        };
        let clean = Read::of("");
        assert_eq!(report_not_measured(&clean).0, Exit::Ok);
        let by_design = Read::of(&format!("{}\n{}\n", line(EXPECTED_NOT_MEASURED[0]), line(EXPECTED_NOT_MEASURED[2])));
        let (exit, lines) = report_not_measured(&by_design);
        assert_eq!(exit, Exit::Ok);
        assert!(
            lines[0].starts_with("::warning::not measured: 2 tests (paddock-setup windows::stop_all_ends"),
            "{lines:?}"
        );
        // Positive control (ER-33): a test that is not on the list, or a line nobody can read, turns the step not-measured, never a pass.
        let other = Read::of(&format!(
            "{}\n{}\n",
            line(EXPECTED_NOT_MEASURED[0]),
            line("windows::some_other_test")
        ));
        let (exit, lines) = report_not_measured(&other);
        assert_eq!(exit, Exit::NotMeasured);
        assert!(
            lines.last().unwrap().contains("windows::some_other_test") && lines.last().unwrap().contains("Next step:"),
            "{lines:?}"
        );
        assert_eq!(report_not_measured(&Read::of("not json\n")).0, Exit::NotMeasured);
    }

    #[test]
    fn report_without_the_variable_or_with_an_unreadable_file_is_not_measured() {
        let mut out = Vec::new();
        assert_eq!(
            report_step(&HashMap::new(), &mut out).exit,
            Exit::NotMeasured,
            "the step that runs the tests must set the variable"
        );
        let scratch = tempfile::tempdir().unwrap();
        let dir = scratch.path().to_path_buf();
        let env: HashMap<String, String> = [(paddock_env::not_measured::VAR.to_string(), dir.display().to_string())]
            .into_iter()
            .collect();
        assert_eq!(
            report_step(&env, &mut out).exit,
            Exit::NotMeasured,
            "a folder where the file should be cannot be read"
        );
    }

    /// "Could not look" is not "there are none".
    #[test]
    fn a_sweep_that_could_not_list_the_folders_is_not_clean() {
        let mut fake = Fake::new();
        assert!(sweep(&fake).clean(), "the control");
        fake.folders_fail = true;
        let swept = sweep(&fake);
        assert!(!swept.clean() && swept.folders.is_empty(), "{swept:?}");
        let said = clean(&fake, &ci_env(), "windows", &mut Vec::new());
        assert_eq!(said.exit, Exit::NotMeasured);
        assert!(
            said.text
                .contains("not known: which folders of the tests are there (PF: Access is denied")
                && !said.text.contains("restart")
                && !said.text.contains("could not remove"),
            "{}",
            said.text
        );
    }

    /// An entry of the registry that stays has a step of its own, and one that nobody could ask about is not said to stay.
    #[test]
    fn a_registry_entry_that_stays_is_not_one_that_is_not_known() {
        let run = |answer: Result<bool, String>| {
            let mut fake = Fake::new();
            fake.reg_says = Some(answer);
            clean(&fake, &ci_env(), "windows", &mut Vec::new())
        };
        let left = run(Ok(false));
        assert_eq!(left.exit, Exit::Failure);
        for said in [
            format!("`reg delete \"{RUN_KEY}\" /v PaddockSetupTestMine12 /f`"),
            format!("`reg delete \"{UNINSTALL_KEY}\" /f`"),
            format!("`reg delete \"{HIVE_KEY}\" /f`"),
        ] {
            assert!(left.text.contains(&said), "{said} in {}", left.text);
        }
        assert!(left.text.contains("as the account that the runner runs under"), "{}", left.text);
        assert!(!left.text.contains("restart") && !left.text.contains("not known"), "{}", left.text);
        let not_known = run(Err("reg did not start".into()));
        assert_eq!(not_known.exit, Exit::NotMeasured);
        for said in [
            "whether the Run value PaddockSetupTestMine12 is gone (reg did not start)".to_string(),
            format!("whether the key {HIVE_KEY} is gone (reg did not start)"),
        ] {
            assert!(not_known.text.contains(&said), "{said} in {}", not_known.text);
        }
        assert!(!not_known.text.contains("reg delete"), "{}", not_known.text);
    }

    /// `prepare` gives the same two answers, and builds nothing on a machine that is not clean.
    #[test]
    fn preparing_ends_as_the_clean_up_does() {
        for (answer, exit) in [
            (Ok(false), Exit::Failure),
            (Err("reg did not start".to_string()), Exit::NotMeasured),
        ] {
            let mut fake = Fake::new();
            fake.reg_says = Some(answer);
            let mut write_env = |_: &str| unreachable!("nothing is prepared");
            let r = prepare(
                &fake,
                &ci_env(),
                "windows",
                Path::new("R"),
                Path::new("O"),
                &mut write_env,
                &mut Vec::new(),
            );
            let clean = clean(&fake, &ci_env(), "windows", &mut Vec::new());
            assert_eq!((r.exit, &r.data["outcome"]), (exit, &clean.data["outcome"]), "{}", r.text);
            assert!(
                !fake.calls.borrow().iter().any(|c| c.starts_with("cargo")),
                "{:?}",
                fake.calls.borrow()
            );
        }
    }

    #[test]
    fn the_folders_of_the_tests_are_listed_or_it_is_an_error() {
        let scratch = tempfile::tempdir().unwrap();
        let real = Real {
            env: HashMap::new(),
            crates: PathBuf::new(),
        };
        let ours = scratch.path().join("PaddockSetupTest-12-refuse");
        std::fs::create_dir(&ours).unwrap();
        std::fs::create_dir(scratch.path().join("Other")).unwrap();
        std::fs::write(scratch.path().join("PaddockSetupTest-12-file"), "").unwrap();
        assert_eq!(real.test_folders(scratch.path()), Ok(vec![ours]));
        let gone = scratch.path().join("gone");
        let why = real.test_folders(&gone).unwrap_err();
        assert!(why.contains("gone"), "{why}");
    }

    #[test]
    fn each_registry_key_that_stays_is_named() {
        let text = |keys: &[&'static str]| {
            let mut fake = Fake::new();
            fake.keys_stay = keys.to_vec();
            clean(&fake, &ci_env(), "windows", &mut Vec::new()).text
        };
        let only_uninstall = text(&[UNINSTALL_KEY]);
        assert!(
            only_uninstall.contains(UNINSTALL_KEY) && !only_uninstall.contains(HIVE_KEY),
            "{only_uninstall}"
        );
        let only_hive = text(&[HIVE_KEY]);
        assert!(only_hive.contains(HIVE_KEY) && !only_hive.contains(UNINSTALL_KEY), "{only_hive}");
        let both = text(&[UNINSTALL_KEY, HIVE_KEY]);
        assert!(both.contains(UNINSTALL_KEY) && both.contains(HIVE_KEY), "{both}");
    }
}
