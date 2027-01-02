//! Every type that crosses the wire to a plugin, once with all that may be missing left out and once with everything. postcard has no
//! field names, so a field that is not written (`skip_serializing_if`) shifts all that stands behind it, and only the value without it
//! shows that. Fields and variants are all named here: a new one doesn't compile until it is added.

use debrief_ipc::{Json, RemoteError};
use debrief_plugin_api::annotate::{Annotation, Evidence, EvidenceFilter, FieldMatch, RecordCursor, Severity};
use debrief_plugin_api::config::{ConfigError, Limits};
use debrief_plugin_api::problems::{Problem, ProblemKind};
use debrief_plugin_api::protocol::{
    DocumentDone, FileInfo, HostFileRef, HostRequest, ImportDone, OutputEnd, PluginRequest, ProfileDone, SavedOutput, TailDone,
    TimestampSettings, ToolFail, TransformOut, WireEvent, WireValue, WireViewRecord, WorkFor,
};
use debrief_plugin_api::tools::{FailureReason, ToolTask};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::json;

/// Sends `value` with a mark behind it, as in a list: a shifted field takes the mark away, also when the value stands last.
#[track_caller]
fn crosses<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(value: T) {
    let sent = (value, 77_u32);
    let bytes = debrief_ipc::wire::encode(&sent).unwrap();
    match debrief_ipc::wire::decode::<(T, u32)>(&bytes) {
        Ok(got) => assert_eq!(got, sent),
        Err(why) => panic!("{sent:?}: {why}"),
    }
}

fn event(full: bool) -> WireEvent {
    WireEvent {
        id: 1,
        ts: full.then_some(-5),
        level: 2,
        message: "m".into(),
        template: full.then(|| "t".into()),
        exception: full.then(|| "e".into()),
        fields: if full {
            vec![
                ("null".into(), WireValue::Null),
                ("bool".into(), WireValue::Bool(true)),
                ("int".into(), WireValue::Int(-1)),
                ("uint".into(), WireValue::UInt(u64::MAX)),
                ("float".into(), WireValue::Float(0.5)),
                ("text".into(), WireValue::Text("x".into())),
                ("json".into(), WireValue::Json("[1]".into())),
            ]
        } else {
            vec![]
        },
        line: 3,
        ordinal: full.then_some(9),
        markers: 4,
    }
}

fn problems(full: bool) -> Vec<Problem> {
    vec![Problem {
        kind: ProblemKind::LineNotParsed,
        count: 2,
        sample_lines: if full { vec![3, 4] } else { vec![] },
        detail: full.then(|| "why".into()),
    }]
}

fn annotation(full: bool) -> Annotation {
    Annotation {
        kind: "k".into(),
        from: 1,
        to: 2,
        instance: full.then(|| "i".into()),
        on: full.then(|| FieldMatch {
            field: "f".into(),
            value: "v".into(),
        }),
        label: "l".into(),
        severity: Severity::Info,
        evidence: Evidence {
            text: "t".into(),
            from: full.then_some(1),
            to: full.then_some(2),
            filters: vec![EvidenceFilter {
                field: "f".into(),
                op: "==".into(),
                value: full.then(|| "v".into()),
            }],
        },
    }
}

#[test]
fn planted_wire_skips() {
    every_answer_crosses_the_wire_with_and_without_what_may_be_missing();
}

#[test]
fn every_answer_crosses_the_wire_with_and_without_what_may_be_missing() {
    for full in [false, true] {
        crosses(event(full));
        crosses(WireViewRecord {
            event: event(full),
            source: "s".into(),
            instance: "i".into(),
        });
        crosses(ImportDone {
            skipped: 1,
            problems: problems(full),
        });
        crosses(TailDone {
            supported: full,
            skipped: 1,
            problems: problems(full),
        });
        crosses(ProfileDone { bytes: 1, heap: full });
        crosses(DocumentDone { bytes: 1 });
        crosses(OutputEnd { bytes: 1 });
        crosses(Ok::<_, String>(SavedOutput {
            name: "n".into(),
            bytes: 1,
        }));
        crosses(Err::<Json, _>(ToolFail {
            reason: full.then_some(FailureReason::Denied),
            message: "m".into(),
        }));
        crosses(TransformOut {
            rows: vec![event(full)],
            keep: if full { vec![true] } else { vec![] },
            marks: if full { vec![(0, "k".into())] } else { vec![] },
            notes: if full { vec!["n".into()] } else { vec![] },
        });
        crosses(annotation(full));
        crosses(Err::<(), _>(ConfigError::TooLarge { bytes: 2, max: 1 }));
        crosses(full.then_some((1_i64, 2_i64)));
        crosses(RemoteError {
            code: 1,
            message: "m".into(),
            data: full.then(|| Json(json!({"a": null}))),
        });
    }
}

