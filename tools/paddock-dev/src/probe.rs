//! `dev probe`: the diagnostics that read the developer's own machine (user decision 446, 2026-12-16; ER-14, rule 117). A test never
//! reads the real machine (its mounts, its Full Disk Access, its Keychain, its login items, its sockets) and never needs an
//! administrator or a real OS prompt; what a person still wants to look at on a machine is a probe, started by name, by hand:
//!
//! - `dev probe list`: every probe, what it reads and its kind. `real-machine` reads and changes nothing; `elevated-vm` needs a test
//!   machine, an administrator or the OS's prompt and is **elevated, not measured** until someone runs it there (rule 117 (3)).
//! - `dev probe run <name>`: runs it through the same child layer the other commands use ([`ToolCall`]), its output streamed. It never
//!   runs in CI (a Gitea Actions job, ER-14): one `::error::` line says so. An `elevated-vm` probe also needs `--test-machine`.
//!
//! The code of a probe is an `#[ignore]`d test the table names; nothing runs it but this command, so no test run ever meets it. The
//! gate register points each of them here (`gate = "tool:tools/paddock-dev/src/probe.rs"`, C100 `tool_runs`): the line of
//! [`PROBES`] is the cargo line that selects the test, with an ignore flag. A test of this module checks that every probe names a
//! test that exists and is ignored (read through the gate scanner), so a renamed test breaks here, not on a developer's machine.

use crate::ci_tool::{NETWORK_ENV, Output, ToolCall};
use clap::{Args, Subcommand};
use paddock_ci_config::settings::{PADDOCK_SECRETS_REAL, PADDOCK_VM};
use paddock_cli::{CliError, Exit, Report};
use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What a probe needs from the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Reads this machine and changes nothing; the developer's own machine is the right place.
    RealMachine,
    /// Needs a test machine (a VM), an administrator or the OS's own prompt: elevated, not measured until run there.
    ElevatedVm,
}

impl Kind {
    /// The word `probe list` prints.
    pub fn word(self) -> &'static str {
        match self {
            Kind::RealMachine => "real-machine",
            Kind::ElevatedVm => "elevated-vm",
        }
    }
}

/// One probe: an ignored test of the tree and the cargo line that runs it.
#[derive(Debug, Clone, Copy)]
pub struct Probe {
    /// The name `dev probe run` takes.
    pub name: &'static str,
    /// The kind.
    pub kind: Kind,
    /// What it reads of the machine.
    pub reads: &'static str,
    /// The cargo workspace folder, relative to the repository root.
    pub workspace: &'static str,
    /// The file of the test, relative to the repository root.
    pub file: &'static str,
    /// The test function.
    pub test: &'static str,
    /// Environment the test reads (its own opt-in or target variables).
    pub env: &'static [(&'static str, &'static str)],
    /// The cargo line, literally: what C100 reads, and what runs (split at spaces).
    pub command: &'static str,
}

