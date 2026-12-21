//! The train's ER-53 split: the FAST rows run locally first and CI is dispatched; the SLOW rows (the host tests CI runs, `tests <ws>`) can
//! still run by hand (`--set slow`), and a slow failure cancels a run (`./dev ci cancel <run-id>`). A landing (ER-49) needs the complete
//! green CI run on the same commit alone (user decision 550; before it, also a green slow-row record of this Mac).
//!
//! - [`RowSet`] picks the rows of `./dev check --pre-push --set fast|slow|all`.
//! - A slow run still writes a [`SlowRecord`] for the commit it checked (for a person and the member gate; a landing does not read it).
//! - [`landing`] is the one place that turns the CI verdict into a landing; [`landing_with`] adds rule 54.
//!
//! Pure over its inputs; the record's folder is passed in.

use super::exec::{Kind, Row};
use super::gates::Planned;
use crate::ci_runs::rule54::record::Rule54State;
use crate::gate_rows::is_slow;
use clap::ValueEnum;
use serde_json::{Value, json};
use std::path::Path;

/// Which rows of the plan a run takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum RowSet {
    /// Every row (a developer's push, the member gate as before).
    #[default]
    All,
    /// Everything but the slow rows (the rows `gate_rows.rs` marks `slow`) and the merge-check rows. Run first; CI is dispatched
    /// when it is green.
    Fast,
    /// The slow rows: the host tests (`tests <ws>`). Run beside CI after the dispatch.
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
            RowSet::Fast => !is_slow(id_of(p)),
            RowSet::Slow => is_slow(id_of(p)),
            RowSet::Land => true,
        })
        .collect()
}

pub use crate::ci_runs::slow_record::{SlowState, held_rows, passed_rows, read, record_path, start, state_of, write};

/// The verdict word stored for a row.
fn word(row: &Row) -> &'static str {
    match row.kind() {
        Kind::Passed => "passed",
        Kind::Skipped => "skipped",
        Kind::Failed => "failed",
        _ => "not-measured",
    }
}

/// The slow run on `sha` has ended: every slow row with its verdict.
pub fn finish(state: &Path, sha: &str, rows: &[(String, Row)]) -> Result<(), String> {
    let rows: Vec<Value> = rows
        .iter()
        .filter(|(id, _)| is_slow(id))
        .map(|(id, r)| json!({ "id": id, "verdict": word(r) }))
        .collect();
    write(state, sha, &json!({ "sha": sha, "finished": true, "rows": rows }))
}

