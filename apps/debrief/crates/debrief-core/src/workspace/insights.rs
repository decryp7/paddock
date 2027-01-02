//! Analyses over the records matching a query: the query language, patterns,
//! exceptions, anomalies, window comparison, field statistics, traces and the
//! Moment summary ("what was happening between from and to").

use super::Workspace;
use crate::analysis::{self, Anomaly, AnomalyConfig, CompareConfig, Comparison, FieldStats, RequestSpan};
use crate::api::{
    CompareRequest, CompletionRequest, CorrelateRequest, FieldStatsRequest, MomentRequest, MomentSummary, QueryRequest, RequestsRequest,
    TraceRequest,
};
use crate::batch::EventId;
use crate::exceptions::{self, ExceptionGroup};
use crate::limits::{CORRELATED, PARSED_EVENTS};
use crate::model::Record;
use crate::patterns::Pattern;
use crate::ports::{Bounded, TracesReply};
use crate::ql::{self, Cancelled, Completion, QlError, QlResult, QueryControl, RunError};
use crate::query::{group_key, Query};
use crate::row::RecordRow;
use anyhow::Result;
use paddock_limits::FieldPath;

/// Most records any single analysis looks at, to keep the UI responsive; [`Workspace::analysis_coverage`]
/// tells the UI when a selection is larger (the results then cover its first records only).
pub const MAX_ANALYSED: usize = crate::limits::EVENTS.limit() as usize;

impl Workspace {
    fn matched(&self, q: &Query) -> Result<Vec<&Record>> {
        let ids = self.matching(q)?;
        Ok(ids
            .iter()
            .take(self.analysed_at_most)
            .map(|&id| &self.records[id as usize])
            .collect())
    }

    fn keyed<'a>(&'a self, records: &[&'a Record], q: &Query) -> Vec<(&'a Record, String)> {
        if q.group_by.is_empty() {
            return records.iter().map(|r| (*r, self.default_key_of(r))).collect();
        }
        records
            .iter()
            .map(|r| (*r, group_key(&q.group_by, r, self.source_name(r.source))))
            .collect()
    }

    /// Runs a full query-language program (including `stats`, `sort`, `head`)
    /// over the records matching `query` without its `ql` (which is the program).
    pub fn run_query(&self, req: &QueryRequest) -> Result<QlResult, QlError> {
        self.run_query_with(req, &QueryControl::new()).map_err(RunError::into_ql_error)
    }

    /// Like [`run_query`](Self::run_query), cancellable through `control` (checked between batches of
    /// records while matching and evaluating), which also reports progress. Cancelling leaves the
    /// workspace unchanged: nothing partial is cached.
    pub fn run_query_with(&self, req: &QueryRequest, control: &QueryControl) -> Result<QlResult, RunError> {
        let program = ql::parse(&req.query.ql)?;
        let base = Query {
            ql: String::new(),
            ..req.query.clone()
        };
        let ids = self
            .matching_with(&base, control)
            .map_err(|e| match e.downcast_ref::<Cancelled>() {
                Some(_) => RunError::Cancelled,
                None => RunError::Invalid(QlError::new(format!("{e:#}"), 0, 0)),
            })?;
        if ids.len() > self.analysed_at_most {
            let (matching, limit) = (ids.len() as u64, self.analysed_at_most as u64);
            return Err(RunError::TooMany { matching, limit });
        }
        let mut it = ids
            .iter()
            .map(|&id| &self.records[id as usize])
            .map(|r| (r, self.source_name(r.source)));
        ql::run_with(&program, &mut it, control)
    }

    /// Checks a query-language text: syntax, then field names against the loaded data (an unknown
    /// field comes back with the closest known names). `None` when it is fine.
    pub fn check_query(&self, text: &str) -> Option<QlError> {
        match ql::parse(text) {
            Err(e) => Some(e),
            Ok(program) => {
                let fields: Vec<String> = self.fields.iter().map(|f| f.name.clone()).collect();
                ql::unknown_field(&program, &Bounded::complete(fields))
            }
        }
    }

