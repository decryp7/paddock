//! C43 (sticky table headers stay above their rows), ported from the JavaScript host (decision 371): the Rust check against the
//! JavaScript check's answers on fixture trees (the cases of the retired `c43-sticky-headers.test.mjs`) and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};
use paddock_dev::check::c43::{Kind, css_blocks, sticky_edges, sticky_kind, sticky_problems, z_value};

fn component(css: &str) -> String {
    format!("@Component({{ selector: 'x-grid', template: `<table></table>`, styles: `{css}` }})\nexport class Grid {{}}\n")
}

#[test]
fn c43_good_rows_at_the_header_level_corners_above_columns_below_waived_panels_specs_and_other_files() {
    let files = [
        (
            "apps/one/app/src/app/grid.ts",
            component(
                "th { position: sticky; top: 0; z-index: 3; background: var(--bg); } td.act { position: sticky; right: 0; z-index: 2; } th.act { position: sticky; top: 0; right: 0; z-index: 4; }",
            ),
        ),
        (
            "apps/one/app/src/app/panel.scss",
            ".panel {\n  /* conformance: not-a-header */\n  position: sticky;\n  top: 8px;\n}\n".to_string(),
        ),
        (
            "apps/one/app/src/app/footer.ts",
            component(".bar { position: sticky; bottom: 0; z-index: 3; }"),
        ),
        ("apps/one/app/src/app/grid.spec.ts", component("th { position: sticky; top: 0; }")),
        ("apps/one/app/e2e/x.ts", component("th { position: sticky; top: 0; }")),
        ("docs/x.css", "th { position: sticky; top: 0; }".to_string()),
        // Two entry points of a shared package are styled apart: one's header does not rank the other's columns.
        (
            "ui/projects/lib/explorer/src/head.ts",
            component(".head { position: sticky; top: 0; z-index: var(--pd-z-table-header); }"),
        ),
        (
            "ui/projects/lib/matrix/src/matrix.ts",
            component("tbody th { position: sticky; inset-inline-start: 0; z-index: 2; }"),
        ),
        (
            "ui/projects/lib/src/table.ts",
            component(
                ".h { position: sticky; top: 0; z-index: var(--pd-z-table-header); } .c { position: sticky; inset-inline-start: 0; z-index: var(--pd-z-table-sticky-column); }",
            ),
        ),
    ];
    let refs: Vec<(&str, &str)> = files.iter().map(|(p, t)| (*p, t.as_str())).collect();
    hold("c43-good", "C43", tree_of(&refs).path());
}

#[test]
fn c43_bad_a_sticky_header_without_a_z_index_is_an_error_on_its_line() {
    let t = component("\n  th { position: sticky; top: 0; background: var(--bg-2); }\n  .muted td { opacity: 0.75; }");
    hold("c43-no-z", "C43", tree_of(&[("apps/one/app/src/app/alerts.ts", &t)]).path());
}

#[test]
fn c43_bad_a_row_below_the_header_level_at_auto_or_at_a_value_that_cannot_be_compared() {
    let t = component(
        ".a { position: sticky; top: 0; z-index: 1; } .b { position: sticky; bottom: 0; z-index: auto; } .c { position: sticky; inset-block-end: 0; z-index: 0; } .d { position: sticky; top: 0; z-index: var(--app-z); }",
    );
    hold("c43-low", "C43", tree_of(&[("apps/one/app/src/app/a.ts", &t)]).path());
}

#[test]
fn c43_bad_a_sticky_column_at_the_headers_z_index_also_across_files_and_a_corner_below_4() {
    let lib = component(
        ".table td.act { position: sticky; right: 0; z-index: 3; } .table th.act { position: sticky; inset: 0 0 auto auto; z-index: 3; }",
    );
    let two = component("td { position: sticky; left: 0; z-index: 5; }");
    let d = tree_of(&[
        (
            "apps/one/app/src/styles.scss",
            ".table {\n  th {\n    position: sticky;\n    top: 0;\n    z-index: 3;\n  }\n}\n",
        ),
        ("apps/one/app/src/app/library.ts", &lib),
        // Another app's columns are compared with its own headers only.
        ("apps/two/app/src/app/x.ts", &two),
    ]);
    hold("c43-columns", "C43", d.path());
}

#[test]
fn c43_css_blocks_keep_nested_declarations_and_interpolations_and_comments_do_not_break_the_parse() {
    let blocks = css_blocks(".t {\n  color: red;\n  th { position: sticky; top: ${HEAD}px; }\n  /* x { */ td { z-index: 1; }\n}");
    let th = blocks.iter().find(|b| b.selector == "th").unwrap();
    assert_eq!(th.line, 3);
    assert_eq!(sticky_kind(&th.body), Some(Kind::Edge));
    let outer = blocks.iter().find(|b| b.selector == ".t").unwrap();
    assert!(!outer.body.contains("sticky"), "the parent does not inherit the nested block");
}

#[test]
fn c43_sticky_edges_kinds_and_z_values() {
    assert_eq!(sticky_kind("position: sticky; inset-block-start: 0"), Some(Kind::Edge));
    assert_eq!(sticky_kind("position: sticky; bottom: 0"), Some(Kind::Edge));
    assert_eq!(sticky_kind("position: sticky; inset-inline-end: 0"), Some(Kind::Side));
    assert_eq!(sticky_kind("position: sticky; top: 0; left: 0"), Some(Kind::Corner));
    assert_eq!(sticky_kind("position: relative; top: 0"), None);
    assert_eq!(sticky_kind("position: sticky"), None);
    assert_eq!(sticky_edges("position: sticky; inset: 0 auto auto auto"), Some((true, false)));
    assert_eq!(sticky_edges("position: sticky; inset: auto 0"), Some((false, true)));
    assert_eq!(sticky_edges("position: sticky; inset: 0"), Some((true, true)));
    assert_eq!(sticky_edges("position: sticky; inset-block: auto 0"), Some((true, false)));
    assert_eq!(sticky_edges("position: sticky; inset-inline: 0 auto"), Some((false, true)));
    assert_eq!(sticky_edges("position: sticky; inset: auto"), None);
    assert_eq!(z_value(Some("3")), Some(3));
    assert_eq!(z_value(Some("var(--pd-z-table-header)")), Some(3));
    assert_eq!(z_value(Some("var(--pd-z-table-corner)")), Some(4));
    assert_eq!(z_value(Some("var(--pd-z-table-sticky-column)")), Some(2));
    assert_eq!(z_value(Some("var(--app-z)")), None);
    assert_eq!(z_value(Some("auto")), None);
    assert_eq!(z_value(None), None);
    // Columns are only ranked against headers whose z-index can be read.
    assert!(sticky_problems(&[("a.ts".to_string(), "td { position: sticky; left: 0; z-index: 9; }".to_string())]).is_empty());
}

#[test]
fn live_c43_tree_run_is_sound() {
    live_tree_sound("C43");
}

/// ER-33: a stylesheet the check lists but cannot read. The JavaScript check read it as empty and passed; the port reports "not measured".
#[cfg(unix)]
#[test]
fn c43_an_unreadable_stylesheet_is_not_measured_where_the_javascript_passed_over_it() {
    crate::ported::blind(
        "c43-blind-source",
        "C43",
        &[("apps/a/src/x.scss", "th { position: sticky; top: 0; }\n")],
        "apps/a/src/x.scss",
        "JS: ctx.read is null, read as '', no sticky rule, clean",
    );
}
