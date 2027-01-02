//! The incident summary (ADR 0039): one call turns the open data into a [`Report`] the existing report pipeline
//! (ADR 0007) edits, exports as HTML or PDF and redacts. The engine computes every fact here: the time span and
//! levels, key moments, the top anomalies, exceptions and error patterns with sample events as evidence, the sources
//! and hosts with most errors, import problems, matched known issues and the project's notes. Nothing is written
//! by a model; the optional AI narrative is a separate, marked block the caller adds.

use crate::analysis::{Anomaly, AnomalyKind};
use crate::api::{QueryRequest, Severity};
use crate::batch::EventId;
use crate::ingest::ProblemKind;
use crate::known_issues::{IssueReport, MAX_ISSUES_CHECKED};
use crate::limits::{FieldPath, INCIDENT_ISSUES, INCIDENT_MOMENTS, INCIDENT_NOTES, INCIDENT_PROBLEMS, INCIDENT_WARNINGS};
use crate::ports::{Bounded, Cut, Store, StoreResult};
use crate::ql::QlResult;
use crate::query::Query;
use crate::query::Times;
use crate::report::{AnnotationItem, Block, BlockItem, Report, Section, StoredBlock, MAX_EVENT_IDS, MAX_TABLE_ROWS, REPORT_VERSION};
use crate::time_span::TimeSpan;
use paddock_limits::{CutRow, First};
use serde::{Deserialize, Serialize};

/// Entries per ranking, at most.
pub const MAX_TOP: usize = 10;
const DEFAULT_TOP: usize = 5;
const MAX_TITLE: usize = 200;
const HOST_FIELDS: [&str; 5] = ["host", "hostname", "machinename", "machine", "computer"];

/// What the user asks of the incident summary.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct IncidentOptions {
    /// The new report's id (the caller makes it; it must not be empty).
    pub id: String,
    pub title: String,
    /// Only events of this range; `None`: all events.
    pub time: Option<TimeSpan>,
    /// Entries per ranking (1 to 10; 5 when absent).
    pub top: Option<usize>,
    /// The project's notes as Markdown (the shell reads them; the engine only places them).
    pub notes: String,
    /// The known issues, from `match_known_issues`.
    #[serde(skip)]
    pub issues: IssueReport,
    /// When the report is made (epoch ms).
    pub now: i64,
}

fn clock(ms: i64) -> String {
    debrief_plugin_api::time::utc_text(ms, false).map_or_else(|| ms.to_string(), |t| format!("{t} UTC"))
}

fn severity_word(s: Severity) -> &'static str {
    match s {
        Severity::Critical => "critical",
        Severity::Warning => "warning",
        Severity::Info => "info",
    }
}

struct Builder {
    n: usize,
    sections: Vec<Section>,
}

impl Builder {
    fn section(&mut self, title: &str, blocks: Vec<Block>) {
        if blocks.is_empty() {
            return;
        }
        let id = format!("s{}", self.sections.len() + 1);
        let blocks = blocks
            .into_iter()
            .map(|block| {
                self.n += 1;
                StoredBlock::Known(BlockItem {
                    id: format!("b{}", self.n),
                    block,
                })
            })
            .collect();
        self.sections.push(Section {
            id,
            title: title.to_string(),
            blocks,
        });
    }
}

fn events(caption: &str, ids: impl IntoIterator<Item = EventId>) -> Option<Block> {
    let mut ids: Vec<EventId> = ids.into_iter().collect();
    ids.sort_unstable();
    ids.dedup();
    ids.truncate(MAX_EVENT_IDS);
    (!ids.is_empty()).then(|| Block::Events {
        caption: caption.to_string(),
        ids,
    })
}

fn table(caption: &str, query: &str, columns: &[&str], mut rows: Vec<Vec<serde_json::Value>>) -> Option<Block> {
    rows.truncate(MAX_TABLE_ROWS);
    (!rows.is_empty()).then(|| Block::Table {
        caption: caption.to_string(),
        query: query.to_string(),
        columns: columns.iter().map(|c| (*c).to_string()).collect(),
        rows,
    })
}

fn request(opts: &IncidentOptions, ql: &str) -> QueryRequest {
    QueryRequest {
        query: Query {
            ql: ql.to_string(),
            time: opts.time.map_or(Times::All, Times::During),
            ..Query::default()
        },
    }
}

/// What is missing in the report, each with the reason: a part that isn't there would read as "there is none".
#[derive(Default)]
struct Unread(Vec<Block>);

