//! `ci landing-held`: the command that answers "may this commit land": the complete green CI run on that exact commit (user decision 550),
//! plus rule 54 and the nightly hold when they apply. It lives with the push gate (gates layer) because the push to main reads it.

use super::train_split::{Ci, Landing, landing_with};
use crate::ci_runs::nightly_hold::Hold;
use crate::ci_runs::{SERVER, dispatch_guards, find_root, landing_verdict, verdict};
use clap::Args;
use paddock_cli::{CliError, Exit, Report};
use std::path::PathBuf;

/// The one answer to "may `sha` land": the CI verdict ([`landing_verdict`]) with rule 54 and the nightly hold. `ci landing-held` and the pre-push guard of pushes to main ([`super::main_guard`]) both read it here (ER-22).
pub fn landing_of(server: &str, repo: &str, workflow: &str, sha: &str, root: &std::path::Path) -> Landing {
    let verdict = landing_verdict(server, repo, workflow, sha, root);
    let landing = landing_from(
        verdict,
        &|run| crate::ci_runs::tested_apps(server, repo, workflow, run),
        &|tested| crate::ci_runs::rule54::landing_state(server, repo, root, sha, tested),
    );
    // A red nightly holds trains (user decision 359): report-only until its first green use is recorded (ER-41).
    let hold = crate::ci_runs::landing_nightly_hold(server, repo, root);
    let register = std::fs::read_to_string(root.join(crate::registers::DISPATCH_GUARDS)).map_err(|e| e.to_string());
    let mode = dispatch_guards::mode_of(register.as_deref().map_err(String::as_str), dispatch_guards::Guard::RedNightly);
    let landing = with_nightly(landing, &hold, &mode, &mut |l| eprintln!("{l}"));
    // The demo installers (decision 930 of 2026-12-23): always blocking, no mode and no recorded first run (ER-41: new checks block from day one).
    let installers = crate::ci_runs::installers::landing_hold(server, repo, root, sha);
    eprintln!("installers: {}", installers.line());
    with_installers(landing, &installers)
}

/// The landing with the installers' hold applied: a red installer refuses a landing that is not its recorded fix, and a state that could not
/// be read or that the daily run left owed leaves the landing not held (ER-33); a refusal for another reason stays that refusal.
pub fn with_installers(landing: Landing, hold: &crate::ci_runs::installers::Hold) -> Landing {
    use crate::ci_runs::installers::Hold;
    match (landing, hold) {
        (Landing::Refused(why), _) => Landing::Refused(why),
        (_, Hold::Refused(why)) => Landing::Refused(why.clone()),
        (Landing::Landable, Hold::NotHeld(why)) => Landing::NotHeld(why.clone()),
        (other, _) => other,
    }
}

/// The CI verdict and rule 54 joined into a landing, with what reads the server and the repository given (so a test can hold each side):
/// red refuses, anything not measured is not held, and green lands only when rule 54 says it applies and holds, or does not apply. The demo
/// installers are not asked of the counting run: they are built after the landing (decision 930 of 2026-12-23) and [`with_installers`] holds a red one.
pub fn landing_from(
    v: verdict::Verdict,
    tested_apps: &dyn Fn(u64) -> std::collections::BTreeSet<String>,
    rule54: &dyn Fn(&std::collections::BTreeSet<String>) -> crate::ci_runs::rule54::record::Rule54State,
) -> Landing {
    let mut tested = std::collections::BTreeSet::new();
    let ci = match v {
        verdict::Verdict::Green { run } | verdict::Verdict::GreenWithFixItems { run, .. } => {
            // The counting run tested the apps the train reaches (user decision 382): an installer-only rule 54 run of them is held.
            tested = tested_apps(run);
            Ci::Green
        }
        verdict::Verdict::Red { reason, .. } => Ci::Red(reason),
        verdict::Verdict::NotMeasured(why) => Ci::NotMeasured(why),
    };
    // Rule 54 (user decision 271): when the train reaches an app with a release workflow, `./dev ci rule54` must have recorded it green or accepted.
    landing_with(&ci, &rule54(&tested))
}