/// `planned` with each `Run` row whose id is in `held` turned into a skip that names the record `sha`; the other rows as they were.
/// Returns how many rows it turned.
pub fn hold(planned: Vec<Planned>, held: &[String], sha: &str) -> (Vec<Planned>, usize) {
    let mut n = 0;
    let out = planned
        .into_iter()
        .map(|p| match p {
            Planned::Run(g) if is_slow(&g.id) && held.contains(&g.id) => {
                n += 1;
                Planned::Skip {
                    id: g.id,
                    reason: crate::pre_push::skip::SkipReason::NotHere(crate::pre_push::skip::NotHere::SlowHeld(sha.to_string())),
                }
            }
            other => other,
        })
        .collect();
    (out, n)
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

/// Whether a finished slow run asks for the CI run to be cancelled: a failed slow row, and a run id to name (the handle `./dev ci
/// dispatch` printed). Anything else leaves the run alone.
pub fn should_cancel(rows: &[(String, Row)], run: Option<u64>) -> Option<u64> {
    let failed = rows.iter().any(|(id, r)| is_slow(id) && r.kind() == Kind::Failed);
    run.filter(|_| failed)
}

/// After a slow run: when [`should_cancel`] names a run, cancels exactly that run through `cancel` (the real one is `./dev ci cancel`'s
/// [`crate::ci_runs::cancel::cancel_run`]) and returns the line to print; a failed cancel is a `::warning::` (the run keeps going, the
/// row's own failure still refuses the landing).
pub fn cancel_failed_run(
    rows: &[(String, Row)],
    run: Option<u64>,
    cancel: &mut dyn FnMut(u64) -> Result<String, String>,
) -> Option<String> {
    let id = should_cancel(rows, run)?;
    Some(match cancel(id) {
        Ok(line) => format!("pre-push: a slow row failed, so CI run {id} is cancelled: {line}"),
        Err(e) => format!(
            "::warning::pre-push: a slow row failed but CI run {id} could not be cancelled ({e}); cancel it by hand: ./dev ci cancel {id}"
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok() -> Row {
        Row::skipped(crate::pre_push::skip::SkipReason::DocsOnly)
    }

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
        assert_eq!(
            ids(RowSet::Fast),
            ["fmt crates", "conformance-tests", "clippy crates"],
            "conformance-tests is fast, not a `tests` row"
        );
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
            "tests crates, tests tools/paddock-dev and conformance-tests are left out: the landing runs the dev tool's row beside CI (the ER-53 split)"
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

    /// The ER-53 split of 2026-12-21: the dev tool's host tests leave the land set (the landing runs them beside CI as `--set slow`). In the
    /// land set the row is a skip that names the landing, never a pass; in the slow set a planted red row is a Failed row, and the same plan
    /// with the row passing is green, so the red comes from the row and nothing else (ER-33).
    #[test]
    fn the_dev_tools_row_is_a_skip_in_the_land_set_and_red_or_green_in_the_slow_set() {
        use crate::pre_push::exec::{Done, Ending, Exec, Kind, Limits, run_all, test_subject};
        use crate::pre_push::gates::{Gate, gate};
        use crate::pre_push::push_shape::skip_for_landing;
        struct Scripted {
            red: &'static str,
        }
        impl Exec for Scripted {
            fn has_tool(&self, _: &str) -> bool {
                true
            }
            fn run(&self, g: &Gate, _: Limits) -> Result<Done, String> {
                let ok = g.id != self.red;
                Ok(Done {
                    success: ok,
                    how: if ok { "exit 0".into() } else { "exit 101".into() },
                    tail: if ok {
                        String::new()
                    } else {
                        "test result: FAILED. 1 failed".into()
                    },
                    log: None,
                    timing: None,
                    ending: Ending::from_how(if ok { "exit 0" } else { "exit 101" }),
                })
            }
        }
        let plan = || {
            let run = |id: &str| Planned::Run(gate(id.into(), "", "true", &[], 0, String::new()));
            vec![run("fmt crates"), run("tests crates"), run("tests tools/paddock-dev")]
        };
        let kinds = |planned: Vec<Planned>, red: &'static str| -> Vec<(String, Kind)> {
            run_all(&planned, &Scripted { red }, &test_subject())
                .into_iter()
                .map(|(id, r)| (id, r.kind()))
                .collect()
        };
        let land = kinds(skip_for_landing(select(plan(), RowSet::Land)).0, "tests tools/paddock-dev");
        assert!(
            land.contains(&("tests tools/paddock-dev".to_string(), Kind::Skipped)),
            "the land set shows the dev tool's row as skipped: {land:?}"
        );
        let red = kinds(select(plan(), RowSet::Slow), "tests tools/paddock-dev");
        assert!(
            red.contains(&("tests tools/paddock-dev".to_string(), Kind::Failed)),
            "the slow set runs the dev tool's row and it is red: {red:?}"
        );
        let green = kinds(select(plan(), RowSet::Slow), "none");
        assert!(
            green.iter().all(|(_, k)| matches!(k, Kind::Passed | Kind::Skipped)),
            "with the row green nothing is red: {green:?}"
        );
    }

    /// `conformance-tests` is skipped only by `--set land`: `--set fast`, `--set slow` and a developer's push treat it as before, and `goldens`
    /// (which only the nightly runs otherwise) is never left to the landing run.
    #[test]
    fn only_the_land_set_leaves_conformance_tests_to_the_landing_run() {
        use crate::pre_push::gates::gate;
        use crate::pre_push::push_shape::{detached_row, skip_for_landing};
        let run = |id: &str| Planned::Run(gate(id.into(), "", "true", &[], 0, String::new()));
        let plan = || vec![run("conformance-tests"), run("goldens"), run("gates-register")];
        let ids = |p: Vec<Planned>, set| select(p, set).iter().map(|p| id_of(p).to_string()).collect::<Vec<_>>();
        assert_eq!(ids(plan(), RowSet::Fast), ["conformance-tests", "goldens", "gates-register"]);
        assert!(
            ids(plan(), RowSet::Slow).is_empty(),
            "a new slow row would be waited for by the train"
        );
        assert!(!detached_row("conformance-tests"), "a developer's push still runs it");
        let (out, n) = skip_for_landing(select(plan(), RowSet::Land));
        assert_eq!(n, 1);
        let ran: Vec<&str> = out
            .iter()
            .filter_map(|p| if let Planned::Run(g) = p { Some(g.id.as_str()) } else { None })
            .collect();
        assert_eq!(ran, ["goldens", "gates-register"]);
    }

    #[test]
    fn a_slow_run_is_not_held_until_it_finished_on_the_same_commit() {
        let d = tempfile::tempdir().unwrap();
        assert!(matches!(read(d.path(), "abc"), SlowState::NotHeld(w) if w.contains("no slow-row run")));
        start(d.path(), "abc").unwrap();
        assert!(
            matches!(read(d.path(), "abc"), SlowState::NotHeld(w) if w.contains("not finished")),
            "an unfinished run is not held"
        );
        finish(
            d.path(),
            "abc",
            &[
                ("tests crates".into(), Row::skipped(crate::pre_push::skip::SkipReason::DocsOnly)),
                ("fmt crates".into(), ok()),
            ],
        )
        .unwrap();
        assert_eq!(read(d.path(), "abc"), SlowState::Green);
        assert!(
            matches!(read(d.path(), "def"), SlowState::NotHeld(_)),
            "another commit has no record"
        );
        let text = std::fs::read_to_string(record_path(d.path(), "abc")).unwrap();
        assert!(matches!(state_of(&text, "zzz"), SlowState::NotHeld(w) if w.contains("another commit")));
        assert!(
            matches!(state_of("{", "abc"), SlowState::NotHeld(_)),
            "a corrupt record is not held"
        );
    }

    #[test]
    fn a_failed_or_unmeasured_slow_row_is_never_green() {
        let text = |verdict: &str| json!({"sha": "a", "finished": true, "rows": [{"id": "tests crates", "verdict": verdict}]}).to_string();
        assert_eq!(state_of(&text("failed"), "a"), SlowState::Failed(vec!["tests crates".into()]));
        assert!(matches!(state_of(&text("not-measured"), "a"), SlowState::NotHeld(_)));
        assert_eq!(state_of(&text("passed"), "a"), SlowState::Green);
    }

    /// A landing is the CI verdict alone: green lands, red refuses, anything unfinished or unread is "not held" (ER-33). A local slow-row
    /// record is not an input (positive control: `landing` takes none).
    #[test]
    fn landing_is_the_ci_verdict_alone() {
        assert_eq!(landing(&Ci::Green), Landing::Landable);
        assert!(matches!(landing(&Ci::NotMeasured("cancelled".into())), Landing::NotHeld(_)));
        assert!(matches!(landing(&Ci::Red("x".into())), Landing::Refused(_)));
    }

    /// A slow failure cancels the run at once, by its handle, exactly once; a pass or a fast failure never does.
    #[test]
    fn a_slow_failure_cancels_that_run_once_and_nothing_else_does() {
        let failed = Row::failed(
            "tests crates",
            &crate::pre_push::exec::test_subject(),
            "t".into(),
            String::new(),
            "n".into(),
            1.0,
        );
        let mut cancelled: Vec<u64> = Vec::new();
        let mut cancel = |id: u64| {
            cancelled.push(id);
            Ok("cancel sent".to_string())
        };
        let line = cancel_failed_run(&[("tests crates".into(), failed.clone())], Some(9071), &mut cancel).expect("a line");
        assert!(line.contains("9071") && line.contains("cancelled"), "{line}");
        assert!(cancel_failed_run(&[("tests crates".into(), ok())], Some(9071), &mut cancel).is_none());
        assert!(cancel_failed_run(&[("fmt crates".into(), failed.clone())], Some(9071), &mut cancel).is_none());
        assert!(cancel_failed_run(&[("tests crates".into(), failed.clone())], None, &mut cancel).is_none());
        assert_eq!(cancelled, [9071], "one cancel, for the handle given");
        let mut broken = |_: u64| Err::<String, String>("HTTP 502".into());
        let warn = cancel_failed_run(&[("tests crates".into(), failed)], Some(9071), &mut broken).expect("a line");
        assert!(warn.starts_with("::warning::") && warn.contains("./dev ci cancel 9071"), "{warn}");
    }

    #[test]
    fn only_a_failed_slow_row_with_a_run_id_cancels_the_run() {
        let failed = Row::failed(
            "tests crates",
            &crate::pre_push::exec::test_subject(),
            "a test failed".into(),
            String::new(),
            "fix it".into(),
            1.0,
        );
        assert_eq!(should_cancel(&[("tests crates".into(), failed.clone())], Some(9071)), Some(9071));
        assert_eq!(
            should_cancel(&[("tests crates".into(), failed.clone())], None),
            None,
            "no handle, no cancel (never the newest run)"
        );
        assert_eq!(
            should_cancel(&[("fmt crates".into(), failed)], Some(9071)),
            None,
            "a fast row failing is not this command's business"
        );
        assert_eq!(should_cancel(&[("tests crates".into(), ok())], Some(9071)), None);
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

    /// The member gate's reuse (decision 323): only the rows a finished green record says passed are left out; with the reuse deleted
    /// (`hold` not called) every row runs, which is the positive control the member-gate tests rest on.
    #[test]
    fn a_green_record_holds_exactly_its_passed_slow_rows_and_a_red_or_missing_one_holds_none() {
        let d = tempfile::tempdir().unwrap();
        let run = |id: &str| Planned::Run(crate::pre_push::gates::gate(id.into(), "", "true", &[], 0, String::new()));
        let plan = || {
            vec![
                run("fmt crates"),
                run("tests crates"),
                run("tests apps/dyno"),
                run("overlap-tests crates"),
            ]
        };
        let ids = |p: &[Planned]| {
            p.iter()
                .filter(|p| matches!(p, Planned::Run(_)))
                .map(|p| id_of(p).to_string())
                .collect::<Vec<_>>()
        };
        write(
            d.path(),
            "h",
            &json!({"sha": "h", "finished": true, "rows": [{"id": "tests crates", "verdict": "passed"}, {"id": "tests apps/dyno", "verdict": "skipped"}]}),
        )
        .unwrap();
        let held = held_rows(d.path(), "h");
        assert_eq!(held, ["tests crates"]);
        let (out, n) = hold(plan(), &held, "h");
        assert_eq!(n, 1);
        assert_eq!(
            ids(&out),
            ["fmt crates", "tests apps/dyno", "overlap-tests crates"],
            "only the passed slow row is left out"
        );
        // Positive control: without the reuse every row runs.
        assert_eq!(ids(&plan()).len(), 4);
        // Red, unfinished, missing: no row is held.
        write(
            d.path(),
            "r",
            &json!({"sha": "r", "finished": true, "rows": [{"id": "tests crates", "verdict": "failed"}]}),
        )
        .unwrap();
        start(d.path(), "u").unwrap();
        for sha in ["r", "u", "none"] {
            assert!(held_rows(d.path(), sha).is_empty(), "{sha}");
        }
    }
}
