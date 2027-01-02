//! What `cargo deny` says about an advisory or a yanked version, by the kind of run (user decisions 227, 361 and 569; ER-22, ER-62).
//!
//! An advisory or a yanked version is published by someone else: it turned `cargo deny` red on every branch, trial, train and nightly leg
//! with no change in the code (nine red jobs a night, nightlies 9661, 9901 and 10023). Decision 569: a notice about a dependency already on
//! main is a **warning** on a branch, a trial, a train and a landing, and the nightly leg warns too, because the nightly `audit` job
//! (`./dev audit nightly`) is the one job that turns red for it, naming each advisory, crate and lockfile; a tag or release run keeps every
//! check strict, so an advisory blocks a tag. A change that adds or updates a dependency with an advisory is red at once through `audit compare`
//! in ci.yml's quick job (`./dev audit compare`: the merge base's lockfiles with the same tools, a finding the base lacks, any version of a cargo
//! dependency included, fails); the push hook's deny row ([`crate::pre_push::deny`], [`PUSH_FLAGS`]) exists only for Pitwall.
//! Where that audit runs beside a plain `cargo deny` step, the step leaves the advisories out: they would be asked for twice, and each `cargo deny`
//! that asks fetches the list from GitHub, which turned a run red when the connection failed (run 8654, roadmap 1815). The run says so itself
//! (`PADDOCK_AUDIT_BESIDE`, ci.yml); one that says nothing goes on warning.
//! The deny.toml files keep `yanked = "deny"` and every advisory lint at its strict level: a run that never asks this module stays strict
//! (ER-33: nothing here can loosen a run by being skipped).
//!
//! The kind comes from the run's event and ref, never from a machine fact (ER-62): the planner's `PLAN_RELEASE` or a tag ref is strict,
//! everything else (the nightly included) warns. Each job of ci.yml with a `cargo deny` gets `PLAN_RELEASE` (roadmap 2027).
//! `dev ci deny-flags` prints the flags for the CI steps
//! (`cargo deny check ${GITHUB_WORKSPACE:+$("${PADDOCK_DEV:-$GITHUB_WORKSPACE/dev}" ci deny-flags)}`: with no tool the step stays strict).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::log_text::{or_warn, write_line};
use clap::Args;
use paddock_ci_config::settings::{EnvFn, PADDOCK_AUDIT_BESIDE, Settings};
use std::io::Write;

/// What kind of run is judging the dependencies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunKind {
    /// A branch, a trial, a train, a push to main or the nightly: an advisory or a yanked version is a warning (the nightly audit is red).
    Warn,
    /// The same, with the audit of every lockfile in a job beside it: no question about advisories here.
    Audited,
    /// A tag or a release run: every advisory is an error.
    Strict,
}

/// The run's kind from its environment (`GITHUB_REF`, the planner's `PLAN_RELEASE`, `PADDOCK_AUDIT_BESIDE`).
pub fn run_kind(env: &dyn Fn(&str) -> Option<String>) -> RunKind {
    let release = env("PLAN_RELEASE").is_some_and(|v| v == "true" || v == "1");
    if release || env("GITHUB_REF").is_some_and(|r| r.starts_with("refs/tags/")) {
        RunKind::Strict
    } else if Settings::new(&EnvFn(env)).is_on(PADDOCK_AUDIT_BESIDE) {
        RunKind::Audited
    } else {
        RunKind::Warn
    }
}

/// Left out of every `cargo deny check` of CI: the inclusion graph printed under each finding (one run printed 35,000 lines, 2.5 MB, in a
/// burst that made the server's last log upload take 20 to 60 s). A finding still names its crate and version, the lint and the rule; the
/// graph (who depends on it) is `cargo tree -i <crate>` or a local `cargo deny check` without the flag.
pub const HIDE_INCLUSION_GRAPH: &str = "--hide-inclusion-graph";

/// The checks of cargo-deny without `advisories`. With only these it fetches no list.
pub const OTHER_CHECKS: [&str; 3] = ["licenses", "bans", "sources"];

/// The `cargo deny check` options of this kind: [`HIDE_INCLUSION_GRAPH`] for every kind, cargo-deny's `--warn <lint>` for each
/// advisory lint when an advisory is a warning (a yanked version is `yanked`), and the names of the [`OTHER_CHECKS`] when the audit runs beside it.
pub fn flags(kind: RunKind) -> Vec<&'static str> {
    let more: Vec<&'static str> = match kind {
        RunKind::Warn => ADVISORY_LINTS.iter().flat_map(|l| ["--warn", *l]).collect(),
        RunKind::Audited => OTHER_CHECKS.to_vec(),
        RunKind::Strict => Vec::new(),
    };
    std::iter::once(HIDE_INCLUSION_GRAPH).chain(more).collect()
}

