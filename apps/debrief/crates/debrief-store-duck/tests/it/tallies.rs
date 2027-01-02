//! A filter of the timeline is counted once in each segment; after that the picture moves without reading an event.

use crate::common::{store_with, TempDir};
use debrief_core::batch::SourceId;
use debrief_core::ports::timeline::{Bar, BarsOf, BarsReply, BarsState, Counted, LaneOrder, LanesReply, LanesRequest};
use debrief_core::ports::*;
use debrief_core::profile::Profile;
use debrief_store_duck::DuckStore;
use std::io::Write;
use std::path::Path;

/// One event each second, every tenth with the word.
fn lines(from: usize, n: usize) -> String {
    let line = |s: usize| {
        let text = if s.is_multiple_of(10) { "boom" } else { "tick" };
        format!("{{\"@t\":\"2026-10-14T10:{:02}:{:02}Z\",\"@mt\":\"{text} {s}\"}}\n", s / 60, s % 60)
    };
    (from..from + n).map(line).collect()
}

fn append(path: &Path, text: &str) {
    let mut log = std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
    log.write_all(text.as_bytes()).unwrap();
}

fn boom() -> Filter {
    Filter {
        text: "boom".into(),
        ..Filter::default()
    }
}

fn lanes(store: &DuckStore, q: &Filter) -> LanesReply {
    store
        .timeline_lanes(&LanesRequest::first(q.clone(), LaneOrder::Name, 100).unwrap())
        .unwrap()
}

fn bars(store: &DuckStore, q: &Filter, most: u64) -> BarsReply {
    let asked = lanes(store, q).bars(q.clone(), BarsOf::Together, most).unwrap();
    store.timeline_bars(&asked).unwrap()
}

fn sum(bars: &[Bar]) -> u32 {
    bars.iter().flat_map(|b| b.levels).sum()
}

/// Three logs, of which two were followed: several segments.
fn five_segments(name: &str) -> (TempDir, TempDir, DuckStore) {
    let logs = TempDir::new(&format!("{name}-logs"));
    for log in ["a.clef", "b.clef", "c.clef"] {
        append(&logs.0.join(log), &lines(0, 100));
    }
    let dir = TempDir::new(&format!("{name}-store"));
    let (store, _) = store_with(&dir, Profile::default_profile(), std::slice::from_ref(&logs.0)).unwrap();
    while store.bench_sql("SELECT 1 FROM segments").unwrap() < 5 {
        let n = store.summary().unwrap().total;
        append(&logs.0.join("a.clef"), &lines(n, 100));
        // The last line of a log is held back until the next ones come.
        store.append_tail(&[logs.0.join("a.clef")]).unwrap();
        store.append_tail(&[]).unwrap();
    }
    (logs, dir, store)
}

#[test]
fn planted_part_exact() {
    a_filter_is_counted_segment_by_segment_and_says_how_far_it_is();
}

#[test]
fn planted_no_pace() {
    a_filter_is_counted_segment_by_segment_and_says_how_far_it_is();
}

#[test]
fn a_filter_is_counted_segment_by_segment_and_says_how_far_it_is() {
    let (_logs, _dir, store) = five_segments("tally-part");
    let all = store.summary().unwrap().total as u64;
    let segments = store.bench_sql("SELECT 1 FROM segments").unwrap();
    store.set_time_to_count(std::time::Duration::ZERO);
    let (mut seen, mut answers) = (0, 0);
    let last = loop {
        let reply = bars(&store, &boom(), 20);
        let row = &reply.rows[0];
        let found = sum(&row.bars);
        assert!(found >= seen, "a number never goes back");
        seen = found;
        answers += 1;
        match &row.state {
            BarsState::Counting { looked, of } => assert!(*of == all && looked < of, "{looked} of {of}"),
            state => break state.clone(),
        }
        assert!(answers < 100, "each answer gets further");
    };
    assert_eq!(last, BarsState::Exact);
    assert!(answers > 1, "the first answer didn't know it all");
    assert_eq!(u64::from(seen), all / 10);
    assert_eq!(store.segments_tallied(), segments, "each once");
    let list = lanes(&store, &boom());
    assert_eq!(list.counted, Counted::Exact);
    let of = |n: fn(&timeline::LaneHead) -> u64| list.lanes.parts().0.iter().map(n).sum::<u64>();
    assert_eq!((of(|l| l.total), of(|l| l.matched)), (all, all / 10));
}

#[test]
fn planted_recounted() {
    only_what_is_new_is_counted_again();
}

#[test]
fn only_what_is_new_is_counted_again() {
    let (logs, _dir, store) = five_segments("tally-new");
    let q = boom();
    drop(bars(&store, &q, 20));
    let counted = store.segments_tallied();
    for most in [5, 50, 600, 4_000] {
        drop(bars(&store, &q, most));
    }
    // Levels, logs and instances are known of what was counted.
    let source = store.summary().unwrap().sources[0].id;
    for other in [
        Filter {
            levels: vec![debrief_core::model::Level::Information],
            ..q.clone()
        },
        Filter {
            sources: vec![source],
            ..q.clone()
        },
    ] {
        assert!(sum(&bars(&store, &other, 50).rows[0].bars) > 0);
    }
    assert_eq!(store.segments_tallied(), counted, "moved, zoomed and narrowed: no event was read");

    let before = sum(&bars(&store, &q, 20).rows[0].bars);
    append(&logs.0.join("b.clef"), &lines(100, 50));
    store.append_tail(&[logs.0.join("b.clef")]).unwrap();
    store.append_tail(&[]).unwrap();
    assert_eq!(sum(&bars(&store, &q, 20).rows[0].bars), before + 5);
    let after = store.segments_tallied();
    assert!(
        (1..=2).contains(&(after - counted)),
        "only the new segments, not {}",
        after - counted
    );

    store.remove_source(SourceId(source)).unwrap();
    let left = store.summary().unwrap().total as u32;
    assert_eq!(
        sum(&bars(&store, &q, 20).rows[0].bars),
        left / 10,
        "without the log that was removed"
    );
}

