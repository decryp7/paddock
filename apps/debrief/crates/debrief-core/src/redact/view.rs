//! The redacted view over any store, and what redaction would change in the events of a query.
//!
//! The view is a [`Redactor`] the app holds for a window while the user has switched redaction on
//! ([`view_redactor`]); the `view_*` methods apply it to every reply that shows event text: pages and events by
//! id, facets, source context, query-language tables and dashboard tiles. [`summary`] counts what the profile's
//! rules would change in the events matching a query (shown before an export, report or bundle is written),
//! scanning at most [`MAX_SCANNED`] events through the [`Query`] port.

use super::{hits_of, Counts, RedactCfg, Redactor, RuleHits, Salt};
use crate::api::{Facet, FacetValue, SourceContext};
use crate::batch::EventId;
use crate::dashboard::TileData;
use crate::limits::{highest, HIDDEN_VALUES, REDACTED_EVENTS, REDACTION_SAMPLES};
use crate::model::Record;
use crate::ports::{Bounded, Cut, EventView, Filter, PageReply, Query, StoreError, StoreResult};
use crate::ql::QlResult;
use paddock_limits::{FieldPath, Selection};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::ops::ControlFlow;

/// Most events a redaction summary scans.
pub const MAX_SCANNED: usize = REDACTED_EVENTS.limit() as usize;
/// Most before/after samples in a summary.
pub const MAX_SAMPLES: usize = REDACTION_SAMPLES.limit() as usize;

/// Why the view cannot be switched on.
pub const NO_RULES: &str = "the profile has no redaction rules: add detectors or [[redact.rule]] to its [redact] section";

/// `preview_redaction`: a sample redacted with the profile's rules, or with those of an unsaved profile.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedactionPreviewRequest {
    pub sample: String,
    /// A candidate profile (TOML); absent = the active profile.
    #[serde(default)]
    pub toml: Option<String>,
}

/// `redaction_summary`: what redaction would change in the events of a query.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedactionSummaryRequest {
    #[serde(default)]
    pub query: Filter,
    #[serde(default = "default_samples")]
    pub samples: usize,
}

fn default_samples() -> usize {
    5
}

/// One event before and after redaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedactionSample {
    pub record_id: EventId,
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedactionSummary {
    /// Events looked at (at most [`MAX_SCANNED`]).
    pub scanned: usize,
    /// Of those, events with at least one match.
    pub changed: usize,
    /// One entry for each rule that matched.
    pub hits: Bounded<Vec<RuleHits>>,
    /// The first changed events.
    pub samples: Bounded<Vec<RedactionSample>>,
}

impl RedactionSummary {
    /// What was counted in the first `scanned` events; `more`: others matched the query too and were not looked at.
    pub(crate) fn of(
        scanned: usize,
        more: bool,
        changed: usize,
        hits: Vec<RuleHits>,
        samples: Vec<RedactionSample>,
    ) -> Bounded<RedactionSummary> {
        let (n, all) = (scanned as u64, scanned as u64 + u64::from(more));
        let summary = RedactionSummary {
            scanned,
            changed,
            hits: Bounded::complete(hits),
            samples: Bounded::counted(samples, changed as u64, &REDACTION_SAMPLES, FieldPath::lit("samples")),
        };
        Bounded::with(summary, Cut::at_least(&REDACTED_EVENTS, FieldPath::lit("events"), n, all))
    }
}

/// The redactor of a redacted view: the profile's rules with a fresh salt (hashes are stable while the view is on
/// and differ from those of exports). Fails, saying what to add, when the profile has no rules.
pub fn view_redactor(cfg: &RedactCfg) -> anyhow::Result<Redactor> {
    let r = Redactor::from_config(cfg, Salt::random())?;
    if r.is_empty() {
        anyhow::bail!(NO_RULES);
    }
    Ok(r)
}

