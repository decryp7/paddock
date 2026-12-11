//! What `cargo deny` checks in CI and how a yanked crate is judged on a push (user decisions 227 and 361; ER-22, ER-62).
//!
//! An advisory or a yanked version is published by someone else: it turned `cargo deny` red on every branch, trial, train and release
//! with no change in the code, in every workspace's leg at once (nine red jobs a night, nightlies 9661, 9901 and 10023). Decision 361 gives
//! advisories one place: the nightly `audit` job (`./dev audit nightly`), which names each advisory, crate and lockfile. Every other
//! `cargo deny` step, the nightly's workspace legs and the release gates included, runs [`LEG_CHECKS`] only: licences, bans, sources.
//! A yanked version is the advisories check's finding, so it is the audit's too; the deny.toml files keep `yanked = "deny"` there.
//!
//! `dev ci deny-flags` prints [`LEG_CHECKS`] for the CI steps (`cargo deny check ${GITHUB_WORKSPACE:+$("${PADDOCK_DEV:-$GITHUB_WORKSPACE/dev}" ci deny-flags)}`:
//! with no tool the step runs every check, advisories included, which can only be stricter, ER-33). The push hook's deny row keeps its own
//! scope ([`crate::pre_push::deny`]: advisories when the push changes what a workspace depends on) and takes [`PUSH_FLAGS`].

use clap::Args;
use std::io::Write;

/// The checks of every CI `cargo deny` step but the nightly audit's.
pub const LEG_CHECKS: [&str; 3] = ["licenses", "bans", "sources"];

/// What the push hook's deny row adds when it does run the advisories: a yanked version is a warning on a push (user decision 227).
pub const PUSH_FLAGS: [&str; 2] = ["--warn", "yanked"];

/// `dev ci deny-flags`.
#[derive(Args, Debug)]
pub struct DenyFlagsArgs {}

/// Prints [`LEG_CHECKS`] on one line and a `::notice::`-free note on standard error; always exit 0.
pub fn run(out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let _ = writeln!(out, "{}", LEG_CHECKS.join(" "));
    let _ = writeln!(
        err,
        "deny-flags: licences, bans and sources only; advisories and yanked crates are the nightly audit's (`./dev audit nightly`, user decision 361)"
    );
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_legs_run_licences_bans_and_sources_and_never_the_advisories() {
        assert_eq!(LEG_CHECKS, ["licenses", "bans", "sources"]);
        assert!(!LEG_CHECKS.contains(&"advisories"));
    }

    #[test]
    fn the_command_prints_the_checks_whatever_the_environment() {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(run(&mut out, &mut err), 0);
        assert_eq!(String::from_utf8(out).unwrap(), "licenses bans sources\n");
        assert!(String::from_utf8(err).unwrap().contains("nightly audit"));
    }

    #[test]
    fn the_push_row_warns_on_a_yanked_crate() {
        assert_eq!(PUSH_FLAGS, ["--warn", "yanked"]);
    }
}