fn plugin_requests(full: bool) -> Vec<PluginRequest> {
    let (id, name) = (|| std::sync::Arc::<str>::from("id"), || String::from("name"));
    let content = HostFileRef { id: 1, len: 2 };
    let head = || if full { vec![1, 2] } else { vec![] };
    let limits = Limits {
        max_bytes: 1,
        max_depth: 2,
        max_nodes: 3,
    };
    let data_dir = full.then(|| "d".to_string());
    let file = || FileInfo {
        name: name(),
        path: "p".into(),
        date: full.then(|| "2026-10-14".into()),
        timestamps: TimestampSettings {
            formats: if full { vec!["%Y".into()] } else { vec![] },
            zone: "UTC".into(),
            day_first: full.then_some(true),
        },
    };
    use PluginRequest::*;
    vec![
        Manifest,
        Sniff {
            importer: id(),
            file: file(),
            head: head(),
        },
        Import {
            importer: id(),
            file: file(),
            content,
        },
        ImportTail {
            importer: id(),
            file: file(),
            head: content,
            tail: content,
        },
        SniffConfig {
            parser: id(),
            file_name: name(),
            head: "h".into(),
        },
        ParseConfig {
            parser: id(),
            content,
            limits,
        },
        Annotate {
            annotator: id(),
            ticket: 1,
            since: full.then_some(RecordCursor { id: 1, ts: None }),
        },
        Annotate {
            annotator: id(),
            ticket: 1,
            since: Some(RecordCursor { id: 1, ts: Some(2) }),
        },
        Transform {
            transform: id(),
            source_name: name(),
            rows: vec![event(full)],
        },
        ApplySettings { values: Json(json!({})) },
        InvokeTool {
            tool: id(),
            op: name(),
            args: Json(json!({"a": [1]})),
            data_dir: data_dir.clone(),
        },
        StopTask {
            tool: id(),
            task: name(),
            data_dir,
        },
        SniffProfile {
            importer: id(),
            file_name: name(),
            head: head(),
        },
        ImportProfile {
            importer: id(),
            file_name: name(),
            content,
            limits: Json(json!(null)),
        },
        SniffDocument {
            importer: id(),
            file_name: name(),
            head: head(),
        },
        ImportDocument {
            importer: id(),
            file_name: name(),
            content,
            options: Json(json!({})),
        },
        ResymboliseDocument {
            importer: id(),
            document: content,
            options: Json(json!({})),
        },
        PullOutput { stream: 1 },
    ]
}

fn host_requests(full: bool) -> Vec<HostRequest> {
    let work = if full { WorkFor::Call(1) } else { WorkFor::NoCall };
    let (tool, task) = (|| String::from("tool"), || String::from("task"));
    use HostRequest::*;
    vec![
        ReadFile { id: 1, offset: 2, len: 3 },
        ViewSelect {
            ticket: 1,
            filter: Json(json!({})),
            limit: 2,
        },
        ViewInstances { ticket: 1 },
        ViewTimeRange { ticket: 1 },
        TaskStarted {
            work,
            tool: tool(),
            task: ToolTask {
                id: "i".into(),
                label: "l".into(),
                kind: "k".into(),
                stoppable: full,
            },
        },
        TaskProgress {
            tool: tool(),
            task: task(),
            fraction: full.then_some(0.5),
        },
        TaskFinished {
            tool: tool(),
            task: task(),
        },
        InvokeElevated {
            work,
            tool: tool(),
            op: "o".into(),
            args: Json(json!({})),
        },
        SaveOutput {
            work,
            tool: tool(),
            stream: 1,
            folder: "f".into(),
            name: "n".into(),
            max_bytes: 2,
        },
        Log {
            lines: if full { vec!["l".into()] } else { vec![] },
            dropped: 1,
        },
    ]
}

/// The number of a request. A new request has none here, so this file no longer compiles until it stands in the list above too.
fn number_of_plugin_request(r: &PluginRequest) -> usize {
    use PluginRequest::*;
    match r {
        Manifest => 0,
        Sniff { .. } => 1,
        Import { .. } => 2,
        ImportTail { .. } => 3,
        SniffConfig { .. } => 4,
        ParseConfig { .. } => 5,
        Annotate { .. } => 6,
        Transform { .. } => 7,
        ApplySettings { .. } => 8,
        InvokeTool { .. } => 9,
        StopTask { .. } => 10,
        SniffProfile { .. } => 11,
        ImportProfile { .. } => 12,
        SniffDocument { .. } => 13,
        ImportDocument { .. } => 14,
        ResymboliseDocument { .. } => 15,
        PullOutput { .. } => 16,
    }
}

fn number_of_host_request(r: &HostRequest) -> usize {
    use HostRequest::*;
    match r {
        ReadFile { .. } => 0,
        ViewSelect { .. } => 1,
        ViewInstances { .. } => 2,
        ViewTimeRange { .. } => 3,
        TaskStarted { .. } => 4,
        TaskProgress { .. } => 5,
        TaskFinished { .. } => 6,
        InvokeElevated { .. } => 7,
        SaveOutput { .. } => 8,
        Log { .. } => 9,
    }
}

#[test]
fn planted_wire_request() {
    every_request_crosses_the_wire_with_and_without_what_may_be_missing();
}

#[test]
fn every_request_crosses_the_wire_with_and_without_what_may_be_missing() {
    for full in [false, true] {
        let (plugin, host) = (plugin_requests(full), host_requests(full));
        let mut numbers: Vec<usize> = plugin.iter().map(number_of_plugin_request).collect();
        numbers.dedup();
        assert_eq!(numbers, (0..17).collect::<Vec<_>>());
        let numbers: Vec<usize> = host.iter().map(number_of_host_request).collect();
        assert_eq!(numbers, (0..10).collect::<Vec<_>>());
        plugin.into_iter().for_each(crosses);
        host.into_iter().for_each(crosses);
    }
}