/// The landing with the nightly hold applied (user decision 359). Report-only (ER-41): a hold that is not clear is one `::warning::` line
/// and the landing is unchanged. Blocking: a red job with no fix branch refuses a landing the rest allows, and a nightly that could not be
/// read (or none that ran with the rule) leaves it not held (ER-33); a refusal for another reason stays that refusal.
pub fn with_nightly(landing: Landing, hold: &Hold, mode: &dispatch_guards::Mode, warn: &mut dyn FnMut(&str)) -> Landing {
    if matches!(hold, Hold::Clear(_)) {
        return landing;
    }
    match mode {
        dispatch_guards::Mode::ReportOnly(why) => {
            warn(&format!(
                "::warning::landing hold red-nightly (report-only, ER-41: {why}; it holds nothing yet) would hold: {}",
                hold.line()
            ));
            landing
        }
        dispatch_guards::Mode::Blocking { .. } => match (landing, hold) {
            (Landing::Refused(why), _) => Landing::Refused(why),
            (_, Hold::Held { .. }) => Landing::Refused(hold.line()),
            (Landing::Landable, _) => Landing::NotHeld(hold.line()),
            (other, _) => other,
        },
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
    use dispatch_guards::Mode;
    use std::collections::BTreeSet;

    /// Review (decision 550): the verdict of CI is nearly the only evidence a landing has, so each way it can fail is pinned: mapping a
    /// red, a not-measured verdict or a missing rule 54 to a landing turns one of these red.
    #[test]
    fn a_landing_is_green_ci_and_rule_54_and_nothing_less() {
        let no_apps = |_: u64| BTreeSet::new();
        let applies = |s: Rule54State| move |_: &BTreeSet<String>| s.clone();
        let green = || verdict::Verdict::Green { run: 7 };
        let (not_applicable, missing) = (
            applies(Rule54State::NotApplicable),
            applies(Rule54State::NotHeld("no record".into())),
        );
        assert_eq!(landing_from(green(), &no_apps, &not_applicable), Landing::Landable);
        let fix = verdict::Verdict::GreenWithFixItems { run: 7, items: Vec::new() };
        assert_eq!(
            landing_from(fix, &no_apps, &not_applicable),
            Landing::Landable,
            "FLAKY in untouched code lands"
        );
        let red = verdict::Verdict::Red {
            run: Some(7),
            reason: "job x failed".into(),
        };
        assert!(matches!(landing_from(red, &no_apps, &not_applicable), Landing::Refused(w) if w.contains("job x failed")));
        for v in [
            verdict::Verdict::NotMeasured("the run is cancelled".into()),
            verdict::Verdict::Red {
                run: None,
                reason: "partial".into(),
            },
        ] {
            assert!(
                !matches!(landing_from(v, &no_apps, &not_applicable), Landing::Landable),
                "never landable"
            );
        }
        assert!(matches!(
            landing_from(verdict::Verdict::NotMeasured("x".into()), &no_apps, &not_applicable),
            Landing::NotHeld(_)
        ));
        assert!(matches!(landing_from(green(), &no_apps, &missing), Landing::NotHeld(w) if w == "no record"));
        let red54 = applies(Rule54State::Failed(vec!["shell-demo".into()]));
        assert!(matches!(landing_from(green(), &no_apps, &red54), Landing::Refused(w) if w.contains("shell-demo")));
    }

    /// Decision 930 of 2026-12-23: the demos' installers are built after the landing, so the counting run is judged on CI and rule 54 alone
    /// (a landing no longer rests on a bundles record), and the installers' hold joins it: a red installer refuses a landing that is not its
    /// recorded fix, a state that cannot be read or that the daily run left owed leaves it not held, and another refusal stays.
    #[test]
    fn the_installers_hold_refuses_a_red_line_and_leaves_an_unread_one_not_held() {
        use crate::ci_runs::installers::Hold as Inst;
        let refused = Inst::Refused("the installers are red: run 5".into());
        let unread = Inst::NotHeld("the runs of installers.yml on main cannot be read (HTTP 500)".into());
        let clear = Inst::Clear("the installers are built at c5".into());
        // Positive control: a clear hold changes nothing.
        assert_eq!(with_installers(Landing::Landable, &clear), Landing::Landable);
        assert!(matches!(with_installers(Landing::Landable, &refused), Landing::Refused(w) if w.contains("run 5")));
        // A red installer refuses even a landing that is only not held yet: the refusal is the stronger answer.
        assert!(matches!(with_installers(Landing::NotHeld("slow rows".into()), &refused), Landing::Refused(_)));
        assert!(matches!(with_installers(Landing::Landable, &unread), Landing::NotHeld(w) if w.contains("cannot be read")));
        // Another refusal stays, and another not-held reason stays.
        let red_ci = Landing::Refused("CI is red".into());
        assert_eq!(with_installers(red_ci.clone(), &refused), red_ci);
        assert_eq!(with_installers(red_ci.clone(), &unread), red_ci);
        let slow = Landing::NotHeld("slow rows unfinished".into());
        assert_eq!(with_installers(slow.clone(), &unread), slow);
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

    fn blocking() -> Mode {
        Mode::Blocking { first_green: 1 }
    }

    /// User decision 359: once blocking, a red nightly with a red job that has no fix branch refuses a landing the rest allows, and
    /// names the job, its first error and the commands that release it.
    #[test]
    fn a_red_nightly_with_an_unclaimed_job_refuses_the_landing_once_blocking() {
        let mut lines = Vec::new();
        match with_nightly(Landing::Landable, &held(), &blocking(), &mut |l| lines.push(l.to_string())) {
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
        assert!(lines.is_empty(), "{lines:?}");
        // Positive control: a clear hold changes nothing.
        let clear = Hold::Clear("green".into());
        assert_eq!(with_nightly(Landing::Landable, &clear, &blocking(), &mut |_| {}), Landing::Landable);
    }

    /// Report-only (ER-41): the would-be hold is one warning line and the landing is what the rest says.
    #[test]
    fn report_only_warns_and_holds_nothing() {
        let mut lines = Vec::new();
        let mode = Mode::ReportOnly("no first green use is recorded".into());
        assert_eq!(
            with_nightly(Landing::Landable, &held(), &mode, &mut |l| lines.push(l.to_string())),
            Landing::Landable
        );
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].starts_with("::warning::landing hold red-nightly (report-only") && lines[0].contains("run 10023"),
            "{lines:?}"
        );
    }

    /// An unreadable nightly, or none since the rule landed, is not held once blocking (ER-33), never landable; another refusal stays.
    #[test]
    fn a_nightly_that_cannot_be_read_is_not_held_and_another_refusal_stays() {
        let unread = Hold::NotMeasured("the nightly runs on main cannot be read (HTTP 500)".into());
        match with_nightly(Landing::Landable, &unread, &blocking(), &mut |_| {}) {
            Landing::NotHeld(why) => assert!(why.contains("not measured") && why.contains("HTTP 500"), "{why}"),
            other => panic!("{other:?}"),
        }
        let red_ci = Landing::Refused("CI is red".into());
        assert_eq!(with_nightly(red_ci.clone(), &held(), &blocking(), &mut |_| {}), red_ci);
        let not_held = Landing::NotHeld("slow rows unfinished".into());
        assert_eq!(with_nightly(not_held.clone(), &unread, &blocking(), &mut |_| {}), not_held);
        // A red nightly refuses even a landing that is only not held yet: the refusal is the stronger answer.
        assert!(matches!(
            with_nightly(not_held, &held(), &blocking(), &mut |_| {}),
            Landing::Refused(_)
        ));
    }
}