    pub fn complete_query(&self, req: &CompletionRequest) -> Vec<Completion> {
        let fields: Vec<String> = self.fields.iter().map(|f| f.name.clone()).collect();
        ql::completions(&req.text, req.cursor, &fields)
    }

    /// Message patterns, mined incrementally as live tail appends records.
    pub fn patterns(&self, req: &QueryRequest) -> Result<Vec<Pattern>> {
        self.mined_patterns(&req.query)
    }

    /// How many of the records matching the query the analyses look at, of how many.
    pub fn analysis_coverage(&self, req: &QueryRequest) -> Result<crate::api::AnalysisCoverage> {
        let base = Query {
            ql: String::new(),
            ..req.query.clone()
        };
        let matching = self.matching(&base)?.len();
        Ok(crate::api::AnalysisCoverage::of(matching as u64, self.analysed_at_most as u64))
    }

    pub fn exception_groups(&self, req: &QueryRequest) -> Result<Vec<ExceptionGroup>> {
        let records = self.matched(&req.query)?;
        let cq = self.compile(&req.query)?;
        let rows = records.iter().map(|rec| {
            let source = self.source_name(rec.source);
            (*rec, cq.instance_of(&RecordRow { rec, source }))
        });
        Ok(exceptions::group(rows, &cq.group_by))
    }

    /// Anomalies over the records matching the query (cached per query).
    pub fn anomalies(&self, req: &QueryRequest) -> Result<Vec<Anomaly>> {
        // A sliding window is keyed by where it currently starts; appended records change the count.
        let key = super::cache_key::CacheKey::of(self.generation, &(self.resolve_window(&req.query), self.records.len()))?;
        if let Some((k, a)) = self.anomaly_cache.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
            if *k == key {
                return Ok(a.clone());
            }
        }
        let records = self.matched(&req.query)?;
        let keyed = self.keyed(&records, &req.query);
        let found = analysis::detect(keyed.iter().map(|(r, k)| (*r, k.as_str())), &AnomalyConfig::default());
        *self.anomaly_cache.lock().unwrap_or_else(|p| p.into_inner()) = Some((key, found.clone()));
        Ok(found)
    }

    /// The last words of the instances among the records matching the query (see [`analysis::LastWords`]).
    pub fn last_words(&self, query: &Query) -> Result<Bounded<Vec<analysis::LastWords>>> {
        let records = self.matched(query)?;
        let keyed = self.keyed(&records, query);
        Ok(analysis::last_words_of(
            keyed.iter().map(|(r, k)| (*r, k.as_str())),
            &AnomalyConfig::default(),
        ))
    }

    pub fn compare(&self, req: &CompareRequest) -> Result<Comparison> {
        let a = self.matched(&req.a)?;
        let b = self.matched(&req.b)?;
        Ok(analysis::compare_windows(
            a.iter().copied(),
            b.iter().copied(),
            &CompareConfig::default(),
        ))
    }

    pub fn field_stats(&self, req: &FieldStatsRequest) -> Result<FieldStats> {
        let records = self.matched(&req.query)?;
        Ok(analysis::field_stats(
            records.iter().map(|r| self.row(r)),
            &req.field,
            req.buckets.clamp(1, 200),
        ))
    }

    /// Ids (time order) of the events carrying `field = value`, across all sources.
    pub fn correlate(&self, req: &CorrelateRequest) -> Bounded<Vec<EventId>> {
        let mut ids = analysis::correlate(self.records.iter().map(|r| self.row(r)), &req.field, &req.value);
        let all = ids.len() as u64;
        ids.truncate(CORRELATED.limit() as usize);
        Bounded::counted(ids, all, &CORRELATED, FieldPath::lit("ids"))
    }

    /// Without a trace id: the traces in the matching records, longest first.
    /// With one: that trace's waterfall.
    pub fn traces(&self, req: &TraceRequest) -> Result<TracesReply> {
        let records = self.matched(&req.query)?;
        let spans = analysis::spans(records.iter().copied());
        if !req.trace_id.is_empty() {
            return Ok(TracesReply::waterfall_of(analysis::waterfall(&spans, &req.trace_id)));
        }
        Ok(TracesReply::list_of(analysis::moment::trace_summaries(&spans)))
    }

    /// Requests (by id field) in the matching records, longest first.
    pub fn requests(&self, req: &RequestsRequest) -> Result<Bounded<Vec<RequestSpan>>> {
        let records = self.matched(&req.query)?;
        let keyed = self.keyed(&records, &req.query);
        let out = analysis::request_durations(keyed.iter().map(|(r, k)| (*r, k.as_str())), &req.id_field);
        Ok(analysis::trace::rank_requests(out))
    }

    /// What was happening in a range of time, across every source.
    pub fn moment(&self, req: &MomentRequest) -> Result<MomentSummary> {
        let (window, previous, all) = analysis::moment::moment_queries(&req.query, req.span);
        let activity_cfg = &self.profile.profile.activity;
        let records = self.matched(&window)?;
        let mut builder = analysis::moment::MomentBuilder::new(activity_cfg, req.span);
        for (r, key) in self.keyed(&records, &window) {
            builder.add(&self.row(r), &key);
        }
        let mut before = analysis::moment::MetricCollector::new(&activity_cfg.metrics);
        if let Some(previous) = previous {
            let records = self.matched(&previous)?;
            for (r, key) in self.keyed(&records, &previous) {
                before.add(&self.row(r), &key);
            }
        }
        let all = self.anomalies(&QueryRequest { query: all })?;
        let anomalies = all.into_iter().filter(|a| a.span.overlaps(req.span)).collect();
        Ok(builder.finish(before, anomalies))
    }

    /// A record with its source name.
    fn row<'a>(&'a self, rec: &'a Record) -> RecordRow<'a> {
        RecordRow {
            rec,
            source: self.source_name(rec.source),
        }
    }
}

