//! `paddock-setup`: the installer's work for per-machine Windows installs (family ADR 0053).
//!
//! A small program, `paddock-setup.exe`, is carried inside each app's NSIS installer (built per app, with the app's update
//! key compiled in) and does what NSIS cannot do safely: refuse a per-user copy, check the install folder, stop every
//! session's programs, clean `Run` values, and, for updates, take the elevated hand-off (`apply-update`, ADR section 4.2).
//!
//! The crate is a **pure core** (this library: argument parsing, decisions over ports, version rules, hive-scan filtering,
//! the setup log, the `apply-update` sequence) and **thin native glue** (`native`, Windows only, no logic). Every decision is
//! unit-tested over fakes on any host; the glue is tested on a Windows machine (`tests/it/windows.rs`, ER-14: only objects
//! the test made).
//!
//! # Command line contract
//!
//! `paddock-setup <command> [options]`; every option is `--name value` or a bare `--flag`. Exit codes are [`exit::Exit`].
//! See [`args::Command`] for the commands and [`exit::Exit::code`] for the codes.
//!
//! # Logging (ER-27)
//!
//! `setup.log` lives in `$INSTDIR\updates\` and is opened only through a [`checkdir::CheckedDir`], which only a passed
//! `check-dir` makes. It holds phases with start time and duration, processes acted on (image, pid, start time, session,
//! method, outcome), exit codes. No user names, profile paths or command lines.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod appfiles;
pub mod apply;
pub mod args;
pub mod checkdir;
pub mod exit;
pub mod guard;
pub mod handoff;
#[cfg(unix)]
pub mod linux;
pub mod localpath;
pub mod log;
mod logfs;
pub mod principals;
pub mod remove_data;
pub mod runvalues;
pub mod samefolder;
#[cfg(any(test, feature = "test-seams"))]
pub mod seam_trust;
#[cfg(any(test, feature = "test-seams"))]
pub mod seams;
pub mod selftest;
pub mod staging;
pub mod stop;
pub mod versioncheck;
pub mod versionres;
pub mod wiring;

#[cfg(windows)]
pub mod native;

/// The app's side of the installer lock (`paddock-updater` calls these at start, ADR 0053 section 4.1 step 4): is an
/// administrator's installer running, and wait until it is not. A mutex made by anyone else is ignored (see [`handoff`]).
#[cfg(windows)]
pub use native::{installer_probe, wait_for_installer};

/// The names baked in by the per-app build (`PADDOCK_SETUP_*` environment variables at compile time).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Baked {
    /// The bundle identifier (`com.decryp7.dyno`), the stem of the `Global\<identifier>.setup` mutex.
    pub identifier: Option<&'static str>,
    /// The product name (`Dyno`), the uninstall key name.
    pub product: Option<&'static str>,
    /// The main binary's file name (`dyno.exe`), whose version resource is the installed version.
    pub main: Option<&'static str>,
    /// The base64 minisign public key, the same text as `plugins.updater.pubkey`.
    pub update_key: Option<&'static str>,
}

/// The version of the program itself (this crate's), as written in its `FileVersion`. It is not the app's version: the program's bytes stay
/// the same across app releases, so whoever checks the installed copy (the installer's `check-version`, the app's start-up health check)
/// compares with this value.
pub const PROGRAM_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The installer's steps that keep an install safe. Our bundler puts them beside its template.
pub const INSTALLER_INCLUDE: &str = include_str!("../nsis/paddock-per-machine.nsh");

/// Whether this build can stop other sessions' programs (`paddock_proc::installed` was in the tree, see build.rs).
pub const STOP_ALL_PRESENT: bool = cfg!(has_proc_installed);
/// Whether the test seams are compiled in (cargo feature `test-seams`, user decision 313): never in a shipped build, which the release gate checks
/// through `self-test` (`seams=absent`).
pub const TEST_SEAMS_PRESENT: bool = cfg!(feature = "test-seams");

/// What this build was compiled with.
pub const BAKED: Baked = Baked {
    identifier: option_env!("PADDOCK_SETUP_IDENTIFIER"),
    product: option_env!("PADDOCK_SETUP_PRODUCT"),
    main: option_env!("PADDOCK_SETUP_MAIN"),
    update_key: option_env!("PADDOCK_UPDATE_PUBKEY"),
};

/// The whole program, from its command line to its exit code.
pub fn program() -> i32 {
    // First of all: what is loaded later comes from Windows' own folder too, as the libraries at the start do (build.rs).
    #[cfg(windows)]
    let restricted = native::only_system_libraries();
    #[cfg(windows)]
    paddock_proc::console::attach_parent_console();
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(windows)]
    let code = match restricted {
        Ok(libraries) => native::main(&args, libraries),
        Err(why) => {
            eprintln!("paddock-setup: Windows did not limit where libraries are looked for: {why}");
            exit::Exit::Failed.code()
        }
    };
    #[cfg(not(windows))]
    let code = run(&args);
    code
}

#[cfg(target_os = "linux")]
fn run(args: &[String]) -> i32 {
    linux::main(args)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn run(_args: &[String]) -> i32 {
    eprintln!("paddock-setup runs on Windows and Linux only");
    exit::Exit::Failed.code()
}
