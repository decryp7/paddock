//! Which rows a run takes ([`RowSet`], `./dev check --pre-push --set`), and what makes a commit landable: the complete green CI run on that
//! exact commit ([`landing`], user decision 550) and rule 54 ([`landing_with`]). Pure over its inputs.

use super::gates::Planned;
use crate::ci_runs::rule54::record::Rule54State;
use crate::gate_rows::is_slow;
use clap::ValueEnum;

/// Which rows of the plan a run takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum RowSet {
    /// Every row: the full gate.
    #[default]
    All,
    /// The slow rows: the host tests (`tests <ws>`).
    Slow,
    /// `./dev land`'s push check: the fast rows run, and each slow row is shown as skipped with the reason that the landing CI run runs
    /// the host tests once on the exact commit (ER-8, ER-33), never dropped from the table and never passed. Leaves a pass record of scope `land` (`known::Scope`): it stands for the same commit's
    /// developer push (the same rows) and gives a push to main the rows it passed, and counts as no full-set pass.
    Land,
}

fn id_of(p: &Planned) -> &str {
    match p {
        Planned::Run(g) => &g.id,
        Planned::Skip { id, .. } | Planned::NotMeasured { id, .. } | Planned::Broken { id, .. } => id,
    }
}

/// The rows of `set`, in the planned order.
pub fn select(planned: Vec<Planned>, set: RowSet) -> Vec<Planned> {
    planned
        .into_iter()
        .filter(|p| match set {
            RowSet::All => true,
            RowSet::Slow => is_slow(id_of(p)),
            RowSet::Land => true,
        })
        .collect()
}

/// What CI said about the commit (the `ci verdict --landing` answer, reduced).
#[derive(Debug, Clone, PartialEq)]
pub enum Ci {
    /// A complete green run (or green with fix items, which a landing accepts).
    Green,
    /// Red, or only partial runs (why).
    Red(String),
    /// Not measured: no run, a run still going, a cancelled run, an unreadable list (why).
    NotMeasured(String),
}

/// Whether the commit may land (ER-49).
#[derive(Debug, Clone, PartialEq)]
pub enum Landing {
    /// The complete green CI run on the commit (and rule 54 when it is due).
    Landable,
    /// Something failed (why): fix it.
    Refused(String),
    /// Something is not held (why): wait for it or run it; never a pass (ER-33).
    NotHeld(String),
}

/// The CI verdict as a landing: a landing is judged by the complete green CI run on that exact commit alone (user decision 550); the
/// local slow-row record is no longer read, because CI runs the host tests (`gate_rows::CI_HOMES`) and a row CI does not run stays in
/// the fast set. Red refuses; anything unfinished or unread is "not held".
pub fn landing(ci: &Ci) -> Landing {
    match ci {
        Ci::Red(why) => Landing::Refused(format!("CI is not green: {why}")),
        Ci::NotMeasured(why) => Landing::NotHeld(format!("CI: {why}")),
        Ci::Green => Landing::Landable,
    }
}