/// Every probe. Adding one is one entry here and one `[[ignored]]` entry in docs/gates.toml with `gate = "tool:tools/paddock-dev/src/probe.rs"`.
pub const PROBES: &[Probe] = &[
    Probe {
        name: "dyno-full-disk-access",
        kind: Kind::RealMachine,
        reads: "opens a protected system file of this Mac to say whether Full Disk Access is missing",
        workspace: "apps/dyno",
        file: "apps/dyno/crates/dyno-platform/src/access.rs",
        test: "the_real_probe_answers_without_changing_anything",
        env: &[],
        command: "cargo test --locked -p dyno-platform --lib -- --ignored --nocapture access::tests::the_real_probe_answers_without_changing_anything",
    },
    Probe {
        name: "dyno-mounts",
        kind: Kind::RealMachine,
        reads: "this machine's mount table",
        workspace: "apps/dyno",
        file: "apps/dyno/crates/dyno-platform/src/volumes.rs",
        test: "real_mounts_are_listed",
        env: &[],
        command: "cargo test --locked -p dyno-platform --lib -- --ignored --nocapture volumes::tests::real_mounts_are_listed",
    },
    Probe {
        name: "dyno-sockets-netstat",
        kind: Kind::RealMachine,
        reads: "every socket of this Mac, compared with `netstat -anv` (run it from a binary whose code-signing identifier has a dot, ADR 0026)",
        workspace: "apps/dyno",
        file: "apps/dyno/crates/dyno-platform/src/macos/pcblist.rs",
        test: "the_list_agrees_with_netstat_anv",
        env: &[],
        command: "cargo test --locked -p dyno-platform --lib -- --ignored --nocapture macos::pcblist::tests::the_list_agrees_with_netstat_anv",
    },
    Probe {
        name: "dyno-startup-items",
        kind: Kind::RealMachine,
        reads: "this Mac's login items and launch agents, through sfltool and launchctl",
        workspace: "apps/dyno",
        file: "apps/dyno/crates/dyno-platform/src/macos/startup.rs",
        test: "this_macs_startup_items_list_without_changing_anything",
        env: &[],
        command: "cargo test --locked -p dyno-platform --lib -- --ignored --nocapture macos::startup::tests::this_macs_startup_items_list_without_changing_anything",
    },
    Probe {
        name: "secrets-real-store",
        kind: Kind::RealMachine,
        reads: "the real credential store: writes, reads and deletes one entry of the service `Paddock Secrets Test`",
        workspace: "crates",
        file: "crates/paddock-secrets/src/os/native.rs",
        test: "real_round_trip",
        env: &[(PADDOCK_SECRETS_REAL.name, "1")],
        command: "cargo test --locked -p paddock-secrets --features keyring --lib -- --ignored --nocapture os::native::tests::real_round_trip",
    },
    Probe {
        name: "dyno-helper-state",
        kind: Kind::ElevatedVm,
        reads: "the real helper's state, and with HELPER_ACTION=turnOn|repair|update|turnOff one action behind the OS's own prompt (a test VM)",
        workspace: "apps/dyno",
        file: "apps/dyno/crates/dyno-agent/tests/helper_vm.rs",
        test: "the_helper_state_and_one_action_on_this_machine",
        env: &[(PADDOCK_VM.name, "1")],
        command: "cargo test --locked -p dyno-agent --test helper_vm -- --ignored --nocapture the_helper_state_and_one_action_on_this_machine",
    },
    Probe {
        name: "dyno-helper-readers",
        kind: Kind::ElevatedVm,
        reads: "every reader through the real helper (processes and the rest), behind the OS's own prompt (a test VM)",
        workspace: "apps/dyno",
        file: "apps/dyno/crates/dyno-agent/tests/helper_vm.rs",
        test: "the_helper_readers_on_this_machine",
        env: &[(PADDOCK_VM.name, "1")],
        command: "cargo test --locked -p dyno-agent --test helper_vm -- --ignored --nocapture the_helper_readers_on_this_machine",
    },
    Probe {
        name: "dyno-pmset-wake",
        kind: Kind::ElevatedVm,
        reads: "sets and cancels a real wake with `pmset schedule`, which needs root (the macOS test VM, as root)",
        workspace: "apps/dyno",
        file: "apps/dyno/crates/dyno-platform/tests/pmset_wakes_vm.rs",
        test: "dynos_wake_is_the_only_one_listed_and_cancelled",
        env: &[(PADDOCK_VM.name, "1")],
        command: "cargo test --locked -p dyno-platform --test pmset_wakes_vm -- --ignored --nocapture dynos_wake_is_the_only_one_listed_and_cancelled",
    },
    Probe {
        name: "dyno-windows-wake-timer",
        kind: Kind::ElevatedVm,
        reads: "registers a real wake timer and reads `powercfg /waketimers`, which needs an administrator (the Windows test VM, as `paddock-admin`)",
        workspace: "apps/dyno",
        file: "apps/dyno/crates/dyno-platform/tests/windows_wake_timer_vm.rs",
        test: "a_wake_timer_is_registered_cancelled_and_fires",
        env: &[(PADDOCK_VM.name, "1")],
        command: "cargo test --locked -p dyno-platform --test windows_wake_timer_vm -- --ignored --nocapture a_wake_timer_is_registered_cancelled_and_fires",
    },
];

/// The hang detector of a probe's cargo run: one hour (a cold build and the test). Not a speed limit and not measured (ER-12).
const TIMEOUT: Duration = Duration::from_secs(60 * 60);

/// Arguments of `dev probe`.
#[derive(Args, Debug)]
pub struct ProbeArgs {
    /// What to do.
    #[command(subcommand)]
    pub command: ProbeCommand,
}

/// The subcommands.
#[derive(Subcommand, Debug)]
pub enum ProbeCommand {
    /// Every probe: name, kind and what it reads (an `elevated-vm` one is elevated, not measured).
    List,
    /// Runs one probe on this machine, its output streamed. Never in CI.
    Run(RunArgs),
}