impl Workspace {
    /// Parses sample text with a candidate profile exactly as an import would
    /// (importer selection, extractors, pipeline, markers) without touching
    /// the workspace. Powers the "teach a format" wizard and profile previews.
    pub fn preview_parse(&self, req: &crate::api::ParsePreviewRequest) -> crate::api::ParsePreview {
        preview_parse(&self.registry, &self.parsers, req)
    }
}

/// Parses sample text with a candidate parser and profile exactly as an import would (parser choice,
/// importer selection, extractors, pipeline, markers), touching no store. `parsers` is the active library
/// (its profile is the active one).
pub fn preview_parse(
    registry: &crate::PluginRegistry,
    parsers: &crate::parser::ParserSet,
    req: &crate::api::ParsePreviewRequest,
) -> crate::api::ParsePreview {
    use crate::api::{ParsePreview, ParsedPreview};
    let run = || -> Result<ParsePreview> {
        let profile = if req.profile.trim().is_empty() {
            parsers.base().profile.clone()
        } else {
            crate::profile::Profile::from_toml(&req.profile).map_err(|e| anyhow::anyhow!("the profile: {e}"))?
        };
        let name = if req.file_name.is_empty() {
            "sample.log"
        } else {
            req.file_name.as_str()
        };
        let path = std::path::Path::new(name);
        let compiled = if req.toml.trim().is_empty() {
            // The parser the library would choose for this sample.
            let set = registry.compile_parsers(&profile, parsers.setup())?;
            let text = crate::ingest::score_text(req.sample.as_bytes(), true);
            let candidate = crate::parser::set::Candidate {
                source: name,
                path,
                rel: name,
                file_date: None,
                bytes: req.sample.as_bytes(),
                text: text.as_deref(),
                progress: None,
            };
            let choice = set.choose(&candidate, &registry.importers).map_err(|e| anyhow::anyhow!(e))?;
            let parser = choice.parser.clone();
            registry.compile_profile_for(profile, &parser)?
        } else {
            let parser = crate::parser::Parser::from_toml(&req.toml).map_err(|e| anyhow::anyhow!("{e}"))?;
            registry.compile_profile_for(profile, &parser)?
        };
        let ctx = crate::importers::ImportCtx {
            profile: &compiled,
            path,
            file_date: None,
            progress: None,
        };
        let head: String = req.sample.chars().take(64 * 1024).collect();
        let importer = registry
            .importers
            .select(&ctx, &head)
            .ok_or_else(|| anyhow::anyhow!("no importer recognises this sample; adjust the output template or regex"))?;
        let imported = importer.import(&ctx, &req.sample)?;
        let (records, stats) = compiled.ingest(imported.records, name);
        let dropped = stats.first().map_or(0, |s| s.input) - stats.last().map_or(0, |s| s.output);
        let kinds: Vec<&str> = compiled.markers.iter().map(|m| m.kind.as_str()).collect();
        let total = records.len();
        let shown = records
            .into_iter()
            .take(req.limit.clamp(1, PARSED_EVENTS.limit() as usize))
            .map(|r| ParsedPreview {
                markers: (0..kinds.len())
                    .filter(|i| r.markers & (1 << i) != 0)
                    .map(|i| kinds[i].to_string())
                    .collect(),
                line: r.line,
                ts: r.ts,
                level: r.level,
                message: r.message,
                exception: r.exception,
                fields: r.fields,
            })
            .collect();
        Ok(ParsePreview {
            importer: Some(importer.id().to_string()),
            parser: Some(compiled.parser.id.clone()),
            total,
            skipped: imported.skipped,
            dropped,
            records: Bounded::counted(shown, total as u64, &PARSED_EVENTS, FieldPath::lit("records")),
            error: None,
        })
    };
    run().unwrap_or_else(|e| ParsePreview::failed(format!("{e:#}")))
}

