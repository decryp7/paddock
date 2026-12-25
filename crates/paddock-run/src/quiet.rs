//! The hang detector's default limit per command class (decision 411, ER-12).
//!
//! Every run measures its longest stretch with no output and no CPU ([`crate::hang::HangWatch::measuring`]) and writes it, with its
//! class, into the end record of its log ([`crate::capture::RunEnd`]). The limits below are the one place the default is read
//! from: twice the limit before them, because two waits for a lock were ended at that one (docs/benchmarks.md, "Longest silence of a heavy
//! step"). A limit is a hang detector, never a speed limit: it is minutes, not seconds, and `DEVKIT_RUN_STALL=0` turns the detector off.

use std::time::Duration;

/// What kind of command a run is, by its program and (for cargo) its subcommand: the unit a limit is measured and set for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    /// `cargo build`, `check`, `clippy`, `doc`, `metadata` ...: compiles, mostly silent and idle while a sccache server works.
    CargoBuild,
    /// `cargo test`, `nextest`, `llvm-cov`, `mutants`, `bench`.
    CargoTest,
    /// Any other cargo subcommand.
    Cargo,
    /// `npm`, `npx`, `node`, `ng`.
    Npm,
    /// `playwright`.
    Playwright,
    /// `git`.
    Git,
    /// Anything else (`./dev`, a shell, a script).
    Other,
}

impl Class {
    /// What such a command is for, as a record says it.
    pub fn work(self) -> crate::programs::Work {
        use crate::programs::Work;
        match self {
            Class::CargoBuild => Work::Compile,
            Class::CargoTest | Class::Playwright => Work::Test,
            _ => Work::Other,
        }
    }

    /// The name written into the end record.
    pub fn name(self) -> &'static str {
        match self {
            Class::CargoBuild => "cargo-build",
            Class::CargoTest => "cargo-test",
            Class::Cargo => "cargo",
            Class::Npm => "npm",
            Class::Playwright => "playwright",
            Class::Git => "git",
            Class::Other => "other",
        }
    }
}

/// The class of the command line `args` (the program first).
pub fn classify(args: &[String]) -> Class {
    let program = args
        .first()
        .map_or("", |a| a.rsplit(['/', '\\']).next().unwrap_or(a));
    let program = program.strip_suffix(".exe").unwrap_or(program);
    match program {
        "cargo" => {
            // `cargo +nightly test`: the toolchain argument is not the subcommand.
            let sub = args
                .iter()
                .skip(1)
                .find(|a| !a.starts_with('+') && !a.starts_with("--"))
                .map_or("", String::as_str);
            match sub {
                "build" | "b" | "check" | "c" | "clippy" | "doc" | "metadata" | "xwin" | "fmt" => {
                    Class::CargoBuild
                }
                "test" | "t" | "nextest" | "llvm-cov" | "mutants" | "bench" => Class::CargoTest,
                _ => Class::Cargo,
            }
        }
        "npm" | "npx" | "node" | "ng" => Class::Npm,
        "playwright" => Class::Playwright,
        "git" => Class::Git,
        _ => Class::Other,
    }
}

/// What the limits rest on, said in the line of a run ended by the detector (ER-27).
pub const BASIS: &str = "provisional: 30 min, the longest silence of a good step is not known; docs/benchmarks.md, Longest silence of a heavy step";

/// The least a default limit is while it is provisional: a few sample runs on a quiet machine understate the worst gap.
pub const FLOOR_SECS: u64 = 30 * 60;

/// The default limit per class, in seconds: the one declared place (decision 411). Read through [`default_limit`].
const DEFAULT_SECS: [(Class, u64); 7] = [
    (Class::CargoBuild, 1800),
    (Class::CargoTest, 1800),
    (Class::Cargo, 1800),
    (Class::Npm, 1800),
    (Class::Playwright, 1800),
    (Class::Git, 1800),
    (Class::Other, 1800),
];

/// The default limit of a class.
pub fn default_limit(class: Class) -> Duration {
    let secs = DEFAULT_SECS
        .iter()
        .find(|(c, _)| *c == class)
        .map_or(FLOOR_SECS, |(_, s)| *s);
    Duration::from_secs(secs)
}

/// What the caller asked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Stall {
    /// Nothing given: the class default applies.
    Default,
    /// `DEVKIT_RUN_STALL=0` or `--stall 0`: the detector is off.
    Off,
    /// An explicit limit for every class.
    After(Duration),
}

/// The limit a run uses: the explicit one, the class default, or none when switched off.
pub fn resolve(setting: Stall, class: Class) -> Option<Duration> {
    match setting {
        Stall::Off => None,
        Stall::After(d) => Some(d),
        Stall::Default => Some(default_limit(class)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn a_command_line_has_its_class() {
        assert_eq!(classify(&a("cargo nextest run -p x")), Class::CargoTest);
        assert_eq!(
            classify(&a("cargo +nightly clippy --workspace")),
            Class::CargoBuild
        );
        assert_eq!(
            classify(&a("/usr/bin/cargo --locked test")),
            Class::CargoTest
        );
        assert_eq!(classify(&a("cargo install foo")), Class::Cargo);
        assert_eq!(classify(&a("npx playwright test")), Class::Npm);
        assert_eq!(classify(&a("playwright test")), Class::Playwright);
        assert_eq!(classify(&a("git fetch origin")), Class::Git);
        assert_eq!(classify(&a("./dev gen check")), Class::Other);
        assert_eq!(classify(&[]), Class::Other);
    }

    #[test]
    fn every_class_has_a_default_of_at_least_the_floor() {
        for (c, _) in DEFAULT_SECS {
            assert!(default_limit(c) >= Duration::from_secs(FLOOR_SECS), "{c:?}");
        }
    }

    #[test]
    fn the_setting_picks_the_limit() {
        let c = Class::CargoTest;
        assert_eq!(resolve(Stall::Default, c), Some(default_limit(c)));
        assert_eq!(resolve(Stall::Off, c), None);
        assert_eq!(
            resolve(Stall::After(Duration::from_secs(5)), c),
            Some(Duration::from_secs(5))
        );
    }

    /// Drives a watch of the class's default limit with an injected clock (no sleeps): silent and idle from 0 to `until_s` seconds.
    fn first_hung_at(class: Class, until_s: u64) -> Option<u64> {
        use crate::hang::{HangWatch, Verdict};
        let mut w = HangWatch::new(default_limit(class), 0);
        (0..=until_s).find(|s| matches!(w.observe(s * 1_000_000, 0, || Some(7)), Verdict::Hung(_)))
    }

    #[test]
    fn a_quiet_run_under_the_class_limit_is_not_ended_and_one_over_it_is() {
        for (c, _) in DEFAULT_SECS {
            let limit = default_limit(c).as_secs();
            assert_eq!(
                first_hung_at(c, limit - 1),
                None,
                "{c:?} ended under its limit"
            );
            let at = first_hung_at(c, limit + 5).unwrap_or_else(|| panic!("{c:?} never ended"));
            assert!(
                (limit..=limit + 2).contains(&at),
                "{c:?}: ended at {at} s, limit {limit} s"
            );
        }
    }

    #[test]
    fn a_run_that_prints_or_computes_is_never_ended_whatever_its_class() {
        use crate::hang::{HangWatch, Verdict};
        let mut w = HangWatch::new(default_limit(Class::CargoBuild), 0);
        let limit = default_limit(Class::CargoBuild).as_secs();
        // Busy: the CPU sum moves every second for three limits' worth of time.
        assert!((0..=3 * limit).all(|s| w.observe(s * 1_000_000, 0, || Some(s)) == Verdict::Alive));
    }
}