/// Arguments of `dev probe run`.
#[derive(Args, Debug)]
pub struct RunArgs {
    /// The probe (`dev probe list`).
    pub name: String,
    /// Says this machine is the test machine an `elevated-vm` probe needs (a VM, the account and rights it names).
    #[arg(long)]
    pub test_machine: bool,
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    pub root: Option<PathBuf>,
    /// A cargo build folder (`./dev worktree build-dir <workspace>`), passed as `--config build.target-dir=<dir>`, never as a variable.
    #[arg(long)]
    pub target_dir: Option<PathBuf>,
}

/// Whether the environment says this is a CI run (`CI`, `GITEA_ACTIONS` or `GITHUB_ACTIONS` set and not false or 0).
pub fn in_ci(get: &dyn Fn(&str) -> Option<String>) -> bool {
    ["CI", "GITEA_ACTIONS", "GITHUB_ACTIONS"]
        .iter()
        .any(|k| get(k).is_some_and(|v| !v.is_empty() && !v.eq_ignore_ascii_case("false") && v != "0"))
}

/// The line `probe list` prints for one probe.
pub fn list_line(p: &Probe) -> String {
    let note = match p.kind {
        Kind::RealMachine => String::new(),
        Kind::ElevatedVm => " [elevated, not measured: run it on a test machine with --test-machine]".to_string(),
    };
    format!("{:<24} {:<13} {}{note}", p.name, p.kind.word(), p.reads)
}

/// What is wrong with the table, given a reader of repository files (`None`: missing). Pure (ER-42): the gate scanner finds the ignored
/// tests, so a probe whose test was renamed, deleted or un-ignored is named, with its file.
pub fn table_problems(probes: &[Probe], read: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let mut out = Vec::new();
    for p in probes {
        let Some(text) = read(p.file) else {
            out.push(format!("{}: {} cannot be read", p.name, p.file));
            continue;
        };
        if !crate::gates::scan::ignored_tests(p.file, &text).iter().any(|s| s.name == p.test) {
            out.push(format!("{}: {} has no `#[ignore]`d test `{}`", p.name, p.file, p.test));
        }
        if !p.command.contains("--ignored") || !p.command.split_whitespace().any(|w| w.ends_with(p.test)) {
            out.push(format!("{}: its command does not run `{}` with --ignored", p.name, p.test));
        }
    }
    let mut names: Vec<&str> = probes.iter().map(|p| p.name).collect();
    names.sort_unstable();
    for w in names.windows(2) {
        if w[0] == w[1] {
            out.push(format!("{}: named twice", w[0]));
        }
    }
    out
}

/// `dev probe run` against `env`: the call to make, or why not. Pure.
pub fn plan_run(name: &str, test_machine: bool, env: &dyn Fn(&str) -> Option<String>) -> Result<&'static Probe, CliError> {
    if in_ci(env) {
        return Err(CliError::failure(
            "::error::probe: a probe reads the machine it runs on and never runs in CI (ER-14). Next step: run `./dev probe run <name>` by hand on a development machine.",
        ));
    }
    let probe = PROBES.iter().find(|p| p.name == name).ok_or_else(|| {
        CliError::usage(format!(
            "probe: no probe named `{name}`. Next step: `./dev probe list` (the names are {}).",
            PROBES.iter().map(|p| p.name).collect::<Vec<_>>().join(", ")
        ))
    })?;
    if probe.kind == Kind::ElevatedVm && !test_machine {
        return Err(CliError::usage(format!(
            "probe: `{name}` is elevated, not measured: it needs a test machine, an administrator or the OS's own prompt. Next step: on that machine run `./dev probe run {name} --test-machine`."
        )));
    }
    Ok(probe)
}

/// The cargo arguments of a probe: its command without the program, with `--config build.target-dir=` in front when asked.
pub fn cargo_args(p: &Probe, target_dir: Option<&Path>) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    if let Some(d) = target_dir {
        args.push("--config".into());
        args.push(format!("build.target-dir={}", d.display()));
    }
    args.extend(p.command.split_whitespace().skip(1).map(str::to_string));
    args
}

