//! `ci landing-held`: the command that answers "may this commit land": the complete green CI run on that exact commit (user decision 550),
//! plus rule 54 and the nightly hold when they apply. It lives with the push gate (gates layer) because the push to main reads it.

use super::train_split::{Ci, Landing, landing_with};
use crate::ci_runs::nightly_hold::Hold;
use crate::ci_runs::{SERVER, find_root, landing_verdict, verdict};
use clap::Args;
use paddock_cli::{CliError, Exit, Report};
use std::path::PathBuf;

/// The one answer to "may `sha` land": the CI verdict ([`landing_verdict`]) with rule 54 and the nightly hold. `ci landing-held` and the pre-push guard of pushes to main ([`super::main_guard`]) both read it here (ER-22).
pub fn landing_of(server: &str, repo: &str, workflow: &str, sha: &str, root: &std::path::Path) -> Landing {
    let verdict = landing_verdict(server, repo, workflow, sha, root);
    let landing = landing_from(
        verdict,
        &|run| crate::ci_runs::tested_apps(server, repo, workflow, run),
        &|run| crate::ci_runs::bundles_cover(server, repo, workflow, run, sha, root),
        &|tested| crate::ci_runs::rule54::landing_state(server, repo, root, sha, tested),
    );
    // A red nightly holds trains (user decision 359; blocking, decision 932 of 2026-12-23).
    let hold = crate::ci_runs::landing_nightly_hold(server, repo, root);
    with_nightly(landing, &hold)
}

/// The CI verdict and rule 54 joined into a landing, with what reads the server and the repository given (so a test can hold each side):
/// red refuses, anything not measured is not held, and green lands only when the counting run's bundles record settles the installers it
/// owes (`bundles`, user decision 784 (e): a missing or unreadable record is not held) and rule 54 says it applies and holds, or does not apply.
pub fn landing_from(
    v: verdict::Verdict,
    tested_apps: &dyn Fn(u64) -> std::collections::BTreeSet<String>,
    bundles: &dyn Fn(u64) -> Result<String, String>,
    rule54: &dyn Fn(&std::collections::BTreeSet<String>) -> crate::ci_runs::rule54::record::Rule54State,
) -> Landing {
    let mut tested = std::collections::BTreeSet::new();
    let ci = match v {
        verdict::Verdict::Green { run } | verdict::Verdict::GreenWithFixItems { run, .. } => {
            // The counting run tested the apps the train reaches (user decision 382): an installer-only rule 54 run of them is held.
            tested = tested_apps(run);
            // The installers it owes are in its own record, for this commit: no record, no landing (user decision 784 (e)). Judged before
            // rule 54, so no state exists where neither reads the demos.
            match bundles(run) {
                Ok(notice) if notice.is_empty() => {}
                Ok(notice) => eprintln!("::notice::landing: {notice}"),
                Err(why) => return Landing::NotHeld(format!("the installers: {why}")),
            }
            Ci::Green
        }
        verdict::Verdict::Red { reason, .. } => Ci::Red(reason),
        verdict::Verdict::NotMeasured(why) => Ci::NotMeasured(why),
    };
    // Rule 54 (user decision 271): when the train reaches an app with a release workflow, `./dev ci rule54` must have recorded it green or accepted.
    landing_with(&ci, &rule54(&tested))
}

/// The landing with the nightly hold applied (user decision 359): a red job with no fix recorded refuses a landing the rest allows, and a
/// nightly that could not be read (or none that ran with the rule) leaves it not held (ER-33); a refusal for another reason stays that
/// refusal. Always blocking (decision 932 of 2026-12-23).
pub fn with_nightly(landing: Landing, hold: &Hold) -> Landing {
    if matches!(hold, Hold::Clear(_)) {
        return landing;
    }
    match (landing, hold) {
        (Landing::Refused(why), _) => Landing::Refused(why),
        (_, Hold::Held { .. }) => Landing::Refused(hold.line()),
        (Landing::Landable, _) => Landing::NotHeld(hold.line()),
        (other, _) => other,
    }
}

