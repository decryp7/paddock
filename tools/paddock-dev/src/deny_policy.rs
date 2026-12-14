//! How a yanked crate is judged by `cargo deny`, by the kind of run (user decision 227, 2026-12-03; ER-22, ER-62).
//!
//! A version yanked from crates.io is not a vulnerability: one yanked crate (pin-project-lite 0.2.17) turned `cargo deny` red on every
//! branch, trial and train with no change in the code. The deny.toml files keep `yanked = "deny"`, the strict policy that every run
//! gets by default, so a release or tag step that never asks this module stays strict (ER-33: nothing here can loosen a run by being
//! skipped). A run that is only a branch, a trial or a train adds cargo-deny's own `--warn yanked`, which makes the same diagnostic
//! a warning. The nightly (a `schedule` event or its `os_full` input) and a tag or release run stay strict.
//!
//! The kind comes from the run's event and ref, never from a machine fact (ER-62), the same signals as
//! [`crate::plan_ci::full_os`] minus `PLAN_APP` (an app's own workflow runs on branches too). `dev ci deny-flags` prints the flags for
//! the CI steps (`cargo deny check ${GITHUB_WORKSPACE:+$("${PADDOCK_DEV:-$GITHUB_WORKSPACE/dev}" ci deny-flags)}`: with no tool the step stays strict); the push
//! hook's deny row calls [`flags`] directly with [`RunKind::Branch`].

use clap::Args;
use std::io::Write;

/// What kind of run is judging the dependencies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunKind {
    /// A branch, a trial, a train or a push to main: a yanked version is a warning.
    Branch,
    /// The nightly and a release or tag run: a yanked version is an error.
    Strict,
}

/// The run's kind from its environment (`GITHUB_EVENT_NAME`, `GITHUB_REF`, the planner's `PLAN_FULL_OS` and `PLAN_RELEASE`).
pub fn run_kind(env: &dyn Fn(&str) -> Option<String>) -> RunKind {
    let set = |k: &str| env(k).is_some_and(|v| v == "true" || v == "1");
    let strict = set("PLAN_FULL_OS")
        || set("PLAN_RELEASE")
        || env("GITHUB_EVENT_NAME").as_deref() == Some("schedule")
        || env("GITHUB_REF").is_some_and(|r| r.starts_with("refs/tags/"));
    if strict { RunKind::Strict } else { RunKind::Branch }
}

/// The `cargo deny check` options this kind adds (cargo-deny's `--warn <lint>`; the lint code of a yanked version is `yanked`).
pub fn flags(kind: RunKind) -> &'static [&'static str] {
    match kind {
        RunKind::Branch => &["--warn", "yanked"],
        RunKind::Strict => &[],
    }
}

/// `dev ci deny-flags`.
#[derive(Args, Debug)]
pub struct DenyFlagsArgs {}

/// Prints the flags of this run's kind on one line (nothing for a strict run) and a `::notice::` naming the kind; always exit 0.
pub fn run(out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let env = |k: &str| std::env::var(k).ok();
    let kind = run_kind(&env);
    let _ = writeln!(out, "{}", flags(kind).join(" "));
    let _ = writeln!(
        err,
        "deny-flags: {} run, a yanked crate is {}",
        if kind == RunKind::Strict {
            "strict (nightly, release or tag)"
        } else {
            "branch"
        },
        if kind == RunKind::Strict { "an error" } else { "a warning" }
    );
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(vars: &[(&str, &str)]) -> RunKind {
        run_kind(&|k: &str| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string()))
    }

    #[test]
    fn a_branch_trial_train_or_main_push_warns_on_a_yanked_crate() {
        for vars in [
            vec![("GITHUB_EVENT_NAME", "push"), ("GITHUB_REF", "refs/heads/feat/x")],
            vec![
                ("GITHUB_EVENT_NAME", "workflow_dispatch"),
                ("GITHUB_REF", "refs/heads/trial/feat/x"),
            ],
            vec![
                ("GITHUB_EVENT_NAME", "workflow_dispatch"),
                ("GITHUB_REF", "refs/heads/train/2026-12-02-au"),
            ],
            vec![("GITHUB_EVENT_NAME", "push"), ("GITHUB_REF", "refs/heads/main")],
            vec![],
        ] {
            assert_eq!(kind(&vars), RunKind::Branch, "{vars:?}");
        }
        assert_eq!(flags(RunKind::Branch), ["--warn", "yanked"]);
    }

    #[test]
    fn the_nightly_a_tag_and_a_release_run_deny_a_yanked_crate() {
        for vars in [
            vec![("GITHUB_EVENT_NAME", "schedule"), ("GITHUB_REF", "refs/heads/main")],
            vec![("GITHUB_EVENT_NAME", "push"), ("GITHUB_REF", "refs/tags/dyno-v1.2.0")],
            vec![("GITHUB_EVENT_NAME", "workflow_dispatch"), ("PLAN_FULL_OS", "true")],
            vec![("GITHUB_EVENT_NAME", "workflow_dispatch"), ("PLAN_RELEASE", "1")],
        ] {
            assert_eq!(kind(&vars), RunKind::Strict, "{vars:?}");
        }
        assert!(flags(RunKind::Strict).is_empty());
    }

    #[test]
    fn positive_control_the_strict_kind_adds_nothing_that_could_loosen_the_run() {
        // The deny.toml files keep `yanked = "deny"`; the strict run adds no option, so whatever skips this module stays strict.
        assert!(flags(RunKind::Strict).iter().all(|f| !f.contains("warn") && *f != "yanked"));
        // And a run whose kind cannot be read as a tag or the nightly is a branch only by the absence of those signals.
        assert_eq!(kind(&[("GITHUB_REF", "refs/tags/v1")]), RunKind::Strict);
        assert_eq!(kind(&[("PLAN_FULL_OS", "false"), ("GITHUB_REF", "refs/heads/x")]), RunKind::Branch);
    }

    #[test]
    fn the_command_prints_the_flags_of_its_environment() {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(run(&mut out, &mut err), 0);
        let text = String::from_utf8(out).unwrap();
        // The process environment decides: a line of flags (branch) or an empty line (strict), never anything else.
        assert!(text == "--warn yanked\n" || text == "\n", "{text:?}");
    }
}
