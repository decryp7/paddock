use super::super::{gates::Planned, select_rows};

fn rows() -> Vec<Planned> {
    ["lockfile crates", "clippy crates", "fmt"]
        .iter()
        .map(|id| Planned::Skip {
            id: (*id).into(),
            reason: crate::pre_push::skip::SkipReason::DocsOnly,
        })
        .collect()
}

fn ids(p: &[Planned]) -> Vec<String> {
    p.iter()
        .map(|r| match r {
            Planned::Skip { id, .. } => id.clone(),
            other => panic!("{other:?}"),
        })
        .collect()
}

/// Positive control: the same rows with a selector that names them are kept, so the error below is the selection's, not the rows'.
#[test]
fn a_whole_row_name_and_a_first_word_both_select() {
    let got = select_rows(rows(), &["lockfile crates".into()]).unwrap();
    assert_eq!(ids(&got), ["lockfile crates"]);
    let got = select_rows(rows(), &["clippy".into(), "fmt".into()]).unwrap();
    assert_eq!(ids(&got), ["clippy crates", "fmt"]);
    assert_eq!(select_rows(rows(), &[]).unwrap().len(), 3, "no selector keeps every row");
}

/// A docs-only sync tip plans no `clippy` row (nothing reaches a Cargo workspace): the bare kind `clippy` is a known per-workspace row, so
/// it becomes a skip with the reason and the other selected rows still run (train ac: it was "not measured" and the integrator
/// had to pass `--no-static`). A typo, a whole name of an unplanned workspace and an empty plan stay errors.
#[test]
fn a_known_row_kind_that_nothing_reaches_is_a_skip_with_a_reason_and_the_others_still_run() {
    let got = select_rows(rows(), &["fmt".into(), "tests".into(), "overlap-tests".into()]).unwrap();
    let ids: Vec<String> = got
        .iter()
        .map(|r| match r {
            Planned::Skip { id, .. } => id.clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(ids, ["fmt", "tests", "overlap-tests"]);
    let reason = match &got[1] {
        Planned::Skip { reason, .. } => reason.text(),
        _ => unreachable!(),
    };
    assert!(reason.contains("no `tests` row") && reason.contains("nothing"), "{reason}");
    assert!(select_rows(rows(), &["clipy".into()]).is_err(), "a typo is still an error");
    assert!(
        select_rows(rows(), &["clippy nosuch".into()]).is_err(),
        "a whole name that matches nothing is still an error"
    );
}

#[test]
fn a_selection_that_matches_no_row_is_an_error_naming_it_and_the_valid_rows_never_an_empty_pass() {
    let e = select_rows(rows(), &["no such gate".into()]).unwrap_err();
    let shown = e.text();
    assert!(shown.contains("no such gate"), "{shown}");
    for valid in ["lockfile crates", "clippy crates", "fmt"] {
        assert!(shown.contains(valid), "{valid} missing from {shown}");
    }
    assert!(
        select_rows(Vec::new(), &["fmt".into()]).is_err(),
        "no rows at all is also not a pass"
    );
}
