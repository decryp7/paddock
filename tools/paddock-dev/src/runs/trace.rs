//! The trace writer: a [`Timeline`] as the Chrome JSON trace format, which Perfetto opens.
//!
//! Format, read on 2026-12-20 from Perfetto's documentation, "Chrome JSON format" in
//! <https://perfetto.dev/docs/getting-started/other-formats>: the file is a JSON array of event objects; `ts` is in microseconds;
//! the UI shows `X` (complete) events as slices and `M` (metadata) events for process and thread names. In our words: one `X` event
//! per span with `ts` and `dur`, and `M` events `process_name` and `thread_name` that name each group and lane. The page does not
//! give the metadata's layout; this file uses the one Chrome's trace format has always had (`args.name`). Opening a file in the
//! viewer ("Open trace file"): <https://perfetto.dev/docs/visualization/perfetto-ui>. That page does not say whether the viewer
//! sends a trace to a server, so this crate only writes the file and says where the viewer is; it opens and uploads nothing.
//!
//! A span with no data is written as a slice named `not measured: <name>` in the category `not-measured`, with its length and the
//! reason in its arguments, so a gap is never silent.

use super::model::{Measure, Span, Timeline, human};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The official address of the viewer that opens the file.
pub const VIEWER_URL: &str = "https://ui.perfetto.dev";

/// The trace file's text: a JSON array of events, spans in start order, group and lane numbers from the order of first use.
pub fn to_trace_json(t: &Timeline) -> String {
    let mut spans: Vec<&Span> = t.spans.iter().collect();
    spans.sort_by(|a, b| (a.start, a.end, &a.group, &a.lane, &a.name).cmp(&(b.start, b.end, &b.group, &b.lane, &b.name)));
    let mut groups: BTreeMap<&str, u64> = BTreeMap::new();
    let mut lanes: BTreeMap<(&str, &str), u64> = BTreeMap::new();
    for s in &spans {
        let next = groups.len() as u64 + 1;
        groups.entry(&s.group).or_insert(next);
        let next = lanes.keys().filter(|(g, _)| *g == s.group.as_str()).count() as u64 + 1;
        lanes.entry((&s.group, &s.lane)).or_insert(next);
    }
    let mut events: Vec<Value> = Vec::new();
    events.push(json!({"name": "process_name", "ph": "M", "pid": 0, "tid": 0, "args": {"name": t.title}}));
    for (g, pid) in &groups {
        events.push(json!({"name": "process_name", "ph": "M", "pid": pid, "tid": 0, "args": {"name": g}}));
        events.push(json!({"name": "process_sort_index", "ph": "M", "pid": pid, "tid": 0, "args": {"sort_index": pid}}));
    }
    for ((g, l), tid) in &lanes {
        let pid = groups[g];
        events.push(json!({"name": "thread_name", "ph": "M", "pid": pid, "tid": tid, "args": {"name": l}}));
    }
    for s in spans {
        let pid = groups[s.group.as_str()];
        let tid = lanes[&(s.group.as_str(), s.lane.as_str())];
        let mut args = serde_json::Map::new();
        for (k, v) in &s.args {
            args.insert(k.clone(), json!(v));
        }
        if !s.source.is_empty() {
            args.insert("source".into(), json!(s.source));
        }
        if let Some(id) = s.id {
            args.insert("id".into(), json!(id));
        }
        if let Some(p) = s.parent {
            args.insert("parent".into(), json!(p));
        }
        if let Some(o) = &s.outcome {
            args.insert("outcome".into(), json!(o));
        }
        args.insert("length".into(), json!(human(s.duration())));
        let (name, cat) = match &s.measure {
            Measure::Measured => (s.name.clone(), "measured"),
            Measure::NotMeasured(reason) => {
                args.insert("not measured because".into(), json!(reason));
                (format!("not measured: {}", s.name), "not-measured")
            }
        };
        events.push(json!({
            "name": name, "cat": cat, "ph": "X", "ts": s.start, "dur": s.duration(), "pid": pid, "tid": tid, "args": Value::Object(args),
        }));
    }
    Value::Array(events).to_string()
}

/// How to open the file, for the command's last line: the viewer by name and official address, and the file's path. Nothing is
/// opened or uploaded by this program.
pub fn how_to_open(path: &str) -> String {
    format!(
        "Open it in the Perfetto viewer ({VIEWER_URL}): choose \"Open trace file\" and pick {path}. This command opens nothing and uploads nothing; the viewer's own page says whether it sends a file anywhere."
    )
}