/// `dev probe`.
pub fn command(a: &ProbeArgs) -> Result<Report, CliError> {
    match &a.command {
        ProbeCommand::List => {
            let lines: Vec<String> = PROBES.iter().map(list_line).collect();
            let data = json!(
                PROBES
                    .iter()
                    .map(|p| json!({"name": p.name, "kind": p.kind.word(), "reads": p.reads}))
                    .collect::<Vec<_>>()
            );
            Ok(Report::new(data, lines.join("\n")))
        }
        ProbeCommand::Run(r) => {
            let env: HashMap<String, String> = crate::process_env::vars().collect();
            let probe = plan_run(&r.name, r.test_machine, &|k| env.get(k).cloned())?;
            let root = crate::repo_root::repo_root(r.root.as_deref())?;
            println!(
                "probe {}: this reads the REAL machine you are on ({}). Nothing else runs it; stop with Ctrl+C.",
                probe.name, probe.reads
            );
            let mut call = ToolCall::new("cargo")
                .pass(NETWORK_ENV.iter().copied())
                .pass(crate::child_env::PASS.iter().copied())
                .pass(["RUST_*", "HOME", "DEVELOPER_DIR"])
                .args(cargo_args(probe, r.target_dir.as_deref()))
                .cwd(root.join(probe.workspace))
                .timeout(TIMEOUT)
                .output(Output::Stream);
            for (k, v) in probe.env {
                call = call.env(*k, *v);
            }
            let ran = call.run(&env, &mut std::io::stdout()).map_err(|e| {
                CliError::failure(format!(
                    "probe {}: cargo could not run: {e}. Next step: install cargo, or run from the repository.",
                    probe.name
                ))
            })?;
            let text = format!("probe {}: {}", probe.name, ran.how);
            let exit = if ran.success { Exit::Ok } else { Exit::Failure };
            Ok(Report::new(json!({"probe": probe.name, "how": ran.how}), text).with_exit(exit))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn real(path: &str) -> Option<String> {
        std::fs::read_to_string(root().join(path)).ok()
    }

    #[test]
    fn tree_every_probe_names_an_ignored_test_that_exists() {
        assert_eq!(table_problems(PROBES, &real), Vec::<String>::new());
    }

    /// The positive control (ER-33): a test that is gone, one that is not ignored and a file that is missing are each named.
    #[test]
    fn a_probe_whose_test_is_gone_or_not_ignored_is_reported() {
        let p = Probe {
            name: "x",
            kind: Kind::RealMachine,
            reads: "",
            workspace: "w",
            file: "a.rs",
            test: "t",
            env: &[],
            command: "cargo test --lib -- --ignored t",
        };
        let ignored = |_: &str| Some("#[test]\n#[ignore = \"r\"]\nfn t() {}\n".to_string());
        assert!(table_problems(&[p], &ignored).is_empty());
        let gone = |_: &str| Some("#[test]\n#[ignore = \"r\"]\nfn other() {}\n".to_string());
        assert_eq!(table_problems(&[p], &gone).len(), 1);
        let plain = |_: &str| Some("#[test]\nfn t() {}\n".to_string());
        assert_eq!(table_problems(&[p], &plain).len(), 1);
        assert_eq!(table_problems(&[p], &|_: &str| None).len(), 1);
        let unflagged = Probe {
            command: "cargo test --lib t",
            ..p
        };
        assert_eq!(table_problems(&[unflagged], &ignored).len(), 1);
        assert_eq!(table_problems(&[p, p], &ignored).len(), 1, "a name twice");
    }

    #[test]
    fn a_probe_never_runs_in_ci_and_an_elevated_one_needs_the_test_machine() {
        let ci = |k: &str| (k == "GITHUB_ACTIONS").then(|| "true".to_string());
        let none = |_: &str| None;
        assert!(
            plan_run("dyno-mounts", false, &ci)
                .unwrap_err()
                .to_string()
                .contains("never runs in CI")
        );
        assert!(plan_run("dyno-mounts", false, &none).is_ok());
        assert!(plan_run("nope", false, &none).unwrap_err().to_string().contains("probe list"));
        assert!(
            plan_run("dyno-pmset-wake", false, &none)
                .unwrap_err()
                .to_string()
                .contains("elevated, not measured")
        );
        assert!(plan_run("dyno-pmset-wake", true, &none).is_ok());
        assert!(!in_ci(&|k: &str| (k == "CI").then(|| "false".to_string())));
    }

    #[test]
    fn the_cargo_line_is_the_table_line_with_the_build_folder_in_front() {
        let p = &PROBES[0];
        assert_eq!(cargo_args(p, None)[0], "test");
        let with = cargo_args(p, Some(Path::new("build-folder")));
        assert_eq!(&with[..2], ["--config", "build.target-dir=build-folder"]);
    }

    #[test]
    fn list_says_which_probes_are_elevated_not_measured() {
        let elevated: Vec<_> = PROBES.iter().filter(|p| p.kind == Kind::ElevatedVm).collect();
        assert!(!elevated.is_empty());
        assert!(elevated.iter().all(|p| list_line(p).contains("elevated, not measured")));
        assert!(
            PROBES
                .iter()
                .filter(|p| p.kind == Kind::RealMachine)
                .all(|p| !list_line(p).contains("elevated"))
        );
    }
}