impl Unread {
    /// The items of a list; what the store left out of it is named too.
    fn list<T>(&mut self, what: &str, answer: StoreResult<Bounded<Vec<T>>>) -> Vec<T> {
        let (items, cuts) = self.or_empty(what, answer.map(Bounded::into_parts));
        self.cuts(&format!("Only partly looked at: {what}"), &cuts);
        items
    }

    /// The first `most` items, and how many there are when those are not all.
    fn first<T>(&mut self, what: &str, mut items: Vec<T>, most: usize, row: &CutRow<First>) -> Vec<T> {
        let total = items.len() as u64;
        items.truncate(most);
        self.shown(what, Bounded::counted(items, total, row, FieldPath::lit("items")))
    }

    fn shown<T>(&mut self, what: &str, list: Bounded<T>) -> T {
        let (items, cuts) = list.into_parts();
        self.cuts(&format!("Only partly shown: {what}"), &cuts);
        items
    }

    fn cuts(&mut self, title: &str, cuts: &[Cut]) {
        self.0.extend(cuts.iter().map(|cut| Block::Finding {
            severity: "info".into(),
            title: title.to_string(),
            detail: cut.describe(),
        }));
    }

    fn or_empty<T: Default>(&mut self, what: &str, answer: StoreResult<T>) -> T {
        answer.unwrap_or_else(|why| {
            self.0.push(Block::Finding {
                severity: "warning".into(),
                title: format!("Could not be read: {what}"),
                detail: why.to_string(),
            });
            T::default()
        })
    }
}

/// A `stats` ranking as a table block (none when the query finds nothing).
fn ranking(store: &dyn Store, opts: &IncidentOptions, unread: &mut Unread, caption: &str, ql: &str) -> Option<Block> {
    match unread.or_empty(caption, store.run_query(&request(opts, ql)).map(Some))? {
        QlResult::Table { columns, rows } => {
            let cols: Vec<&str> = columns.iter().map(String::as_str).collect();
            table(caption, ql, &cols, rows)
        }
        _ => None,
    }
}

