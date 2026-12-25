//! What kind of command a run is (decision 411, ER-12).
//!
//! Every run measures its longest stretch with no output and no CPU ([`crate::hang::HangWatch::measuring`]) and writes it, with its
//! class, into the end record of its log ([`crate::capture::RunEnd`]). The limit is one for all of them ([`crate::launch::Limits`]). It is a
//! hang detector, never a speed limit: it is minutes, not seconds, and `DEVKIT_RUN_STALL=0` turns the detector off.

use std::time::Duration;

/// What kind of command a run is, by its program and (for cargo) its subcommand: the unit a silence is measured for.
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

/// What the limit rests on, said in the line of a run ended by the detector (ER-27). The longest silence of a good step is not known: two
/// waits for a lock were ended at an older limit of half this one.
pub const BASIS: &str = "provisional: 30 min, the longest silence of a good step is not known; docs/benchmarks.md, Longest silence of a heavy step";

/// What the caller asked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Stall {
    /// Nothing given: the usual limit applies.
    Default,
    /// `DEVKIT_RUN_STALL=0` or `--stall 0`: the detector is off.
    Off,
    /// This limit.
    After(Duration),
}

impl Stall {
    /// What a given time says: none at all turns the detector off.
    pub fn of(time: Duration) -> Stall {
        if time.is_zero() {
            Stall::Off
        } else {
            Stall::After(time)
        }
    }
}

/// The limit a run uses: the explicit one, the `usual` one, or none when switched off.
pub fn resolve(setting: Stall, usual: Duration) -> Option<Duration> {
    match setting {
        Stall::Off => None,
        Stall::After(d) => Some(d),
        Stall::Default => Some(usual),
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
    fn the_setting_picks_the_limit() {
        let secs = Duration::from_secs;
        assert_eq!(resolve(Stall::Default, secs(9)), Some(secs(9)));
        assert_eq!(resolve(Stall::Off, secs(9)), None);
        assert_eq!(resolve(Stall::After(secs(5)), secs(9)), Some(secs(5)));
    }
}
