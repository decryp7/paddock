//! The number of an event in its file decides its place among events of one time, and the event id among equal numbers.

use crate::common::{test_options, TempDir};
use debrief_core::importers::{BinaryImporter, ImportCtx, Imported, OrdinalKind};
use debrief_core::model::Record;
use debrief_core::ports::page::{Count, PageAnchor};
use debrief_core::ports::{EventView, Filter, Ingest, Query, ReadQuery, ScreenStore};
use debrief_core::workspace::WorkspaceStore;
use debrief_core::{PluginRegistry, Profile, Workspace};
use debrief_store_duck::DuckStore;

/// A made-up event log: after its magic word a line for each event, in the order of the file: number, time in ms or `-`, message.
struct Numbered;

impl BinaryImporter for Numbered {
    fn id(&self) -> &str {
        "numbered"
    }
    fn ordinal(&self) -> OrdinalKind {
        OrdinalKind::RecordNumber
    }
    fn sniff(&self, _: &ImportCtx, head: &[u8]) -> u8 {
        if head.starts_with(b"NUMBERED\0") {
            100
        } else {
            0
        }
    }
    fn import(&self, _: &ImportCtx, bytes: &[u8]) -> anyhow::Result<Imported> {
        let mut out = Imported::default();
        for (place, line) in (1..).zip(std::str::from_utf8(&bytes[9..])?.lines()) {
            let mut parts = line.splitn(3, ' ');
            let mut r = Record::new(place);
            r.ordinal = parts.next().and_then(|n| n.parse().ok());
            r.ts = parts.next().and_then(|t| t.parse().ok());
            r.message = parts.next().unwrap_or_default().into();
            out.records.push(r);
        }
        Ok(out)
    }
}

fn registry() -> PluginRegistry {
    let mut registry = PluginRegistry::new();
    registry.add_binary_importer(Box::new(Numbered));
    registry
}

fn duck(dir: &TempDir) -> DuckStore {
    DuckStore::create_with(&dir.0.join("store"), Profile::default_profile(), registry(), test_options()).unwrap()
}

fn rows(store: &dyn ScreenStore) -> Vec<EventView> {
    store.read(&ReadQuery::first(Filter::default(), 100)).unwrap().rows
}

fn told(rows: &[EventView]) -> Vec<(u64, &str)> {
    rows.iter().map(|r| (r.ordinal, r.message.as_str())).collect()
}

/// An event log goes round: its newest records can stand first in the file. And a log that was cleared counts from 1 again.
const LOG: &str = "NUMBERED\x009 1000 nine\n3 1000 three\n3 1000 three again\n4294967300 1000 large\n8 - eight\n8 - eight again\n5 - five\n5 - five again\n";
const IN_ORDER: [(u64, &str); 8] = [
    (3, "three"),
    (3, "three again"),
    (9, "nine"),
    (4_294_967_300, "large"),
    (5, "five"),
    (5, "five again"),
    (8, "eight"),
    (8, "eight again"),
];

#[test]
fn planted_untimed_edge() {
    record_numbers_order_the_events_and_a_repeated_one_keeps_both();
}

#[test]
fn record_numbers_order_the_events_and_a_repeated_one_keeps_both() {
    let dir = TempDir::new("ordinals");
    let log = dir.0.join("system.numbered");
    std::fs::write(&log, LOG).unwrap();

    let store = duck(&dir);
    store.open(std::slice::from_ref(&log)).unwrap().wait().unwrap();
    assert_eq!(told(&rows(&store)), IN_ORDER);
    store.reload().unwrap().wait().unwrap();
    let all = rows(&store);
    assert_eq!(told(&all), IN_ORDER, "after reading in again");

    // The same order from each event on, in both directions. Without counting, the store walks to the page piece by piece.
    let filter = Filter {
        ql: "message contains e".into(),
        ..Filter::default()
    };
    let order = |descending: bool| -> Vec<_> {
        match descending {
            true => IN_ORDER.iter().rev().copied().collect(),
            false => IN_ORDER.to_vec(),
        }
    };
    for (place, event) in all.iter().enumerate() {
        for filter in [Filter::default(), filter.clone()] {
            for count in [Count::All, Count::RowsOnly] {
                for descending in [false, true] {
                    let mut behind = ReadQuery::first(filter.clone(), 100);
                    behind.page.anchor = PageAnchor::Key(event.key());
                    behind.page.descending = descending;
                    behind.count = count;
                    let page = store.read(&behind).unwrap().rows;
                    let at = if descending { all.len() - 1 - place } else { place };
                    assert_eq!(
                        told(&page),
                        order(descending)[at + 1..],
                        "behind {}, {count:?}, {descending}",
                        event.message
                    );
                }
            }
        }
    }

    let workspace = WorkspaceStore::new(Workspace::with_registry(Profile::default_profile(), registry()).unwrap());
    workspace.open(std::slice::from_ref(&log)).unwrap().wait().unwrap();
    assert_eq!(told(&rows(&workspace)), IN_ORDER, "the store in memory");

    // Such a file is read again as a whole when it has grown.
    std::fs::write(&log, format!("{LOG}6 - six\n")).unwrap();
    let mut grown = IN_ORDER.to_vec();
    grown.insert(6, (6, "six"));
    workspace.refresh(std::slice::from_ref(&log)).unwrap().wait().unwrap();
    assert_eq!(told(&rows(&workspace)), grown, "the store in memory, grown");
    store.refresh(&[log]).unwrap().wait().unwrap();
    assert_eq!(told(&rows(&store)), grown, "grown");
}

#[test]
fn a_record_number_that_is_missing_is_said_and_not_replaced() {
    let dir = TempDir::new("ordinals-missing");
    let log = dir.0.join("system.numbered");
    std::fs::write(&log, "NUMBERED\x001 1000 one\n? 1000 two\n").unwrap();
    let store = duck(&dir);
    let report = store.open(&[log]).unwrap().wait().unwrap();
    let why = format!("{report:?}");
    assert!(why.contains("gave none for event 2"), "{why}");
    assert!(rows(&store).is_empty());
}

/// The rows of a table are counted; the line stays, to open the file there.
#[test]
fn rows_of_a_table_are_numbered_by_their_place() {
    let dir = TempDir::new("ordinals-table");
    let log = dir.0.join("table.csv");
    std::fs::write(
        &log,
        "Time,Level,Message\n2026-10-14 10:00:00,Info,first\n2026-10-14 10:00:00,Error,second\n",
    )
    .unwrap();
    let store = duck(&dir);
    store.open(&[log]).unwrap().wait().unwrap();
    let all = rows(&store);
    assert_eq!(all.iter().map(|r| (r.ordinal, r.line)).collect::<Vec<_>>(), [(1, 2), (2, 3)]);
}