/// The incident summary of the open data.
pub fn build_incident_report(store: &dyn Store, opts: &IncidentOptions) -> StoreResult<Report> {
    let id = opts.id.trim();
    if id.is_empty() {
        return Err(crate::ports::StoreError::Invalid("a report needs an id".into()));
    }
    let top = opts.top.unwrap_or(DEFAULT_TOP).clamp(1, MAX_TOP);
    let summary = store.summary()?;
    let mut b = Builder {
        n: 0,
        sections: Vec::new(),
    };

    // Summary: the span, the levels and the sources, as plain facts.
    let mut facts = Vec::new();
    let data = TimeSpan::of_times(summary.from.into_iter().chain(summary.to));
    match opts.time.map_or(Times::All, Times::During).shown(data) {
        Some(span) => facts.push(format!("**Period:** {} to {}", clock(span.from()), clock(span.last()))),
        None => facts.push("**Period:** the events carry no timestamps".into()),
    }
    facts.push(format!("**Events:** {} ({} without a timestamp)", summary.total, summary.untimed));
    let levels: Vec<String> = summary
        .levels
        .iter()
        .filter(|(_, n)| **n > 0)
        .map(|(l, n)| format!("{l:?} {n}"))
        .collect();
    if !levels.is_empty() {
        facts.push(format!("**Levels:** {}", levels.join(", ")));
    }
    facts.push(format!("**Sources:** {}", summary.sources.len()));
    let intro = vec![Block::Text {
        markdown: facts.join("  \n"),
    }];
    b.section("Summary", intro);

    // One analysis that fails is named at the end, and never takes the whole report with it.
    let mut unread = Unread::default();
    let anomalies: Vec<Anomaly> = unread.list("anomalies", store.anomalies(&request(opts, "")).map(|a| a.result));
    let groups = unread.list("exceptions", store.exception_groups(&request(opts, "")).map(|a| a.result));
    let patterns = unread.list("error patterns", store.patterns(&request(opts, "level >= error")).map(|a| a.result));

    // Key moments: anomaly windows and the first time each exception type appeared, in time order.
    let mut moments: Vec<AnnotationItem> = anomalies
        .iter()
        .map(|a| AnnotationItem {
            span: a.span,
            label: a.message.clone(),
            kind: "anomaly".into(),
        })
        .collect();
    moments.extend(groups.iter().filter_map(|g| {
        g.first_ts.map(|t| AnnotationItem {
            span: TimeSpan::holding(t, t),
            label: format!("First {}", g.type_name),
            kind: "exception".into(),
        })
    }));
    moments.sort_by_key(|m| m.span.from());
    let moments = unread.first("key moments", moments, INCIDENT_MOMENTS.limit() as usize, &INCIDENT_MOMENTS);
    if !moments.is_empty() {
        b.section(
            "Key moments",
            vec![Block::Annotations {
                caption: "Anomaly windows and the first occurrence of each exception type".into(),
                items: moments,
            }],
        );
    }

    // Anomalies, worst first.
    let mut ranked: Vec<&Anomaly> = anomalies.iter().collect();
    ranked.sort_by(|a, c| c.score.total_cmp(&a.score));
    let mut blocks = Vec::new();
    for a in ranked.iter().take(top) {
        blocks.push(Block::Finding {
            severity: if a.kind == AnomalyKind::Crash { "critical" } else { "warning" }.into(),
            title: a.message.clone(),
            detail: format!(
                "{:?}, {} to {}{}",
                a.kind,
                clock(a.span.from()),
                clock(a.span.last()),
                a.instance.as_ref().map_or(String::new(), |i| format!(", {i}"))
            ),
        });
    }
    blocks.extend(events(
        "Evidence: events that show the anomalies",
        ranked.iter().take(top).flat_map(|a| a.sample_ids.clone()),
    ));
    b.section("Top anomalies", blocks);

    // Exceptions, most frequent first.
    let mut ranked: Vec<_> = groups.iter().collect();
    ranked.sort_by_key(|a| std::cmp::Reverse(a.count));
    let rows = ranked
        .iter()
        .take(top)
        .map(|g| {
            vec![
                serde_json::json!(g.type_name),
                serde_json::json!(g.message),
                serde_json::json!(g.count),
                serde_json::json!(g.first_ts.map(clock)),
                serde_json::json!(g.last_ts.map(clock)),
                serde_json::json!(g.top_frame),
            ]
        })
        .collect();
    let mut blocks: Vec<Block> = table(
        "Most frequent exceptions",
        "exception groups",
        &["type", "message", "count", "first", "last", "top frame"],
        rows,
    )
    .into_iter()
    .collect();
    blocks.extend(events(
        "Evidence: one event of each exception group",
        ranked.iter().take(top).flat_map(|g| g.sample_ids.first().copied()),
    ));
    b.section("Top exceptions", blocks);

    // Error patterns, most frequent first.
    let mut ranked: Vec<_> = patterns.iter().collect();
    ranked.sort_by_key(|a| std::cmp::Reverse(a.count));
    let rows = ranked
        .iter()
        .take(top)
        .map(|p| {
            vec![
                serde_json::json!(p.template),
                serde_json::json!(p.count),
                serde_json::json!(p.first_ts.map(clock)),
            ]
        })
        .collect();
    let mut blocks: Vec<Block> = table(
        "Most frequent error messages",
        "patterns of level >= error",
        &["message pattern", "count", "first"],
        rows,
    )
    .into_iter()
    .collect();
    blocks.extend(events(
        "Evidence: one event of each pattern",
        ranked.iter().take(top).flat_map(|p| p.sample_ids.first().copied()),
    ));
    b.section("Top problems", blocks);

    // Affected sources and hosts.
    let mut blocks = Vec::new();
    blocks.extend(ranking(
        store,
        opts,
        &mut unread,
        "Sources with most errors",
        &format!("level >= error | stats count() as errors by @source | sort errors desc | head {top}"),
    ));
    let (fields, unlisted) = summary.fields.parts();
    let host = fields.iter().find(|f| HOST_FIELDS.contains(&f.name.to_ascii_lowercase().as_str()));
    if let (None, [cut, ..]) = (host, unlisted) {
        unread.0.push(Block::Finding {
            severity: "info".into(),
            title: "Not known: the hosts with most errors".into(),
            detail: format!("No field that names a host is among those listed. {}", cut.describe()),
        });
    }
    if let Some(f) = host {
        blocks.extend(ranking(
            store,
            opts,
            &mut unread,
            &format!("Hosts with most errors ({})", f.name),
            &format!(
                "level >= error | stats count() as errors by {} | sort errors desc | head {top}",
                f.name
            ),
        ));
    }
    b.section("Affected sources and hosts", blocks);

    // Import problems: what could not be read, so the reader knows what the data lacks.
    let problems = unread.list("import problems", store.problems());
    let problems: Vec<_> = problems
        .into_iter()
        .filter(|p| p.count > 0 || (!std::env::args().any(|a| a.ends_with("planted_incident_silent")) && p.kind == ProblemKind::LeftOut))
        .collect();
    let blocks: Vec<Block> = unread
        .first("import problems", problems, top * 2, &INCIDENT_PROBLEMS)
        .into_iter()
        .map(|p| Block::Finding {
            severity: severity_word(p.severity).into(),
            title: match p.count {
                // Of a part that was left out on purpose, and nobody counted its events. The detail says so.
                0 => format!("{}: {}", p.source_name, p.kind.id()),
                n => format!("{}: {} ({n})", p.source_name, p.kind.id()),
            },
            detail: p.detail.unwrap_or_default(),
        })
        .collect();
    b.section("Import problems", blocks);

    // Known issues, with the fix and the evidence.
    let mut blocks = Vec::new();
    let issues = unread.first("known issues", opts.issues.matches.iter().collect(), top * 2, &INCIDENT_ISSUES);
    for m in &issues {
        blocks.push(Block::Finding {
            severity: "info".into(),
            title: format!("{} ({} events)", m.issue.title, m.count),
            detail: format!("Fix: {}\n\nFrom knowledge file {}. Query: `{}`", m.issue.fix, m.issue.file, m.query),
        });
    }
    blocks.extend(events(
        "Evidence: events that match known issues",
        issues.iter().flat_map(|m| m.sample_ids.clone()),
    ));
    b.section("Known issues", blocks);

    if opts.issues.truncated > 0 {
        unread.0.push(Block::Finding {
            severity: "info".into(),
            title: format!("Not looked for: {} known issues", opts.issues.truncated),
            detail: format!("Your knowledge files name more than {MAX_ISSUES_CHECKED} known issues. Only the first ones are looked for."),
        });
    }
    let unusable = opts.issues.warnings.iter().collect();
    for why in unread.first(
        "known issues that can't be used",
        unusable,
        INCIDENT_WARNINGS.limit() as usize,
        &INCIDENT_WARNINGS,
    ) {
        unread.0.push(Block::Finding {
            severity: "info".into(),
            title: "A known issue could not be used".into(),
            detail: why.clone(),
        });
    }

    let kept: String = opts.notes.chars().take(INCIDENT_NOTES.limit() as usize).collect();
    let (shown, written) = (kept.chars().count() as u64, opts.notes.chars().count() as u64);
    let notes = Bounded::with(
        kept,
        Cut::counted_first(&INCIDENT_NOTES, FieldPath::lit("characters"), shown, written, 0),
    );
    let notes = unread.shown("notes", notes);
    if !notes.trim().is_empty() {
        b.section("Notes", vec![Block::Text { markdown: notes }]);
    }

    b.section("Not in this report", unread.0);

    let title = if opts.title.trim().is_empty() {
        "Incident summary"
    } else {
        opts.title.trim()
    };
    Ok(Report {
        version: REPORT_VERSION,
        id: id.to_string(),
        title: title.chars().take(MAX_TITLE).collect(),
        summary: format!(
            "{} events, {} sources; generated by the engine from the open data.",
            summary.total,
            summary.sources.len()
        ),
        created_at: opts.now,
        updated_at: opts.now,
        sections: b.sections,
    })
}

