//! Bounded sampling through the [`SurveyStore`]: sources are grouped by importer and logical log, and each
//! group contributes events spread over its whole time range (not only its first lines).

use super::dto::SourceGroup;
use super::SurveyStore;
use super::{SurveyControl, SurveyError, SurveyLimits, SurveyStage};
use crate::batch::EventId;
use crate::model::Record;
use crate::ports::{ReadQuery, SummaryReply};
use crate::query::Query;
use std::collections::BTreeMap;
use std::time::Instant;

/// Slices read per large group, so the sample covers its beginning, middle and end.
const SLICES: usize = 4;
/// Largest page the store serves.
const PAGE: usize = 5_000;

/// One sampled event with what the survey needs besides the record.
#[derive(Debug, Clone)]
pub struct Sample {
    pub id: EventId,
    pub rec: Record,
    pub source_name: String,
    /// Marker kinds the active profile gave the event.
    pub markers: Vec<String>,
    /// The event's timeline lane under the active profile.
    pub lane: String,
    /// Index into [`Sampled::groups`].
    pub group: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Sampled {
    pub events: Vec<Sample>,
    pub groups: Vec<SourceGroup>,
    pub truncated: bool,
}

struct File {
    id: u32,
    events: usize,
    from: Option<i64>,
}

/// As many files as one question can name, and how many events they have.
struct Part {
    sources: Vec<u32>,
    events: usize,
}

/// The files by the time in which they begin, in parts of `most`: so a place in the group is about as far on in its time.
fn in_parts(mut files: Vec<File>, most: usize) -> Vec<Part> {
    files.sort_by_key(|f| (f.from, f.id));
    let parts = files.chunks(most.max(1));
    parts
        .map(|files| Part {
            sources: files.iter().map(|f| f.id).collect(),
            events: files.iter().map(|f| f.events).sum(),
        })
        .collect()
}

/// The part in which the event at `place` of the group stands, and its place in there.
fn part_at(parts: &[Part], mut place: usize) -> Option<(&Part, usize)> {
    for part in parts {
        if place < part.events {
            return Some((part, place));
        }
        place -= part.events;
    }
    None
}

struct GroupAcc {
    importer: String,
    name: String,
    files: Vec<File>,
    events: usize,
    from: Option<i64>,
    to: Option<i64>,
}

pub(super) fn collect<S: SurveyStore + ?Sized>(
    store: &S,
    summary: &SummaryReply,
    limits: &SurveyLimits,
    control: &SurveyControl,
    started: Instant,
) -> Result<Sampled, SurveyError> {
    let mut by_key: BTreeMap<(String, String), GroupAcc> = BTreeMap::new();
    for s in summary.sources.iter().filter(|s| s.records > 0) {
        let g = by_key.entry((s.importer.clone(), s.group.clone())).or_insert_with(|| GroupAcc {
            importer: s.importer.clone(),
            name: s.group.clone(),
            files: Vec::new(),
            events: 0,
            from: None,
            to: None,
        });
        g.files.push(File {
            id: s.id,
            events: s.records,
            from: s.from,
        });
        g.events += s.records;
        g.from = min_opt(g.from, s.from);
        g.to = max_opt(g.to, s.to);
    }
    let mut accs: Vec<GroupAcc> = by_key.into_values().collect();
    accs.sort_by(|a, b| b.events.cmp(&a.events).then(a.name.cmp(&b.name)));
    let mut out = Sampled::default();
    let found = accs.len();
    if found > limits.groups {
        accs.truncate(limits.groups);
        out.truncated = true;
        let left = found - accs.len();
        log::info!(Groups = found as u64; "The survey looks at the {} largest groups of logs: {left} are not looked at", accs.len());
    }
    control.begin(SurveyStage::Sampling, accs.len());
    // No group is read any more. That some are left out from the start says nothing about the others.
    let mut stopped = false;
    for acc in accs {
        control.check()?;
        let index = out.groups.len();
        let remaining = limits.total.saturating_sub(out.events.len());
        if !stopped && (remaining == 0 || started.elapsed() > limits.time) {
            stopped = true;
            out.truncated = true;
            log::info!(
                Groups = found as u64, Events = out.events.len() as u64, ElapsedMs = started.elapsed().as_millis() as u64;
                "The survey stopped reading at its {}: {} groups of logs are not looked at",
                if remaining == 0 { "number of events" } else { "time limit" },
                found - index
            );
        }
        let want = if stopped { 0 } else { limits.per_group.min(remaining) };
        let before = out.events.len();
        let files = acc.files.len();
        if want > 0 {
            let parts = in_parts(acc.files, limits.files_at_once);
            read_group(store, &parts, acc.events, want, index, &mut out.events, control)?;
        }
        let sampled = out.events.len() - before;
        out.groups.push(SourceGroup {
            id: format!("{}:{}", acc.importer, acc.name),
            importer: acc.importer,
            name: acc.name,
            files,
            events: acc.events,
            sampled,
            from: acc.from,
            to: acc.to,
        });
        control.advance(1);
    }
    Ok(out)
}

fn read_group<S: SurveyStore + ?Sized>(
    store: &S,
    parts: &[Part],
    events: usize,
    want: usize,
    group: usize,
    out: &mut Vec<Sample>,
    control: &SurveyControl,
) -> Result<(), SurveyError> {
    let slices = if events <= want { 1 } else { SLICES };
    let base = want / slices;
    for i in 0..slices {
        control.check()?;
        let offset = if slices == 1 { 0 } else { i * events / slices };
        let mut taken = 0;
        let per_slice = base + usize::from(i < want % slices);
        while taken < per_slice {
            let Some((part, place)) = part_at(parts, offset + taken) else {
                break;
            };
            let query = Query {
                sources: part.sources.clone(),
                ..Query::default()
            };
            let req = ReadQuery::first(query, (per_slice - taken).min(PAGE)).from_place(place as u64);
            let page = store.read(&req).map_err(|e| SurveyError::Invalid(format!("{e:#}")))?;
            if page.rows.is_empty() {
                break;
            }
            taken += page.rows.len();
            for v in page.rows {
                out.push(Sample {
                    id: v.id,
                    rec: v.to_record(),
                    source_name: v.source_name,
                    markers: v.markers,
                    lane: v.group,
                    group,
                });
            }
        }
    }
    Ok(())
}

fn min_opt(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (x, y) => x.or(y),
    }
}

fn max_opt(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (x, y) => x.or(y),
    }
}
