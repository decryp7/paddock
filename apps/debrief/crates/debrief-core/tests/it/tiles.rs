//! Dashboard tiles (`debrief_core::tiles::evaluate`) over the in-memory store ports, on the serilog-clef samples:
//! every tile kind answers from the store, limits and live windows apply, and invalid tiles are typed errors.

use debrief_core::dashboard::{TileCfg, TileData, TileKind, TileRequest, SPARKLINE_POINTS};
use debrief_core::plugin::annotate::{AnnotationDto, AnnotationsRequest};
use debrief_core::ports::{Bounded, Query as _, StoreError};
use debrief_core::query::{Query, Times};
use debrief_core::tiles;
use debrief_core::time_span::TimeSpan;
use debrief_core::workspace::WorkspaceStore;
use debrief_core::{Profile, Workspace};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::OnceLock;

fn store() -> &'static WorkspaceStore {
    static S: OnceLock<WorkspaceStore> = OnceLock::new();
    S.get_or_init(|| {
        let mut ws = Workspace::new(Profile::default_profile()).unwrap();
        ws.open(&[PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/serilog-clef")])
            .unwrap();
        WorkspaceStore::new(ws)
    })
}

fn tile(toml: &str) -> TileCfg {
    toml::from_str(&format!("id = \"t\"\n{toml}")).unwrap()
}

fn no_annotations(_: &AnnotationsRequest) -> Bounded<Vec<AnnotationDto>> {
    Bounded::complete(Vec::new())
}

fn eval(t: TileCfg, query: Query) -> Result<TileData, StoreError> {
    tiles::evaluate(store(), &no_annotations, &TileRequest { tile: t, query })
}

/// What an answer says of the items it leaves out.
fn said<T>(list: &Bounded<Vec<T>>) -> Vec<String> {
    list.cuts().iter().map(|cut| cut.describe()).collect()
}

fn total() -> u64 {
    store().summary().unwrap().total as u64
}

#[test]
fn a_stat_tile_counts_and_draws_a_sparkline_that_adds_up() {
    let TileData::Stat {
        value,
        text,
        label,
        unit,
        sparkline,
    } = eval(
        tile("type = \"stat\"\nquery = \"| stats count()\"\nunit = \"events\""),
        Query::default(),
    )
    .unwrap()
    else {
        panic!("not a stat")
    };
    assert_eq!(value, Some(total() as f64));
    assert_eq!(text, total().to_string());
    assert_eq!(label, "count()");
    assert_eq!(unit.as_deref(), Some("events"));
    assert_eq!(sparkline.len(), SPARKLINE_POINTS);
    // The buckets partition the range: their counts add up to the total.
    let sum: f64 = sparkline.iter().filter_map(|p| p.1).sum();
    assert_eq!(sum, total() as f64);
    assert!(sparkline.windows(2).all(|w| w[0].0 < w[1].0), "bucket starts increase");
}

#[test]
fn a_stat_tile_combines_its_filter_with_the_base_query() {
    let base = Query {
        ql: "level >= error".into(),
        ..Query::default()
    };
    let errors = match eval(tile("type = \"stat\"\nquery = \"| stats count()\""), base.clone()).unwrap() {
        TileData::Stat { value, .. } => value.unwrap(),
        other => panic!("{other:?}"),
    };
    assert!(errors > 0.0 && errors < total() as f64, "{errors}");
    let none = match eval(
        tile("type = \"stat\"\nquery = \"@message = \\\"no such message\\\" | stats count()\""),
        base,
    )
    .unwrap()
    {
        TileData::Stat { value, .. } => value,
        other => panic!("{other:?}"),
    };
    assert_eq!(none, Some(0.0));
}

#[test]
fn planted_tile_cut() {
    a_table_tile_truncates_tables_and_turns_events_into_rows();
}

#[test]
fn a_table_tile_truncates_tables_and_turns_events_into_rows() {
    let TileData::Table { columns, rows: all_levels } = eval(
        tile("type = \"table\"\nquery = \"| stats count() by @level\"\nlimit = 1"),
        Query::default(),
    )
    .unwrap() else {
        panic!("not a table")
    };
    assert_eq!(columns.last().map(String::as_str), Some("count()"));
    assert_eq!(all_levels.parts().0.len(), 1);
    let levels = said(&all_levels);
    assert!(
        levels[0].starts_with("rows: showing the first 1 of ") && levels[0].ends_with("(tiles.rows)"),
        "{levels:?}"
    );

    let TileData::Table { columns, rows: errors } =
        eval(tile("type = \"table\"\nquery = \"level >= error\"\nlimit = 3"), Query::default()).unwrap()
    else {
        panic!("not a table")
    };
    assert_eq!(columns, ["@t", "@level", "@message"]);
    let rows = errors.parts().0;
    assert_eq!(rows.len(), 3);
    assert!(said(&errors)[0].starts_with("rows: showing the first 3 of "), "{errors:?}");
    for r in rows {
        assert!(matches!(r[1].as_str(), Some("Error" | "Fatal")), "{r:?}");
        assert!(r[0].is_number());
    }
}

#[test]
fn chart_top_and_alert_tiles_answer_from_the_store() {
    match eval(
        tile("type = \"chart\"\nvalue = \"count()\"\nby = [\"@level\"]\nstyle = \"bar\""),
        Query::default(),
    )
    .unwrap()
    {
        TileData::Chart { data } => {
            let points: f64 = data.series.parts().0.iter().flat_map(|s| s.points.iter().filter_map(|p| p.1)).sum();
            assert_eq!(points, total() as f64, "the bars add up to the events");
            assert!(data.series.parts().0.len() > 1, "split by level");
        }
        other => panic!("{other:?}"),
    }
    match eval(tile("type = \"top\"\nfield = \"@level\"\nlimit = 2"), Query::default()).unwrap() {
        TileData::Top { facet } => {
            assert!(facet.values.parts().0.len() <= 2 && !facet.values.parts().0.is_empty());
            assert!(
                facet.values.parts().0.windows(2).all(|w| w[0].count >= w[1].count),
                "most frequent first"
            );
        }
        other => panic!("{other:?}"),
    }
    match eval(tile("type = \"alerts\"\nlimit = 1"), Query::default()).unwrap() {
        TileData::Alerts { items } => assert!(items.parts().0.len() <= 1),
        other => panic!("{other:?}"),
    }
}

#[test]
fn annotation_tiles_ask_the_host_for_the_tile_window_and_keep_the_limit() {
    let asked = RefCell::new(Vec::new());
    let annotations = |r: &AnnotationsRequest| {
        asked.borrow_mut().push(r.time);
        let sample = |i: i64| AnnotationDto {
            annotator: "a".into(),
            owner: "p".into(),
            kind: "p/reboot".into(),
            span: TimeSpan::holding(i, i + 1),
            instance: None,
            on: None,
            label: format!("reboot {i}"),
            severity: debrief_core::api::Severity::Info,
            evidence_query: Default::default(),
            run: None,
        };
        Bounded::complete((0..5).map(sample).collect())
    };
    let newest = store().summary().unwrap().to.unwrap();
    let data = tiles::evaluate(
        store(),
        &annotations,
        &TileRequest {
            tile: tile("type = \"annotations\"\nwindow = \"1m\"\nlimit = 2"),
            query: Query::default(),
        },
    )
    .unwrap();
    let TileData::Annotations { items } = data else {
        panic!("not annotations")
    };
    assert_eq!(items.parts().0.len(), 2);
    assert_eq!(said(&items), ["items: showing the first 2 of 5 (tiles.items)"]);
    // The live window became a range ending at the newest event.
    assert_eq!(asked.borrow().as_slice(), [Some(TimeSpan::holding(newest - 60_000, newest))]);
}

#[test]
fn a_live_base_window_resolves_against_the_newest_event() {
    let base = Query {
        time: Times::Live { last_ms: 1 },
        ..Query::default()
    };
    let in_window = match eval(tile("type = \"stat\"\nquery = \"| stats count()\""), base).unwrap() {
        TileData::Stat { value, .. } => value.unwrap(),
        other => panic!("{other:?}"),
    };
    assert!(in_window >= 1.0 && in_window < total() as f64, "{in_window}");
}

#[test]
fn invalid_tiles_are_typed_errors() {
    for (toml, needle) in [
        ("type = \"stat\"\nquery = \"level >= error\"", "stats"),
        ("type = \"stat\"", "needs a query"),
        ("type = \"top\"", "field"),
        ("type = \"chart\"", "chart"),
        ("type = \"chart\"\nvalue = \"count()\"\nstyle = \"pie\"", "style"),
        ("type = \"table\"\nquery = \"where ===\"", "query"),
        ("type = \"stat\"\nquery = \"| stats count()\"\nwindow = \"forever\"", "window"),
    ] {
        match eval(tile(toml), Query::default()) {
            Err(StoreError::Invalid(m)) => assert!(m.contains(needle), "{toml}: {m}"),
            other => panic!("{toml}: {other:?}"),
        }
    }
    let wide = TileCfg {
        w: 99,
        ..tile("type = \"annotations\"")
    };
    assert!(matches!(eval(wide, Query::default()), Err(StoreError::Invalid(_))));
    assert_eq!(TileKind::Stat, tile("type = \"stat\"").kind);
}

#[test]
fn a_chart_tile_can_point_at_a_profile_chart_or_carry_a_title() {
    match eval(tile("type = \"chart\"\nchart = \"events-by-level\""), Query::default()).unwrap() {
        TileData::Chart { data } => {
            assert_eq!(
                data.def.title, "Events per interval by level",
                "the profile chart's own definition is used"
            );
            assert!(!data.series.parts().0.is_empty());
        }
        other => panic!("{other:?}"),
    }
    match eval(tile("type = \"chart\"\ntitle = \"Volume\"\nvalue = \"count()\""), Query::default()).unwrap() {
        TileData::Chart { data } => assert_eq!(data.def.title, "Volume"),
        other => panic!("{other:?}"),
    }
    match eval(tile("type = \"chart\"\nvalue = \"count()\""), Query::default()).unwrap() {
        TileData::Chart { data } => assert_eq!(data.def.title, "t", "an untitled tile is named by its id"),
        other => panic!("{other:?}"),
    }
}
