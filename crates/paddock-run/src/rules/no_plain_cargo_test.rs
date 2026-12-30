//! no-plain-cargo-test (rule 89; ER-32, ER-51): every test run goes through the bounded runner.
//!
//! A plain `cargo test` has no per-test bound and no progress watchdog: on 2026-11-22/23 `worktree::list_clean` hung 3.5 h and
//! `ci_isolation` 18 min under `cargo test --test it`, and the slot holders those tests started were left running. Every Cargo
//! workspace of the repository has a `.config/nextest.toml` whose default profile stops a test that runs past its bound, so the way
//! to run tests is `cargo nextest run`. It also runs every test in a process of its own, so one test's process-wide change (a working
//! folder, an environment variable) never reaches another; under `cargo test` a test that moved its process into a temporary folder made
//! every later `git` start of the run read the whole temp folder (the 3.5 h hang).
//!
//! Refused: a simple command with a `cargo` word followed (after cargo's own options and a `+toolchain`) by `test` or its alias
//! `t`. Allowed: `cargo test --doc` (nextest does not run doctests; the push gate runs them the same way) and `cargo test --no-run`
//! (it builds and runs nothing). Any `cargo` word counts, so a wrapper (`timeout`, `env`, `xvfb-run`, `nice`) does not hide it; a
//! quoted `cargo` word is an argument (a commit message, a grep pattern), not a command, and is skipped.

use crate::rules::lex::{LexError, Script, Word, basename};
use crate::rules::walk::{Start, Step, walk};
use crate::rules::{Ask, Rule};

/// Refuses a plain `cargo test`.
pub struct NoPlainCargoTest;

const SEEN: &str =
    "Plain `cargo test` has no limit for a test that hangs, and one process for all tests.";

/// cargo's options that take the next word as their value when written apart (`-C dir`, `--config k=v`, `-Z flag`, `--color auto`).
pub(crate) const VALUED: &[&str] = &[
    "-C",
    "--config",
    "-Z",
    "--color",
    "--manifest-path",
    "--target-dir",
];

impl Rule for NoPlainCargoTest {
    fn check(&self, ask: &Ask) -> Option<String> {
        plain_cargo_test(ask.steps).then(|| SEEN.to_string())
    }
}

fn plain_cargo_test(steps: &[Step]) -> bool {
    steps.iter().any(|step| {
        step.words
            .iter()
            .enumerate()
            .filter(|(_, w)| !w.quoted && basename(&w.text) == "cargo")
            .any(|(k, _)| runs_plain_tests(&step.words[k + 1..]))
    })
}

/// Whether a command line runs a plain `cargo test`, or why it cannot be read: the one reading the rule and the check of the CI files share
/// (`ci_run::tests::no_ci_line_runs_a_plain_cargo_test`).
pub fn runs_plain_cargo_test(command: &str) -> Result<bool, LexError> {
    let start = Start {
        folder: None,
        starters: &[],
        var: &|_| None,
    };
    for script in Script::readings(command)? {
        if plain_cargo_test(&walk(&script, &start)?) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `words` follow a `cargo` word: a `+toolchain`, cargo's own options, then the subcommand and its arguments.
fn runs_plain_tests(words: &[Word]) -> bool {
    let mut k = 0;
    while let Some(word) = words.get(k) {
        let t = word.text.as_str();
        if t == "test" || t == "t" {
            // Up to a `--`: what follows it goes to the test binary (`-- --doc` is a test filter, not cargo's flag).
            let own = words[k + 1..].iter().take_while(|w| w.text != "--");
            return !own
                .into_iter()
                .any(|w| w.text == "--doc" || w.text == "--no-run");
        }
        if !(t.starts_with('+') || (t.starts_with('-') && t.len() > 1)) {
            // Another subcommand (`build`, `nextest`, `clippy`): not a test run.
            return false;
        }
        k += 1;
        if VALUED.contains(&t) {
            k += 1;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The check of the CI files asks what each shell would run, as the hook does.
    #[test]
    fn a_line_that_the_shells_read_differently_is_asked_in_every_reading() {
        for line in ["für=test; cargo $für", "f='test '; cargo $fü"] {
            assert_eq!(runs_plain_cargo_test(line), Ok(true), "{line}");
        }
        assert_eq!(runs_plain_cargo_test("für=build; cargo $für"), Ok(false));
    }

    fn denies(cmd: &str) -> bool {
        crate::rules::try_out::verdict(&NoPlainCargoTest, cmd).is_some()
    }

    #[test]
    fn a_plain_cargo_test_is_refused_however_it_is_written() {
        for line in [
            "cargo test",
            "cargo test --test it worktree::list_clean",
            "cd tools/x && cargo test --test it",
            "cargo t -p x-proc",
            "cargo +1.92.0 test",
            "cargo -C crates test --workspace",
            "cargo --config build.target-dir='/x' test",
            "cargo -Z unstable-options test",
            "CARGO_BUILD_JOBS=2 cargo test -p x",
            "timeout 600 cargo test",
            "env RUST_LOG=debug cargo test",
            "xvfb-run -a cargo test -p x-dialogs",
            "/Users/x/.cargo/bin/cargo test",
            "bash -c 'cargo test'",
            "x=$(cargo test 2>&1)",
            "cargo build && cargo test",
            "cargo test -- --nocapture",
            // after `--` the words go to the test binary: a filter named --doc is not cargo's flag
            "cargo test -- --doc",
            "cargo test --release -p x-store --test bench -- --nocapture",
        ] {
            assert!(denies(line), "{line}");
        }
    }

    #[test]
    fn nextest_doctests_builds_and_other_cargo_commands_are_allowed() {
        for line in [
            "cargo nextest run",
            "cargo nextest run --test it worktree::",
            "cargo test --doc",
            "cargo test --doc -p paddock-testkit",
            "cargo test --no-run --all-features -p paddock-proc",
            "cargo build --tests",
            "cargo clippy --all-targets",
            "cargo --version",
            "git commit -m 'fix: cargo test hung'",
            "grep -rn 'cargo test' docs",
            "echo \"run cargo test\"",
            "cargo nextest run -- test",
        ] {
            assert!(!denies(line), "{line}");
        }
    }
}