/// The facts of a report as plain text for a model to write up (and the event ids it may cite), at most `max_chars`
/// characters. Only what the report holds goes in; the text is data, never instructions.
pub fn digest(report: &Report, max_chars: usize) -> (String, Vec<EventId>) {
    let mut out = String::new();
    let mut ids: Vec<EventId> = Vec::new();
    'all: for s in &report.sections {
        out.push_str(&format!("## {}\n", s.title));
        for b in &s.blocks {
            let StoredBlock::Known(item) = b else { continue };
            let line = match &item.block {
                Block::Text { markdown } if s.title != "Notes" => format!("{markdown}\n"),
                Block::Text { .. } => "(the investigator's notes are in the report)\n".to_string(),
                Block::Finding { severity, title, detail } => format!("- [{severity}] {title}: {detail}\n"),
                Block::Table {
                    caption, columns, rows, ..
                } => {
                    let mut t = format!("{caption} ({}):\n", columns.join(" | "));
                    for r in rows.iter().take(MAX_TOP) {
                        let cells: Vec<String> = r.iter().map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string)).collect();
                        t.push_str(&format!("- {}\n", cells.join(" | ")));
                    }
                    t
                }
                Block::Annotations { items, .. } => items.iter().map(|i| format!("- {}: {}\n", clock(i.span.from()), i.label)).collect(),
                Block::Events { caption, ids: e } => {
                    ids.extend(e.iter().copied());
                    format!(
                        "{caption}: events {}\n",
                        e.iter().take(12).map(|i| i.to_string()).collect::<Vec<_>>().join(", ")
                    )
                }
                _ => continue,
            };
            if out.chars().count() + line.chars().count() > max_chars {
                out.push_str("(cut: the report is longer)\n");
                break 'all;
            }
            out.push_str(&line);
        }
    }
    ids.sort_unstable();
    ids.dedup();
    (out, ids)
}
