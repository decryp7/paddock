//! The push gate's rows as shared outcomes (ADR 0089 amendment 2026-11-13, WP-T3): each row becomes a `paddock_cli::Outcome` (a
//! pass or findings only through `measure`, with the commit and tree as evidence), the rows fold through the shared
//! `Verdict`, and the whole run gets one outcome of its own, which is what a consumer reads with `Outcome::from_wire` (merge check
//! `--gates`, WP-T5). A person's `--accept-not-measured` is an excuse on a not-measured item, named in the JSON, never a state.
//!
//! The rows keep their own type in [`super::exec`] (they carry the tail and the next step the table prints); this is the boundary
//! where they stop being a status a caller could have set by hand.

use super::exec::{Kind, Row, tool};
use paddock_cli::{CheckId, Finding, Outcome, Reason, Subject, UnixSeconds, Unmeasured, Verdict, measure};

/// One row as an outcome for the shared [`Verdict`], with its next step in the text, and who excused it when a person's override did.
fn row_outcome(id: &str, row: &Row, subject: &Subject) -> (Outcome, Option<String>) {
    let with_next = |r: String| Reason::new(format!("{r}. Next: {}", row.next));
    let outcome = match &row.outcome {
        Outcome::Findings(_) => measure(
            CheckId::new(format!("pre-push:{id}")),
            subject.clone(),
            tool(),
            UnixSeconds::now(),
            || Ok(vec![Finding::failing(format!("{} Next step: {}", row.reason(), row.next))]),
        ),
        Outcome::NotMeasured(_) if row.excused_by.as_deref() == Some(super::ADVISORY) => Outcome::NotMeasured(with_next(format!(
            "{} (advisory at a push: it does not stop the push, decision 340)",
            row.reason()
        ))),
        Outcome::NotMeasured(_) if row.excused_by.is_some() => Outcome::NotMeasured(Reason::new(format!(
            "{} (excused by a person's --accept-not-measured, logged)",
            row.reason()
        ))),
        Outcome::NotMeasured(_) => Outcome::NotMeasured(with_next(row.reason())),
        Outcome::CheckBroken(_) => Outcome::CheckBroken(with_next(row.reason())),
        other => other.clone(),
    };
    let by = if row.kind() == Kind::Accepted {
        row.excused_by.clone()
    } else {
        None
    };
    (outcome, by)
}

/// The rows folded by the shared [`Verdict`] (a scoped run: a gate the change does not reach has nothing to do), and the run's own
/// outcome: findings when a row failed, broken or not measured with the rows named, not applicable when every row was skipped, not measured when no
/// row ran and passed, else a pass for `subject`.
pub fn fold(rows: &[(String, Row)], subject: &Subject) -> (Verdict, Outcome) {
    let items: Vec<(String, Outcome, Option<String>)> = rows
        .iter()
        .map(|(id, r)| {
            let (o, by) = row_outcome(id, r, subject);
            (id.clone(), o, by)
        })
        .collect();
    let verdict = Verdict::scoped(items);
    let named = |pick: fn(&Row) -> bool| {
        rows.iter()
            .filter(|(_, r)| pick(r))
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>()
            .join("; ")
    };
    // Every row skipped: the change reaches no gate, so nothing was checked (not applicable, never a pass).
    if !rows.is_empty() && rows.iter().all(|(_, r)| r.kind() == Kind::Skipped) {
        let run = Outcome::NotApplicable(Reason::new(
            "every gate was skipped: the change reaches none of them, so nothing was checked",
        ));
        return (verdict, run);
    }
    let run = measure(CheckId::new("pre-push"), subject.clone(), tool(), UnixSeconds::now(), || {
        let broken = named(|r| r.kind() == Kind::Broken);
        if !broken.is_empty() {
            return Err(Unmeasured::Broken(Reason::new(format!("a check is broken: {broken}"))));
        }
        let failed = named(|r| r.kind() == Kind::Failed);
        if !failed.is_empty() {
            return Ok(vec![Finding::failing(format!("failed: {failed}"))]);
        }
        let unmeasured = named(|r| r.kind() == Kind::NotMeasured);
        if !unmeasured.is_empty() {
            return Err(Unmeasured::NotMeasured(Reason::new(format!("not measured: {unmeasured}"))));
        }
        if rows.is_empty() {
            return Err(Unmeasured::NotMeasured(Reason::new("no gate was planned or run")));
        }
        // A pass comes only from a gate that ran and passed (ADR 0089): a run of only skipped or excused rows proved nothing.
        if !rows.iter().any(|(_, r)| r.kind() == Kind::Passed) {
            return Err(Unmeasured::NotMeasured(Reason::new(
                "no gate ran and passed: the rows were skipped or excused by a person's --accept-not-measured",
            )));
        }
        // Accepted rows pass the push (the exit is unchanged) but are not proven: the shared verdict names them.
        Ok(Vec::new())
    });
    (verdict, run)
}