/// The advisory lints of cargo-deny 0.20 (`cargo deny check advisories`). `advisory-not-detected` is an `ignore` entry that nobody needs any more: the list
/// changes outside, so only the audit is red for it too.
pub const ADVISORY_LINTS: [&str; 6] = [
    "vulnerability",
    "unmaintained",
    "unsound",
    "notice",
    "yanked",
    "advisory-not-detected",
];

/// What the push hook's deny row adds when it does run the advisories (Pitwall only): a yanked version is a warning on a push (user decision 227).
pub const PUSH_FLAGS: [&str; 2] = ["--warn", "yanked"];

/// `dev ci deny-flags`.
#[derive(Args, Debug)]
pub struct DenyFlagsArgs {}

/// Prints the flags of this run's kind on one line and a note naming the kind. Exit 0; 1 when the flags could not be written, for somebody who
/// runs this by hand: a workflow has the command inside an argument, where a shell drops the code, and `cargo deny` without flags is strict.
pub fn run(out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let kind = run_kind(&crate::process_env::var);
    if let Err(e) = write_line(out, &flags(kind).join(" ")) {
        or_warn(
            write_line(
                err,
                &format!("::error::deny-flags: the flags could not be written: {e}. Run the step again."),
            ),
            "why there are no flags could not be written",
        );
        return 1;
    }
    let note = format!(
        "deny-flags: {}",
        match kind {
            RunKind::Strict => "strict run (tag or release): an advisory is an error",
            RunKind::Audited =>
                "advisories are left out here; `./dev audit compare` in the job `quick` of this run asks for them, for every lockfile",
            RunKind::Warn => "an advisory is a warning here; the nightly `audit` job is the one that turns red (user decision 569)",
        }
    );
    or_warn(write_line(err, &note), "the note about the kind of this run could not be written");
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(vars: &[(&str, &str)]) -> RunKind {
        run_kind(&|k: &str| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string()))
    }

    /// Flags that are lost are said.
    #[test]
    fn flags_that_could_not_be_written_are_a_failure() {
        let (mut full, mut err) = ([0u8; 0], Vec::new());
        assert_eq!(run(&mut Vec::new(), &mut err), 0, "the control");
        assert_eq!(run(&mut full.as_mut_slice(), &mut err), 1);
        let err = String::from_utf8(err).unwrap();
        assert!(err.contains("the flags could not be written"), "{err}");
    }

    #[test]
    fn a_branch_a_trial_a_train_main_and_the_nightly_warn() {
        for vars in [
            vec![("GITHUB_EVENT_NAME", "push"), ("GITHUB_REF", "refs/heads/feat/x")],
            vec![("GITHUB_REF", "refs/heads/train/2026-12-02-au")],
            vec![("GITHUB_EVENT_NAME", "schedule"), ("GITHUB_REF", "refs/heads/main")],
            vec![("GITHUB_EVENT_NAME", "workflow_dispatch"), ("PLAN_FULL_OS", "true")],
            vec![],
        ] {
            assert_eq!(kind(&vars), RunKind::Warn, "{vars:?}");
        }
    }

    #[test]
    fn a_tag_and_a_release_run_stay_strict() {
        for vars in [
            vec![("GITHUB_EVENT_NAME", "push"), ("GITHUB_REF", "refs/tags/dyno-v1.2.0")],
            vec![("GITHUB_EVENT_NAME", "workflow_dispatch"), ("PLAN_RELEASE", "1")],
        ] {
            assert_eq!(kind(&vars), RunKind::Strict, "{vars:?}");
        }
        // Positive control: a strict run adds no option that could loosen it, only the one that shortens the log.
        assert_eq!(flags(RunKind::Strict), [HIDE_INCLUSION_GRAPH]);
    }

    #[test]
    fn the_warning_kind_warns_every_advisory_lint() {
        let f = flags(RunKind::Warn);
        assert_eq!(f.len(), 1 + 2 * ADVISORY_LINTS.len());
        assert!(f.contains(&HIDE_INCLUSION_GRAPH));
        for lint in ADVISORY_LINTS {
            assert!(f.windows(2).any(|w| w == ["--warn", lint]), "{lint}");
        }
    }

    #[test]
    fn the_push_row_warns_only_on_a_yanked_crate() {
        assert_eq!(PUSH_FLAGS, ["--warn", "yanked"]);
    }
}