/// Replaces `text` with its redacted form when a rule matched.
fn redact_text(text: &mut String, f: impl FnOnce(&str) -> Cow<'_, str>) {
    let changed = match f(text) {
        Cow::Owned(s) => Some(s),
        Cow::Borrowed(_) => None,
    };
    if let Some(s) = changed {
        *text = s;
    }
}

impl Redactor {
    fn view_field(&self, name: &str, text: &mut String) {
        redact_text(text, |t| self.field(name, Cow::Borrowed(t), &mut Counts::new()));
    }

    fn view_fields(&self, fields: &mut Map<String, Value>) {
        let changed = match self.fields(fields, &mut Counts::new()) {
            Cow::Owned(m) => Some(m),
            Cow::Borrowed(_) => None,
        };
        if let Some(m) = changed {
            *fields = m;
        }
    }

    /// An event as the redacted view shows it: message, template, exception and properties in scope.
    pub fn view_event(&self, e: &mut EventView) {
        self.view_field("@message", &mut e.message);
        if let Some(t) = &mut e.template {
            self.view_field("@template", t);
        }
        if let Some(x) = &mut e.exception {
            self.view_field("@exception", x);
        }
        self.view_fields(&mut e.fields);
    }

    pub fn view_events(&self, events: &mut [EventView]) {
        events.iter_mut().for_each(|e| self.view_event(e));
    }

    pub fn view_page(&self, page: &mut PageReply) {
        self.view_events(&mut page.rows);
    }

    /// A facet's values as the view shows them: values that redact to the same text are counted together (among
    /// the values the facet holds), most frequent first.
    pub fn view_facet(&self, facet: &mut Facet) {
        if !self.scope().covers(&facet.field) {
            return;
        }
        let values = std::mem::replace(&mut facet.values, Bounded::complete(Vec::new()));
        let (values, cuts) = values.into_parts();
        let (all, held) = (cuts.is_empty(), values.len());
        let mut merged: Vec<FacetValue> = Vec::with_capacity(held);
        let mut at: std::collections::HashMap<String, usize> = std::collections::HashMap::with_capacity(held);
        for v in values {
            let value = self
                .field(&facet.field, Cow::Borrowed(v.value.as_str()), &mut Counts::new())
                .into_owned();
            match at.get(&value) {
                Some(&i) => merged[i].count += v.count,
                None => {
                    at.insert(value.clone(), merged.len());
                    merged.push(FacetValue { value, count: v.count });
                }
            }
        }
        // A stable sort keeps the store's order among equal counts.
        merged.sort_by_key(|h| std::cmp::Reverse(h.count));
        // A value that is not listed can hide behind the same name, so nobody knows how many names there are.
        let more = (!all).then(|| {
            let key = highest("count");
            Cut::maybe(
                &HIDDEN_VALUES,
                FieldPath::lit("values"),
                merged.len() as u64,
                Selection::TopBy { key, from: 0 },
            )
        });
        facet.values = Bounded::with(merged, more);
    }

    /// The original lines around an event (always fully redacted: a line is not split into fields).
    pub fn view_context(&self, context: &mut SourceContext) {
        let lines = std::mem::replace(&mut context.lines, Bounded::complete(Vec::new()));
        context.lines = lines.map(|mut lines| {
            for l in &mut lines {
                redact_text(&mut l.text, |t| self.apply(t, &mut Counts::new()));
            }
            lines
        });
    }

    /// A table's cells (strings, and the strings inside lists and objects) in the columns in scope.
    pub fn view_table(&self, columns: &[String], rows: &mut [Vec<Value>]) {
        let covered: Vec<bool> = columns.iter().map(|c| self.scope().covers(c)).collect();
        if !covered.iter().any(|c| *c) {
            return;
        }
        for row in rows {
            for (cell, _) in row.iter_mut().zip(&covered).filter(|(_, c)| **c) {
                if matches!(cell, Value::String(_) | Value::Array(_) | Value::Object(_)) {
                    *cell = self.apply_json(cell, &mut Counts::new());
                }
            }
        }
    }

