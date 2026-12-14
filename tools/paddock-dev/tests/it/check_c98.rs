//! C98 (a temporary opt-out of the read retry ends on time), ported from the JavaScript host (decision 371): the Rust check against the
//! JavaScript check's answers on fixture trees (the cases of the retired `c98-read-retry-optouts.test.mjs`) and on this working tree.
//! Today is the run's own date (`RunOptions::today`), so the dates below sit far from any real one.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};
use paddock_dev::check::c98::{OptOut, temporary_opt_outs};

const STORE: &str = "ui/projects/paddock-ui/shell/x/src/x.store.ts";

fn call(body: &str) -> String {
    format!("export const XStore = signalStore(\n  withState({{}}),\n  withRequestStatus({body}),\n);\n")
}

#[test]
fn c98_reads_the_temporary_opt_outs_of_a_file_with_their_dates_and_lines() {
    let text = format!(
        "{}{}{}",
        call("{ retry: true }"),
        call("{\n    retry: false,\n    kind: 'temporary',\n    why: 'not adopted yet, see the ADR',\n    until: '2026-12-31',\n  }"),
        call("{ retry: false, kind: 'permanent', why: 'one search per query' }")
    );
    assert_eq!(
        temporary_opt_outs(&text),
        [OptOut {
            line: 7,
            until: Some("2026-12-31".into())
        }]
    );
    assert_eq!(
        temporary_opt_outs(&call("{ retry: false, kind: 'temporary', why: 'later' }")),
        [OptOut { line: 3, until: None }]
    );
}

#[test]
fn c98_a_passed_or_missing_date_is_an_error_a_date_to_come_a_permanent_opt_out_and_specs_are_not() {
    let d = tree_of(&[
        (
            STORE,
            &call("{ retry: false, kind: 'temporary', why: 'not adopted yet', until: '2000-01-01' }"),
        ),
        (
            "ui/projects/paddock-ui/live/src/y.store.ts",
            &call("{ retry: false, kind: 'temporary', why: 'not adopted yet' }"),
        ),
        (
            "ui/projects/paddock-ui/view/src/z.store.ts",
            &call("{ retry: false, kind: 'temporary', why: 'not adopted yet', until: '2999-01-01' }"),
        ),
        (
            "ui/projects/paddock-ui/view/src/p.store.ts",
            &call("{ retry: false, kind: 'permanent', why: 'a validation' }"),
        ),
        (
            "ui/projects/paddock-ui/view/src/z.spec.ts",
            &call("{ retry: false, kind: 'temporary', why: 'a fixture', until: '2000-01-01' }"),
        ),
    ]);
    hold("c98-dates", "C98", d.path());
}

#[test]
fn c98_finds_nothing_outside_the_shared_ui() {
    let d = tree_of(&[(
        "apps/demo/app/src/a.store.ts",
        &call("{ retry: false, kind: 'temporary', why: 'x', until: '2000-01-01' }"),
    )]);
    hold("c98-outside", "C98", d.path());
}

#[test]
fn live_c98_tree_run_is_sound() {
    live_tree_sound("C98");
}

/// ER-33: a paddock-ui source the check lists but cannot read. The JavaScript check read it as empty (`ctx.read(file) ?? ''`) and passed;
/// the port reports "not measured".
#[cfg(unix)]
#[test]
fn c98_an_unreadable_source_is_not_measured_where_the_javascript_passed() {
    crate::ported::blind_unreadable(
        "c98-blind-source",
        "C98",
        &[(
            STORE,
            &call("{ retry: false, kind: 'temporary', why: 'not adopted yet', until: '2000-01-01' }"),
        )],
        STORE,
        "JS: ctx.read(file) ?? '' reads it as empty, clean",
    );
}