/// New logs can come into files with the names of the old ones.
#[test]
fn planted_tallies_stay() {
    a_store_that_was_emptied_counts_anew();
}

#[test]
fn a_store_that_was_emptied_counts_anew() {
    paddock_testkit::only_on_ci!("cleans up folders");
    let (logs, _dir, store) = five_segments("tally-clear");
    assert!(sum(&bars(&store, &boom(), 20).rows[0].bars) > 0);
    store.clear().unwrap();
    let other = logs.0.join("other.clef");
    append(&other, &lines(1, 9));
    store.open(&[other]).unwrap().wait().unwrap();
    assert_eq!(sum(&bars(&store, &boom(), 20).rows[0].bars), 0);
    assert_eq!(sum(&bars(&store, &Filter::default(), 20).rows[0].bars), 9);
}

/// A step that a segment doesn't keep is added up from a finer one.
#[test]
fn planted_missing_step() {
    a_log_without_a_coarser_step_has_all_its_events_in_it();
}

#[test]
fn a_log_without_a_coarser_step_has_all_its_events_in_it() {
    let logs = TempDir::new("tally-thin-logs");
    let line = |n: usize| format!("{{\"@t\":\"2026-10-14T{:02}:{:02}:00Z\",\"@mt\":\"tick\"}}\n", n / 6, n % 6 * 10);
    let text: String = (0..30).map(line).collect();
    append(&logs.0.join("thin.clef"), &text);
    let dir = TempDir::new("tally-thin-store");
    let (store, _) = store_with(&dir, Profile::default_profile(), std::slice::from_ref(&logs.0)).unwrap();
    assert_eq!(store.bench_sql("SELECT 1 FROM counts WHERE step IN (10, 60, 600)").unwrap(), 0);
    for most in [30, 300] {
        let reply = bars(&store, &Filter::default(), most);
        assert!([600_000, 60_000].contains(&reply.step.ms()), "{} ms", reply.step.ms());
        assert_eq!(sum(&reply.rows[0].bars), 30);
    }
}

/// The segments didn't count the new candidate: each is read for it, once, and a log that grows costs its new part only.
#[test]
fn planted_lacking() {
    another_candidate_makes_the_right_lanes_at_once_and_reads_each_segment_once();
}

#[test]
fn planted_uses_read_again() {
    another_candidate_makes_the_right_lanes_at_once_and_reads_each_segment_once();
}

#[test]
fn planted_old_rule() {
    another_candidate_makes_the_right_lanes_at_once_and_reads_each_segment_once();
}

#[test]
fn another_candidate_makes_the_right_lanes_at_once_and_reads_each_segment_once() {
    let logs = TempDir::new("tally-rule-logs");
    let path = logs.0.join("a.clef");
    let line = |n: usize| {
        let tenant = ["north", "south"][n % 2];
        format!(
            "{{\"@t\":\"2026-10-14T10:{:02}:{:02}Z\",\"@mt\":\"tick\",\"Tenant\":\"{tenant}\"}}\n",
            n / 60,
            n % 60
        )
    };
    let lines = |from: usize| (from..from + 100).map(line).collect::<String>();
    append(&path, &lines(0));
    let dir = TempDir::new("tally-rule-store");
    let profile = Profile::default_profile();
    let (store, _) = store_with(&dir, profile.clone(), std::slice::from_ref(&logs.0)).unwrap();
    for from in [100, 200] {
        append(&path, &lines(from));
        store.append_tail(std::slice::from_ref(&path)).unwrap();
        store.append_tail(&[]).unwrap();
    }
    let names = || {
        let list = lanes(&store, &Filter::default());
        let of = |l: &timeline::LaneHead| (l.key.as_str().to_string(), l.total);
        list.lanes.parts().0.iter().map(of).collect::<Vec<_>>()
    };
    assert_eq!(names().len(), 1);
    assert_eq!(store.segments_tallied(), 0, "the segments counted every candidate");

    let mut with_tenant = profile;
    with_tenant.instance.candidates.push("Tenant".into());
    store.set_profile(with_tenant).unwrap().wait().unwrap();
    assert_eq!(names(), [("north".to_string(), 150), ("south".to_string(), 150)]);
    let segments = store.bench_sql("SELECT 1 FROM segments").unwrap();
    let read = store.segments_tallied();
    assert!(
        (1..=2 * segments).contains(&read),
        "{read} of {segments}: for the rule and for the lanes"
    );
    append(&path, &lines(300));
    store.append_tail(std::slice::from_ref(&path)).unwrap();
    store.append_tail(&[]).unwrap();
    assert_eq!(names(), [("north".to_string(), 200), ("south".to_string(), 200)]);
    assert_eq!(store.segments_tallied(), read, "the new segments count it themselves");
}