    /// A query-language result (event lists are ids: the page that shows them is redacted).
    pub fn view_ql(&self, result: &mut QlResult) {
        if let QlResult::Table { columns, rows } = result {
            self.view_table(columns, rows);
        }
    }

    /// A dashboard tile: tables, top values and a stat's text.
    pub fn view_tile(&self, tile: &mut TileData) {
        match tile {
            TileData::Table { columns, rows } => {
                let found = std::mem::replace(rows, Bounded::complete(Vec::new()));
                *rows = found.map(|mut rows| {
                    self.view_table(columns, &mut rows);
                    rows
                });
            }
            TileData::Top { facet } => self.view_facet(facet),
            TileData::Stat {
                text, label, value: None, ..
            } => self.view_field(label, text),
            TileData::Stat { .. } | TileData::Chart { .. } | TileData::Alerts { .. } | TileData::Annotations { .. } => {}
        }
    }
}

/// What the rules of `cfg` would change in the events matching `req.query`: hits per rule over at most
/// [`MAX_SCANNED`] of them (scanned in time order), with up to `req.samples` (at most [`MAX_SAMPLES`]) before/after
/// samples. A redaction configuration that does not compile is [`StoreError::Invalid`].
pub fn summary<S: Query + ?Sized>(store: &S, cfg: &RedactCfg, req: &RedactionSummaryRequest) -> StoreResult<Bounded<RedactionSummary>> {
    summary_within(store, cfg, req, MAX_SCANNED)
}

/// [`summary`] scanning at most `max_scanned` events (tests, and callers with a tighter budget).
pub fn summary_within<S: Query + ?Sized>(
    store: &S,
    cfg: &RedactCfg,
    req: &RedactionSummaryRequest,
    max_scanned: usize,
) -> StoreResult<Bounded<RedactionSummary>> {
    let max_scanned = max_scanned.min(MAX_SCANNED);
    let redactor = Redactor::from_config(cfg, Salt::random()).map_err(|e| StoreError::Invalid(format!("{e:#}")))?;
    let wanted = req.samples.min(MAX_SAMPLES);
    let mut counts = Counts::new();
    let (mut scanned, mut changed, mut more) = (0usize, 0usize, false);
    let mut samples = Vec::new();
    store.scan(&req.query, &mut |batch| {
        for row in batch.rows() {
            if scanned == max_scanned {
                more = true;
                return ControlFlow::Break(());
            }
            scanned += 1;
            let before = crate::row::to_record(&row);
            if let Cow::Owned(after) = redactor.record(&before, &mut counts) {
                changed += 1;
                if samples.len() < wanted {
                    samples.push(sample(row.id(), &before, &after));
                }
            }
        }
        ControlFlow::Continue(())
    })?;
    Ok(RedactionSummary::of(scanned, more, changed, hits_of(&redactor, &counts), samples))
}