/// Arguments of `ci landing-held`.
#[derive(Args)]
pub struct LandingHeldArgs {
    /// The full 40-hex commit that is to land.
    #[arg(long)]
    sha: String,
    /// The workflow whose complete green run is needed.
    #[arg(long, default_value = "ci.yml")]
    workflow: String,
    /// The repository.
    #[arg(long, default_value = crate::ci_server::REPO)]
    repo: String,
    /// The Gitea server.
    #[arg(long, default_value = SERVER)]
    server: String,
}

/// `ci landing-held`: ER-49's landing needs the complete green CI run ([`verdict::verdict_landing_at`]) on the same commit. Exit 0
/// landable, 5 refused (CI red), 6 not held (anything unfinished, missing or unread: never a pass, ER-33).
pub fn landing_held(a: &LandingHeldArgs) -> Result<Report, CliError> {
    if a.sha.len() != 40 || !a.sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(CliError::usage(format!("--sha {:?} is not a full 40-hex commit id.", a.sha))
            .with_hint("Pass the whole sha (`git rev-parse HEAD`)."));
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let root = find_root(&cwd).unwrap_or(cwd);
    let landing = landing_of(&a.server, &a.repo, &a.workflow, &a.sha, &root);
    let (exit, text) = match landing {
        Landing::Landable => (
            Exit::Ok,
            format!(
                "{} may land: the complete green CI run, (when it applies) rule 54 and the nightly hold hold on it",
                a.sha
            ),
        ),
        Landing::Refused(why) => (Exit::Findings, format!("{} may not land: {why}", a.sha)),
        Landing::NotHeld(why) => (Exit::NotMeasured, format!("{} is not held for landing: {why}", a.sha)),
    };
    Ok(Report::new(serde_json::json!({ "sha": a.sha, "landable": exit == Exit::Ok }), text).with_exit(exit))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ci_runs::rule54::record::Rule54State;
    use std::collections::BTreeSet;

    /// Review (decision 550): the verdict of CI is nearly the only evidence a landing has, so each way it can fail is pinned: mapping a
    /// red, a not-measured verdict or a missing rule 54 to a landing turns one of these red.
    #[test]
    fn a_landing_is_green_ci_and_rule_54_and_nothing_less() {
        let no_apps = |_: u64| BTreeSet::new();
        let settled = |_: u64| Ok(String::new());
        let applies = |s: Rule54State| move |_: &BTreeSet<String>| s.clone();
        let green = || verdict::Verdict::Green { run: 7 };
        let (not_applicable, missing) = (
            applies(Rule54State::NotApplicable),
            applies(Rule54State::NotHeld("no record".into())),
        );
        assert_eq!(landing_from(green(), &no_apps, &settled, &not_applicable), Landing::Landable);
        let fix = verdict::Verdict::GreenWithFixItems { run: 7, items: Vec::new() };
        assert_eq!(
            landing_from(fix, &no_apps, &settled, &not_applicable),
            Landing::Landable,
            "FLAKY in untouched code lands"
        );
        let red = verdict::Verdict::Red {
            run: Some(7),
            reason: "job x failed".into(),
        };
        assert!(matches!(landing_from(red, &no_apps, &settled, &not_applicable), Landing::Refused(w) if w.contains("job x failed")));
        for v in [
            verdict::Verdict::NotMeasured("the run is cancelled".into()),
            verdict::Verdict::Red {
                run: None,
                reason: "partial".into(),
            },
        ] {
            assert!(
                !matches!(landing_from(v, &no_apps, &settled, &not_applicable), Landing::Landable),
                "never landable"
            );
        }
        assert!(matches!(
            landing_from(verdict::Verdict::NotMeasured("x".into()), &no_apps, &settled, &not_applicable),
            Landing::NotHeld(_)
        ));
        assert!(matches!(landing_from(green(), &no_apps, &settled, &missing), Landing::NotHeld(w) if w == "no record"));
        let red54 = applies(Rule54State::Failed(vec!["shell-demo".into()]));
        assert!(matches!(landing_from(green(), &no_apps, &settled, &red54), Landing::Refused(w) if w.contains("shell-demo")));
    }

    /// User decision 784 (e): the demos' installers are judged by the counting run's own bundles record. A record that is missing, for another
    /// commit or without a leg of a due app leaves the landing not held, whatever rule 54 says; a red run stays refused (its reason is the
    /// stronger answer), and the bundles are not even asked for it.
    #[test]
    fn a_landing_needs_the_counting_runs_bundles_record_to_settle_the_installers() {
        let no_apps = |_: u64| BTreeSet::new();
        let not_applicable = |_: &BTreeSet<String>| Rule54State::NotApplicable;
        let green = || verdict::Verdict::Green { run: 7 };
        let unsettled = |_: u64| Err("run 7: its scope line holds no bundles record, so it settles no installer".to_string());
        match landing_from(green(), &no_apps, &unsettled, &not_applicable) {
            Landing::NotHeld(why) => assert!(why.starts_with("the installers: ") && why.contains("no bundles record"), "{why}"),
            other => panic!("{other:?}"),
        }
        // Positive control: the same run with a settled record lands.
        let settled = |_: u64| Ok(String::new());
        assert_eq!(landing_from(green(), &no_apps, &settled, &not_applicable), Landing::Landable);
        // A nothing-wanted record lands too, and says so (the notice is printed, never silent): the landing is not blocked by a register
        // that wants no installer, but the line shows it.
        let says = |_: u64| Ok("no app is wanted built".to_string());
        assert_eq!(landing_from(green(), &no_apps, &says, &not_applicable), Landing::Landable);
        let asked = std::cell::Cell::new(false);
        let spy = |_: u64| {
            asked.set(true);
            Err("never read".to_string())
        };
        let red = verdict::Verdict::Red {
            run: Some(7),
            reason: "job x failed".into(),
        };
        assert!(matches!(landing_from(red, &no_apps, &spy, &not_applicable), Landing::Refused(_)));
        assert!(!asked.get(), "a red run is refused without reading its installers");
    }

    fn held() -> Hold {
        Hold::Held {
            run: 10023,
            sha: "cc52afb2c08a2c941ef24c95b392ebca52ca8a41".into(),
            jobs: vec![crate::ci_runs::nightly_hold::RedJob {
                job: "crate (windows-latest)".into(),
                error: "error[E0599]: no method named `x`".into(),
            }],
        }
    }

    /// User decision 359: a red nightly with a red job that has no fix branch refuses a landing the rest allows, and
    /// names the job, its first error and the commands that release it.
    #[test]
    fn a_red_nightly_with_an_unclaimed_job_refuses_the_landing_once_blocking() {
        match with_nightly(Landing::Landable, &held()) {
            Landing::Refused(why) => {
                assert!(
                    why.contains("run 10023") && why.contains("crate (windows-latest)") && why.contains("E0599"),
                    "{why}"
                );
                assert!(
                    why.contains("./dev ci nightly-ack") && why.contains("./dev ci fix-items --nightly"),
                    "{why}"
                );
            }
            other => panic!("{other:?}"),
        }
        // Positive control: a clear hold changes nothing.
        let clear = Hold::Clear("green".into());
        assert_eq!(with_nightly(Landing::Landable, &clear), Landing::Landable);
    }

    /// An unreadable nightly, or none since the rule landed, is not held once blocking (ER-33), never landable; another refusal stays.
    #[test]
    fn a_nightly_that_cannot_be_read_is_not_held_and_another_refusal_stays() {
        let unread = Hold::NotMeasured("the nightly runs on main cannot be read (HTTP 500)".into());
        match with_nightly(Landing::Landable, &unread) {
            Landing::NotHeld(why) => assert!(why.contains("not measured") && why.contains("HTTP 500"), "{why}"),
            other => panic!("{other:?}"),
        }
        let red_ci = Landing::Refused("CI is red".into());
        assert_eq!(with_nightly(red_ci.clone(), &held()), red_ci);
        let not_held = Landing::NotHeld("slow rows unfinished".into());
        assert_eq!(with_nightly(not_held.clone(), &unread), not_held);
        // A red nightly refuses even a landing that is only not held yet: the refusal is the stronger answer.
        assert!(matches!(with_nightly(not_held, &held()), Landing::Refused(_)));
    }
}