/// Whether a run may leave a pass record for a later push: only a clean run, never one that skipped or excused everything, and never
/// one with tests left to CI ([`Row::ci_owned`]): a later push of the commit says so again.
pub fn leaves_record(run: &Outcome, rows: &[(String, Row)]) -> bool {
    matches!(run, Outcome::Clean(_)) && rows.iter().all(|(_, r)| r.ci_owned.is_empty())
}

/// The outcome of a run that found nothing to check (a person's run with nothing changed since the base): not applicable, never a
/// pass, so no consumer can read the exit 0 as "checked this tree".
pub fn nothing_to_check(base: &str) -> Outcome {
    Outcome::NotApplicable(Reason::new(format!("nothing changed since {base}, so there was nothing to check")))
}

/// The outcome of a push that only creates or deletes check-id reservation refs (a blob under `refs/paddock/check-ids/`): no
/// commit, so not applicable, never a pass.
pub fn reservation_push() -> Outcome {
    Outcome::NotApplicable(Reason::new(
        "the push only creates or deletes check-id reservation refs (blobs), so there was no commit to check",
    ))
}

/// The outcome of the push of a gate ref (`gate/*`) made by a slow run already under way for that commit: the run judges the commit, the
/// push sends nothing new, so it is not applicable, never a pass.
pub fn gate_push() -> Outcome {
    Outcome::NotApplicable(Reason::new(
        "the push only sends a gate ref of a slow run already under way for that commit, so there was nothing new to check",
    ))
}

/// The outcome of a push for which git named no ref: nothing is sent, so not applicable, never a pass.
pub fn empty_push() -> Outcome {
    Outcome::NotApplicable(Reason::new(
        "git named no ref, so the push sends nothing and there was nothing to check",
    ))
}

/// The outcome of a push that only deletes refs (git's local sha is all zeros): no commit is sent, so not applicable, never a pass.
pub fn delete_only_push() -> Outcome {
    Outcome::NotApplicable(Reason::new(
        "the push only deletes refs, so no commit was sent and there was nothing to check",
    ))
}

#[cfg(test)]
mod tests {
    use super::super::exec::Done;
    use super::*;
    use paddock_cli::Exit;
    use paddock_cli::outcome::{Sha, TreeId};

    fn subject() -> Subject {
        Subject::Commit {
            sha: Sha::new("a1"),
            tree: TreeId::new("t1"),
        }
    }

    fn passed() -> Row {
        let done = Done {
            success: true,
            how: "exit 0".into(),
            tail: String::new(),
            log: None,
            timing: None,
            ending: crate::pre_push::exec::Ending::Exited,
        };
        Row::from_run("x", &subject(), &done, "", 1.0)
    }

    fn rows(list: Vec<(&str, Row)>) -> Vec<(String, Row)> {
        list.into_iter().map(|(i, r)| (i.to_string(), r)).collect()
    }

    #[test]
    fn all_passed_is_a_pass_with_the_commit_and_tree() {
        let (v, run) = fold(
            &rows(vec![
                ("fmt", passed()),
                ("skip", Row::skipped(crate::pre_push::skip::SkipReason::DocsOnly)),
            ]),
            &subject(),
        );
        assert_eq!(v.exit(), Exit::Ok);
        let j = run.json();
        assert_eq!(j["status"], "clean");
        assert_eq!(j["evidence"]["subject"]["sha"], "a1");
        assert_eq!(j["evidence"]["subject"]["tree"], "t1");
    }