impl Workspace {
    /// The automatic health check: what went wrong and what needs attention,
    /// most severe first, each with a suggested action.
    pub fn overview(&self, req: &QueryRequest) -> Result<Vec<crate::api::Finding>> {
        let anomalies = self.anomalies(req)?;
        let groups = self.exception_groups(req)?;
        let quarantined = self
            .registry
            .plugins()
            .into_iter()
            .filter(|p| p.status == crate::plugin::PluginStatus::Quarantined)
            .map(|p| (p.name, p.last_error.unwrap_or_default()))
            .collect();
        let inputs = analysis::moment::OverviewInputs {
            sources: &self.sources,
            unrecognized: &self.unrecognized,
            // A workspace has no time window for its imports.
            too_old: 0,
            quarantined,
        };
        Ok(analysis::moment::findings(&anomalies, &groups, &inputs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::Profile;

    /// A workspace over one text log of `n` events.
    fn workspace(tag: &str, n: usize) -> (Workspace, std::path::PathBuf) {
        let dir = crate::test_dirs::scratch_dir(&format!("insights-{tag}"));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("app.log");
        let text: String = (0..n)
            .map(|i| format!("2026-10-14 10:00:{:02}.000 +00:00 [ERR] failed {i}\n", i % 60))
            .collect();
        std::fs::write(&file, text).unwrap();
        let mut ws = Workspace::new(Profile::default_profile()).unwrap();
        ws.open(std::slice::from_ref(&dir)).unwrap();
        (ws, dir)
    }

    #[test]
    fn coverage_reports_what_the_analyses_look_at() {
        let (mut ws, dir) = workspace("coverage", 5);
        let req = QueryRequest { query: Query::default() };
        let full = ws.analysis_coverage(&req).unwrap();
        assert_eq!((full.analysed, full.total, full.is_complete()), (5, 5, true));
        ws.analysed_at_most = 3;
        let capped = ws.analysis_coverage(&req).unwrap();
        assert_eq!((capped.analysed, capped.total, capped.is_complete()), (3, 5, false));
        assert_eq!(
            ws.run_query_with(&req, &QueryControl::new()),
            Err(RunError::TooMany { matching: 5, limit: 3 })
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 2366: ten events, one in each second, and an analysis looks at three. Each says so, in its own list.
    #[test]
    fn every_analysis_says_how_many_events_it_did_not_look_at() {
        paddock_testkit::only_on_ci!("removes the folder with its logs");
        use crate::ports::Analysis;
        use crate::query::Times;
        use crate::time_span::TimeSpan;
        fn said<T>(list: &Bounded<T>) -> Vec<String> {
            let of_events = list.cuts().iter().filter(|c| c.limit() == crate::limits::EVENTS.row().id);
            of_events
                .map(|c| format!("{}: {} of {:?}", c.of().as_str(), c.shown(), c.total()))
                .collect()
        }
        let (mut ws, dir) = workspace("unread", 10);
        ws.analysed_at_most = 3;
        let first = ws.records()[0].ts.unwrap();
        let store = crate::workspace::WorkspaceStore::new(ws);
        let half = |from: i64| TimeSpan::holding(first + from, first + from + 4_999);
        let of = |from: i64| Query {
            time: Times::During(half(from)),
            ..Query::default()
        };
        let all = QueryRequest { query: Query::default() };
        let whole = crate::api::LastWordsRequest {
            logs: vec![crate::api::LogLook {
                span: TimeSpan::holding(first, first + 9_999),
                sources: vec![0],
                instances: vec![],
            }],
        };
        let ten = ["events: 3 of Exact { n: 10 }"];
        assert_eq!(said(&store.patterns(&all).unwrap().result), ten, "patterns");
        assert_eq!(said(&store.exception_groups(&all).unwrap().result), ten, "exceptions");
        assert_eq!(said(&store.anomalies(&all).unwrap().result), ten, "anomalies");
        assert_eq!(said(&store.last_words(&whole).unwrap().result), ten, "last words");
        assert_eq!(said(&store.overview(&all).unwrap()), ten, "overview");
        let traces = TraceRequest {
            query: Query::default(),
            trace_id: String::new(),
        };
        assert_eq!(said(&store.traces(&traces).unwrap().result.traces), ten, "traces");
        let requests = RequestsRequest {
            query: Query::default(),
            id_field: "RequestId".into(),
        };
        assert_eq!(said(&store.requests(&requests).unwrap().result), ten, "requests");
        let sides = CompareRequest { a: of(0), b: of(5_000) };
        let compared = said(&store.compare(&sides).unwrap());
        assert_eq!(compared, ["a.events: 3 of Exact { n: 5 }", "b.events: 3 of Exact { n: 5 }"]);
        let moment = MomentRequest {
            query: Query::default(),
            span: half(5_000),
        };
        let expected = [
            "anomalies.events: 3 of Exact { n: 10 }",
            "before.events: 3 of Exact { n: 5 }",
            "events: 3 of Exact { n: 5 }",
        ];
        assert_eq!(said(&store.moment(&moment).unwrap()), expected);
        let _ = paddock_env::remove_tree(dir);
    }

    #[test]
    fn a_poisoned_anomaly_cache_recovers() {
        let (ws, dir) = workspace("poison", 20);
        let req = QueryRequest { query: Query::default() };
        let first = ws.anomalies(&req).unwrap();
        std::thread::scope(|s| {
            let _ = s
                .spawn(|| {
                    let _held = ws.anomaly_cache.lock().unwrap();
                    panic!("a crash while the cache was held");
                })
                .join();
        });
        assert!(ws.anomaly_cache.is_poisoned());
        assert_eq!(ws.anomalies(&req).unwrap().len(), first.len(), "served despite the poisoned lock");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_anomaly_cache_misses_after_records_change() {
        let (mut ws, dir) = workspace("anomaly-key", 20);
        let req = QueryRequest { query: Query::default() };
        ws.anomalies(&req).unwrap();
        let key = |ws: &Workspace| ws.anomaly_cache.lock().unwrap().as_ref().map(|(k, _)| *k);
        let before = key(&ws);
        // Appended records (no new generation) still change the key: the count is part of it.
        let more = dir.join("app.log");
        let mut text = std::fs::read_to_string(&more).unwrap();
        text.push_str("2026-10-14 10:01:00.000 +00:00 [ERR] later\n");
        std::fs::write(&more, text).unwrap();
        ws.refresh_tail(std::slice::from_ref(&more)).unwrap();
        ws.anomalies(&req).unwrap();
        assert_ne!(key(&ws), before);
        // A new profile is a new revision (spans and other caches never compare profile pointers).
        let revision = ws.profile_revision;
        ws.set_profile(Profile::default_profile()).unwrap();
        assert_eq!(ws.profile_revision, revision + 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