/// [`landing`] and rule 54 (user decision 271): when rule 54 applies to the train, its run must be green or accepted on the same commit. A
/// red rule 54 refuses; a missing, unfinished or uncovered one is "not held"; a train it does not apply to is as [`landing`] says.
pub fn landing_with(ci: &Ci, rule54: &Rule54State) -> Landing {
    let base = landing(ci);
    match (&base, rule54) {
        (Landing::Refused(_), _) => base,
        (_, Rule54State::Failed(apps)) => Landing::Refused(format!("rule 54 is red: {}", apps.join(", "))),
        (Landing::NotHeld(_), _) => base,
        (Landing::Landable, Rule54State::NotHeld(why)) => Landing::NotHeld(why.clone()),
        _ => base,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sets_split_the_plan_at_the_host_tests() {
        let skip = |id: &str| Planned::Skip {
            id: id.into(),
            reason: crate::pre_push::skip::SkipReason::DocsOnly,
        };
        let plan = vec![
            skip("fmt crates"),
            skip("tests crates"),
            skip("tests"),
            skip("conformance-tests"),
            skip("clippy crates"),
            skip("tests apps/dyno"),
        ];
        let ids = |set| select(plan.clone(), set).iter().map(|p| id_of(p).to_string()).collect::<Vec<_>>();
        assert_eq!(ids(RowSet::Slow), ["tests crates", "tests", "tests apps/dyno"]);
        assert_eq!(ids(RowSet::All).len(), 6);
        assert_eq!(
            ids(RowSet::Land).len(),
            6,
            "the land set keeps every row in the table; the slow ones are turned into skips after"
        );
    }

    /// `./dev land`'s slim push check (decision 788 b): the fast rows stay runnable, every slow row becomes a skip that names the landing CI
    /// run, and none is dropped from the table or passed (ER-33).
    #[test]
    fn the_land_set_runs_the_fast_rows_and_shows_each_host_test_row_as_skipped_for_the_landing_run() {
        use crate::pre_push::gates::gate;
        use crate::pre_push::push_shape::skip_for_landing;
        use crate::pre_push::skip::{LANDING_CI_PREFIX, NotHere, SkipReason};
        let run = |id: &str| Planned::Run(gate(id.into(), "", "true", &[], 0, String::new()));
        let plan = vec![
            run("fmt crates"),
            run("tests crates"),
            run("tests tools/paddock-dev"),
            run("conformance-tests"),
            run("clippy crates"),
            run("member-audits"),
        ];
        let (out, left_out) = skip_for_landing(select(plan, RowSet::Land));
        assert_eq!(
            left_out, 3,
            "tests crates, tests tools/paddock-dev and conformance-tests are left to the landing CI run (decision 861: the counting run runs the dev tool's whole row)"
        );
        let ran: Vec<&str> = out
            .iter()
            .filter_map(|p| if let Planned::Run(g) = p { Some(g.id.as_str()) } else { None })
            .collect();
        assert_eq!(ran, ["fmt crates", "clippy crates", "member-audits"]);
        for id in ["tests crates", "tests tools/paddock-dev", "conformance-tests"] {
            let p = out
                .iter()
                .find(|p| id_of(p) == id)
                .unwrap_or_else(|| panic!("{id} vanished from the table"));
            let Planned::Skip { reason, .. } = p else {
                panic!("{id} is not a skip: it would read as run or passed")
            };
            assert_eq!(reason, &SkipReason::NotHere(NotHere::LandingCi));
            assert!(reason.text().starts_with(LANDING_CI_PREFIX), "{}", reason.text());
        }
    }

    /// `conformance-tests` is skipped only by `--set land`: `--set slow` and a developer's push treat it as before, and `goldens`
    /// (which only the nightly runs otherwise) is never left to the landing run.
    #[test]
    fn only_the_land_set_leaves_conformance_tests_to_the_landing_run() {
        use crate::pre_push::gates::gate;
        use crate::pre_push::push_shape::{detached_row, skip_for_landing};
        let run = |id: &str| Planned::Run(gate(id.into(), "", "true", &[], 0, String::new()));
        let plan = || vec![run("conformance-tests"), run("goldens"), run("gates-register")];
        let ids = |p: Vec<Planned>, set| select(p, set).iter().map(|p| id_of(p).to_string()).collect::<Vec<_>>();
        assert!(ids(plan(), RowSet::Slow).is_empty(), "none of them is a host test");
        assert!(!detached_row("conformance-tests"), "a developer's push still runs it");
        let (out, n) = skip_for_landing(select(plan(), RowSet::Land));
        assert_eq!(n, 1);
        let ran: Vec<&str> = out
            .iter()
            .filter_map(|p| if let Planned::Run(g) = p { Some(g.id.as_str()) } else { None })
            .collect();
        assert_eq!(ran, ["goldens", "gates-register"]);
    }

    /// A landing is the CI verdict alone: green lands, red refuses, anything unfinished or unread is "not held" (ER-33). A local slow-row
    /// record is not an input (positive control: `landing` takes none).
    #[test]
    fn landing_is_the_ci_verdict_alone() {
        assert_eq!(landing(&Ci::Green), Landing::Landable);
        assert!(matches!(landing(&Ci::NotMeasured("cancelled".into())), Landing::NotHeld(_)));
        assert!(matches!(landing(&Ci::Red("x".into())), Landing::Refused(_)));
    }

    #[test]
    fn rule_54_red_or_missing_stops_a_landing_that_ci_allows() {
        let ci = Ci::Green;
        assert_eq!(landing_with(&ci, &Rule54State::Green), Landing::Landable);
        assert_eq!(
            landing_with(&ci, &Rule54State::NotApplicable),
            Landing::Landable,
            "a train it does not reach"
        );
        assert!(matches!(landing_with(&ci, &Rule54State::Failed(vec!["pitcrew".into()])), Landing::Refused(w) if w.contains("pitcrew")));
        assert!(matches!(landing_with(&ci, &Rule54State::NotHeld("no record".into())), Landing::NotHeld(w) if w == "no record"));
        // Red rule 54 refuses even while CI is still running; a refusal of CI stays a refusal.
        assert!(matches!(
            landing_with(&Ci::NotMeasured("running".into()), &Rule54State::Failed(vec!["a".into()])),
            Landing::Refused(_)
        ));
        assert!(matches!(
            landing_with(&Ci::Red("x".into()), &Rule54State::Green),
            Landing::Refused(_)
        ));
    }
}