/// The message, or the properties when only they changed.
pub(crate) fn sample(id: EventId, before: &Record, after: &Record) -> RedactionSample {
    let (b, a) = if before.message != after.message {
        (before.message.clone(), after.message.clone())
    } else if before.exception != after.exception {
        (
            before.exception.clone().unwrap_or_default(),
            after.exception.clone().unwrap_or_default(),
        )
    } else if before.template != after.template {
        (
            before.template.clone().unwrap_or_default(),
            after.template.clone().unwrap_or_default(),
        )
    } else {
        (
            Value::Object(before.fields.clone()).to_string(),
            Value::Object(after.fields.clone()).to_string(),
        )
    };
    RedactionSample {
        record_id: id,
        before: b,
        after: a,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::SourceLine;
    use crate::batch::{EventId, SourceId, TsState};
    use crate::model::Level;
    use serde_json::json;

    fn cfg(toml: &str) -> RedactCfg {
        crate::Profile::from_toml(&format!("name = 'p'\n[redact]\n{toml}")).unwrap().redact
    }

    fn redactor(toml: &str) -> Redactor {
        view_redactor(&cfg(toml)).unwrap()
    }

    fn event(message: &str) -> EventView {
        EventView {
            id: EventId::from(1),
            ts: None,
            ts_state: TsState::Parsed,
            level: Level::Information,
            message: message.into(),
            template: Some("t {U}".into()),
            exception: Some("at a@b.io".into()),
            fields: json!({"User": "x@y.io", "N": 3}).as_object().unwrap().clone(),
            source: SourceId(0),
            source_name: "s".into(),
            line: 1,
            ordinal: 1,
            byte_offset: 0,
            group: String::new(),
            markers: Vec::new(),
            search_match: None,
        }
    }

    #[test]
    fn tables_are_left_alone_when_no_column_is_in_scope() {
        let r = redactor("detectors = ['email']\nfields = ['@message']");
        let cols = vec!["host".to_string(), "n".to_string()];
        let mut rows = vec![vec![json!("a@b.io"), json!(1)]];
        r.view_table(&cols, &mut rows);
        assert_eq!(rows[0][0], "a@b.io", "a column outside the scope is shown as it is");
        let wide = redactor("detectors = ['email']\nfields = ['host']");
        wide.view_table(&cols, &mut rows);
        assert_eq!(rows[0][0], "<email>");
        assert_eq!(rows[0][1], 1, "numbers stay");
    }

    #[test]
    fn the_view_needs_rules_and_says_what_to_add() {
        let e = view_redactor(&RedactCfg::default()).err().expect("no rules").to_string();
        assert!(e.contains("[redact]"), "{e}");
        let bad = cfg("[[redact.rule]]\nname = 'x'\nregex = '('");
        assert!(view_redactor(&bad).is_err());
    }

    #[test]
    fn events_and_pages_are_redacted_where_in_scope() {
        use crate::ports::page::{DataVersion, ScrollModel, Stopped};
        let r = redactor("detectors = ['email']");
        let mut page = PageReply {
            rows: vec![event("mail a@b.io"), event("nothing")],
            first: Some(0),
            anchor: None,
            stopped: Stopped { above: None, below: None },
            scroll: ScrollModel::Position { total: 2 },
            version: DataVersion::new(1),
        };
        r.view_page(&mut page);
        assert_eq!(page.rows[0].message, "mail <email>");
        assert_eq!(page.rows[1].message, "nothing");
        // The default scope is the message and the exception: properties stay.
        assert_eq!(page.rows[0].exception.as_deref(), Some("at <email>"));
        assert_eq!(page.rows[0].fields["User"], "x@y.io");
        let all = redactor("detectors = ['email']\nfields = ['*']");
        let mut e = event("m");
        all.view_event(&mut e);
        assert_eq!(e.fields["User"], "<email>");
        assert_eq!(e.fields["N"], 3, "numbers are never touched");
        assert_eq!(e.template.as_deref(), Some("t {U}"));
    }

    #[test]
    fn facets_merge_values_that_redact_alike_and_out_of_scope_fields_stay() {
        let r = redactor("detectors = ['email']\nfields = ['User']");
        let v = |value: &str, count| FacetValue {
            value: value.into(),
            count,
        };
        for (distinct, hidden) in [(3, crate::ports::Total::Exact { n: 2 }), (4, crate::ports::Total::Unknown)] {
            let mut f = Facet::new("User", vec![v("a@b.io", 5), v("bob", 4), v("c@d.io", 2)], distinct, 11);
            r.view_facet(&mut f);
            let got: Vec<(&str, usize)> = f.values.parts().0.iter().map(|v| (v.value.as_str(), v.count)).collect();
            assert_eq!(got, vec![("<email>", 7), ("bob", 4)]);
            assert_eq!((f.distinct(), f.total), (hidden, 11), "{distinct} values");
        }
        let mut other = Facet::new("Host", vec![v("a@b.io", 1)], 1, 1);
        r.view_facet(&mut other);
        assert_eq!(other.values.parts().0[0].value, "a@b.io");
    }

    #[test]
    fn context_lines_tables_and_tiles_are_redacted() {
        let r = redactor("detectors = ['email', 'ipv4']\nfields = ['@message', 'User']");
        let mut c = SourceContext {
            source_name: "s".into(),
            line: 1,
            lines: Bounded::complete(vec![SourceLine::new(1, "from 10.0.0.1"), SourceLine::new(2, "plain")]),
            note: None,
        };
        r.view_context(&mut c);
        assert_eq!(c.lines.parts().0[0].text, "from <ipv4>");
        assert_eq!(c.lines.parts().0[1].text, "plain");
        let columns = vec!["User".to_string(), "Host".to_string(), "count()".to_string()];
        let mut ql = QlResult::Table {
            columns: columns.clone(),
            rows: vec![
                vec![json!("a@b.io"), json!("10.0.0.1"), json!(4)],
                vec![json!(["x@y.io"]), json!(null), json!(1)],
            ],
        };
        r.view_ql(&mut ql);
        let QlResult::Table { rows, .. } = &ql else { unreachable!() };
        assert_eq!(rows[0], vec![json!("<email>"), json!("10.0.0.1"), json!(4)]);
        assert_eq!(rows[1][0], json!(["<email>"]));
        let mut ids = QlResult::Events {
            ids: vec![crate::batch::EventId::from(1)],
            fields: None,
        };
        r.view_ql(&mut ids);
        assert!(matches!(ids, QlResult::Events { .. }));
        let mut table = TileData::Table {
            columns,
            rows: Bounded::counted(
                vec![vec![json!("a@b.io"), json!("h"), json!(1)]],
                2,
                &crate::limits::TILE_ROWS,
                crate::limits::FieldPath::lit("rows"),
            ),
        };
        r.view_tile(&mut table);
        assert!(matches!(&table, TileData::Table { rows, .. } if rows.parts().0[0][0] == "<email>" && rows.cuts().len() == 1));
        let mut stat = TileData::Stat {
            value: None,
            text: "a@b.io".into(),
            label: "User".into(),
            unit: None,
            sparkline: Vec::new(),
        };
        r.view_tile(&mut stat);
        assert!(matches!(&stat, TileData::Stat { text, .. } if text == "<email>"));
        let mut top = TileData::Top {
            facet: Facet::new(
                "User",
                vec![FacetValue {
                    value: "a@b.io".into(),
                    count: 1,
                }],
                1,
                1,
            ),
        };
        r.view_tile(&mut top);
        assert!(matches!(&top, TileData::Top { facet } if facet.values.parts().0[0].value == "<email>"));
        let mut alerts = TileData::Alerts {
            items: Bounded::complete(Vec::new()),
        };
        r.view_tile(&mut alerts);
    }

    #[test]
    fn samples_show_what_changed() {
        let req: RedactionSummaryRequest = serde_json::from_value(json!({})).unwrap();
        assert_eq!(req.samples, 5);
        let mut before = Record::new(1);
        before.message = "m".into();
        before.exception = Some("x".into());
        before.template = Some("t".into());
        before.fields.insert("F".into(), "v".into());
        let changed = |f: &dyn Fn(&mut Record)| {
            let mut after = before.clone();
            f(&mut after);
            let s = sample(EventId::from(1), &before, &after);
            (s.before, s.after)
        };
        assert_eq!(changed(&|r| r.message = "M".into()), ("m".into(), "M".into()));
        assert_eq!(changed(&|r| r.exception = Some("X".into())), ("x".into(), "X".into()));
        assert_eq!(changed(&|r| r.template = Some("T".into())), ("t".into(), "T".into()));
        let (b, a) = changed(&|r| {
            r.fields.insert("F".into(), "<v>".into());
        });
        assert!(b.contains("\"v\"") && a.contains("<v>"));
    }
}