    #[test]
    fn failing_beats_not_measured_and_broken_beats_both_as_in_the_table() {
        let nm = || Row::not_measured("r", "n");
        let failed = || Row::failed("g", &subject(), "c".into(), String::new(), "n".into(), 1.0);
        let broken = || Row::broken("c", "n");
        let all = |list: Vec<(&str, Row)>| fold(&rows(list), &subject());
        assert_eq!(all(vec![("a", nm())]).0.exit(), Exit::NotMeasured);
        assert_eq!(all(vec![("a", nm()), ("b", failed())]).0.exit(), Exit::Findings);
        assert_eq!(all(vec![("a", failed()), ("b", broken())]).0.exit(), Exit::CheckBroken);
        assert_eq!(all(vec![("a", nm())]).1.json()["status"], "not-measured");
        assert_eq!(all(vec![("a", nm()), ("b", failed())]).1.json()["status"], "findings");
        assert_eq!(all(vec![("a", broken())]).1.json()["status"], "check-broken");
    }

    #[test]
    fn an_accepted_row_is_a_named_excuse_and_the_exit_matches_the_table() {
        let mut acc = Row::not_measured("no docker", "n");
        acc.excused_by = Some("alex".into());
        let (v, _) = fold(&rows(vec![("clippy", acc), ("fmt", passed())]), &subject());
        assert_eq!(v.exit(), Exit::Ok);
        assert_eq!(v.json()["outcomes"][0]["override"], "alex");
    }

    /// "Delete the check": a run with no row at all is not measured, never a pass.
    #[test]
    fn no_rows_is_not_measured() {
        let (v, run) = fold(&[], &subject());
        assert_eq!(v.exit(), Exit::NotMeasured);
        assert_eq!(run.json()["status"], "not-measured");
    }

    /// ADR 0089: a pass comes only from a gate that ran and passed; a run of only skipped rows reached nothing.
    #[test]
    fn all_skipped_is_not_applicable_never_a_pass() {
        let (v, run) = fold(
            &rows(vec![
                ("a", Row::skipped(crate::pre_push::skip::SkipReason::DocsOnly)),
                ("b", Row::skipped(crate::pre_push::skip::SkipReason::DocsOnly)),
            ]),
            &subject(),
        );
        assert_eq!(run.json()["status"], "not-applicable");
        assert_eq!(v.exit(), Exit::Ok);
        assert!(!leaves_record(&run, &[]));
    }

    /// A run in which every row was excused by a person's override ran nothing: not measured, and no record.
    #[test]
    fn all_excused_is_not_measured_never_a_pass() {
        let excused = |why: &str| {
            let mut r = Row::not_measured(why, "n");
            r.excused_by = Some("alex".into());
            r
        };
        let (v, run) = fold(&rows(vec![("a", excused("no docker")), ("b", excused("no vm"))]), &subject());
        assert_eq!(run.json()["status"], "not-measured");
        assert_eq!(v.exit(), Exit::Ok);
        assert!(!leaves_record(&run, &[]));
        let (_, run) = fold(
            &rows(vec![
                ("a", excused("no vm")),
                ("b", Row::skipped(crate::pre_push::skip::SkipReason::DocsOnly)),
            ]),
            &subject(),
        );
        assert_eq!(run.json()["status"], "not-measured");
        assert!(!leaves_record(&run, &[]));
    }

    #[test]
    fn a_pass_leaves_a_record() {
        let (_, run) = fold(
            &rows(vec![
                ("fmt", passed()),
                ("skip", Row::skipped(crate::pre_push::skip::SkipReason::DocsOnly)),
            ]),
            &subject(),
        );
        assert!(leaves_record(&run, &[]));
        // The same run with a test left to CI leaves none.
        let mut row = passed();
        row.ci_owned = vec!["p real_browser::opens".into()];
        let rows = rows(vec![("tests crates", row)]);
        let (_, run) = fold(&rows, &subject());
        assert!(matches!(run, Outcome::Clean(_)) && !leaves_record(&run, &rows));
    }

    #[test]
    fn nothing_to_check_is_not_applicable_never_a_pass() {
        assert_eq!(nothing_to_check("origin/main").json()["status"], "not-applicable");
    }

    /// "Delete the check": a run in which no gate was planned or ran is exit 6, never 0.
    #[test]
    fn a_run_with_no_gate_is_not_measured_never_a_pass() {
        let (v, run) = fold(&[], &subject());
        assert_eq!(v.exit(), Exit::NotMeasured);
        assert_eq!(run.json()["status"], "not-measured");
    }
}
