//! A `Store` that delegates every call to another one, so a test can wrap it and change just the methods it needs.
#![allow(dead_code, unused_imports)]

use debrief_core::analysis::{Anomaly, Comparison, FieldStats, LastWords, RequestSpan, WaterfallRow};
use debrief_core::api::{
    ChartData, ChartRequest, CompareRequest, CompletionRequest, ContextRequest, CorrelateRequest, ExportRequest, ExportResult,
    ExtractPreview, ExtractPreviewRequest, Facet, FacetRequest, FieldStatsRequest, Finding, LastWordsRequest, MomentRequest, MomentSummary,
    ParsePreview, ParsePreviewRequest, QueryRequest, RequestsRequest, SourceContext, TraceRequest, TraceSummary, WorkspaceState,
};
use debrief_core::batch::{EventBatch, EventId, SourceId};
use debrief_core::exceptions::ExceptionGroup;
use debrief_core::patterns::Pattern;
use debrief_core::ports::*;
use debrief_core::profile::Profile;
use debrief_core::ql::{Completion, QlError, QlResult, QueryControl};
use std::ops::ControlFlow;
use std::path::PathBuf;

/// Forwards every port method to the wrapped store, except `problems()` when `problems` is set: a store whose
/// import problems a test decides (the real stores report them only for files that really fail to read).
pub struct Delegating<'a, S> {
    pub inner: &'a S,
    pub problems: Option<StoreResult<Bounded<Vec<DiagnosticRow>>>>,
    /// Makes `remove_source` fail with this error instead of removing anything.
    pub remove_source_error: Option<StoreError>,
    /// Makes every `page` call from this call number on (0-based) fail with `Busy`.
    pub page_fails_from: Option<usize>,
    /// Makes `run_query` fail with this error instead of running the query.
    pub run_query_error: Option<StoreError>,
    pub pages: std::sync::atomic::AtomicUsize,
    /// How often `last_words` was asked.
    pub last_words_asked: std::sync::atomic::AtomicUsize,
    /// Makes `check_query` fail with this error instead of checking anything.
    pub check_query_error: Option<StoreError>,
    /// Makes `summary` fail with this error.
    pub summary_error: Option<StoreError>,
    /// What `summary` left out of the fields.
    pub fields_cut: Option<Cut>,
    /// Makes `facet` fail with this error.
    pub facet_error: Option<StoreError>,
    /// Makes `events` fail with this error.
    pub events_error: Option<StoreError>,
    /// What `exception_groups` left out.
    pub groups_cut: Option<Cut>,
    /// What `anomalies` answers instead of the wrapped store.
    pub anomalies: Option<Bounded<Vec<Anomaly>>>,
    /// Makes `anomalies` fail with this error.
    pub anomalies_error: Option<StoreError>,
    /// What `store_overview` answers instead of the wrapped store.
    pub overview: Option<StoreOverview>,
}

impl<'a, S> Delegating<'a, S> {
    pub fn new(inner: &'a S) -> Self {
        Delegating {
            inner,
            problems: None,
            remove_source_error: None,
            page_fails_from: None,
            run_query_error: None,
            pages: Default::default(),
            last_words_asked: Default::default(),
            check_query_error: None,
            summary_error: None,
            fields_cut: None,
            facet_error: None,
            events_error: None,
            groups_cut: None,
            anomalies: None,
            anomalies_error: None,
            overview: None,
        }
    }

    /// A store whose `page` calls fail from the `n`th on.
    pub fn failing_pages_from(inner: &'a S, n: usize) -> Self {
        Delegating {
            page_fails_from: Some(n),
            ..Self::new(inner)
        }
    }

    /// A store that says it is doing this.
    pub fn doing(inner: &'a S, activity: StoreActivity) -> Self {
        Delegating {
            overview: Some(StoreOverview {
                dir: String::new(),
                size_bytes: debrief_core::ports::Total::Exact { n: 0 },
                events: 0,
                sources: 0,
                segments: 0,
                data_version: 0,
                format_version: 0,
                activity,
                last_import: None,
                pending_compaction: 0,
            }),
            ..Self::new(inner)
        }
    }

    pub fn with_problems(inner: &'a S, problems: StoreResult<Vec<DiagnosticRow>>) -> Self {
        Delegating {
            inner,
            problems: Some(problems.map(Bounded::complete)),
            ..Self::new(inner)
        }
    }
}

impl<S: Ingest> Ingest for Delegating<'_, S> {
    fn open(&self, paths: &[PathBuf]) -> StoreResult<ImportSession> {
        self.inner.open(paths)
    }
    fn reload(&self) -> StoreResult<ImportSession> {
        self.inner.reload()
    }
    fn refresh(&self, changed: &[PathBuf]) -> StoreResult<ImportSession> {
        self.inner.refresh(changed)
    }
    fn set_source_encoding(&self, source: SourceId, encoding: Option<&str>) -> StoreResult<ImportSession> {
        self.inner.set_source_encoding(source, encoding)
    }
    fn remove_source(&self, id: SourceId) -> StoreResult<()> {
        match &self.remove_source_error {
            Some(e) => Err(e.clone()),
            None => self.inner.remove_source(id),
        }
    }
    fn clear(&self) -> StoreResult<()> {
        self.inner.clear()
    }
    fn restore(&self, state: &WorkspaceState) -> StoreResult<ImportSession> {
        self.inner.restore(state)
    }
    fn append_tail(&self, changed: &[PathBuf]) -> StoreResult<TailAppend> {
        self.inner.append_tail(changed)
    }
}

impl<S: Query> Query for Delegating<'_, S> {
    fn summary(&self) -> StoreResult<SummaryReply> {
        match &self.summary_error {
            Some(e) => Err(e.clone()),
            None => self.inner.summary().map(|s| SummaryReply {
                fields: s.fields.and(self.fields_cut.clone()),
                ..s
            }),
        }
    }
    fn read(&self, req: &ReadQuery) -> StoreResult<ReadReply> {
        let call = self.pages.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if self.page_fails_from.is_some_and(|n| call >= n) {
            return Err(StoreError::Busy("paging is unavailable".into()));
        }
        self.inner.read(req)
    }
    fn events(&self, req: &EventsRequest) -> StoreResult<debrief_core::ports::EventsReply> {
        match &self.events_error {
            Some(e) => Err(e.clone()),
            None => self.inner.events(req),
        }
    }
    fn timeline_lanes(&self, req: &debrief_core::ports::LanesRequest) -> StoreResult<debrief_core::ports::LanesReply> {
        self.inner.timeline_lanes(req)
    }
    fn timeline_bars(&self, req: &debrief_core::ports::BarsRequest) -> StoreResult<debrief_core::ports::BarsReply> {
        self.inner.timeline_bars(req)
    }
    fn facet(&self, req: &FacetRequest) -> StoreResult<Facet> {
        match &self.facet_error {
            Some(e) => Err(e.clone()),
            None => self.inner.facet(req),
        }
    }
    fn scan(&self, filter: &Filter, visit: &mut dyn FnMut(&EventBatch) -> ControlFlow<()>) -> StoreResult<()> {
        self.inner.scan(filter, visit)
    }
    fn chart(&self, req: &ChartRequest) -> StoreResult<ChartData> {
        self.inner.chart(req)
    }
    fn field_stats(&self, req: &FieldStatsRequest) -> StoreResult<Bounded<FieldStats>> {
        self.inner.field_stats(req)
    }
    fn source_context(&self, req: &ContextRequest) -> StoreResult<SourceContext> {
        self.inner.source_context(req)
    }
    fn run_query(&self, req: &QueryRequest) -> StoreResult<QlResult> {
        if let Some(e) = &self.run_query_error {
            return Err(e.clone());
        }
        self.inner.run_query(req)
    }
    fn run_query_with(&self, req: &QueryRequest, control: &QueryControl) -> StoreResult<QlResult> {
        self.inner.run_query_with(req, control)
    }
    fn check_query(&self, text: &str) -> StoreResult<Option<QlError>> {
        match &self.check_query_error {
            Some(e) => Err(e.clone()),
            None => self.inner.check_query(text),
        }
    }
    fn complete_query(&self, req: &CompletionRequest) -> StoreResult<Bounded<Vec<Completion>>> {
        self.inner.complete_query(req)
    }
    fn export(&self, req: &ExportRequest) -> StoreResult<ExportResult> {
        self.inner.export(req)
    }
}

impl<S: Positions> Positions for Delegating<'_, S> {
    fn order_complete(&self) -> StoreResult<bool> {
        self.inner.order_complete()
    }
}

impl<S: Analysis> Analysis for Delegating<'_, S> {
    fn patterns(&self, req: &QueryRequest) -> StoreResult<AnalysisRun<Bounded<Vec<Pattern>>>> {
        self.inner.patterns(req)
    }
    fn exception_groups(&self, req: &QueryRequest) -> StoreResult<AnalysisRun<Bounded<Vec<ExceptionGroup>>>> {
        let mut found = self.inner.exception_groups(req)?;
        found.result = found.result.and(self.groups_cut.clone());
        Ok(found)
    }
    fn anomalies(&self, req: &QueryRequest) -> StoreResult<AnalysisRun<Bounded<Vec<Anomaly>>>> {
        if let Some(e) = &self.anomalies_error {
            return Err(e.clone());
        }
        let mut found = self.inner.anomalies(req)?;
        if let Some(instead) = &self.anomalies {
            found.result = instead.clone();
        }
        Ok(found)
    }
    fn last_words(&self, req: &LastWordsRequest) -> StoreResult<AnalysisRun<Bounded<Vec<LastWords>>>> {
        self.last_words_asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        match &self.anomalies_error {
            Some(e) => Err(e.clone()),
            None => self.inner.last_words(req),
        }
    }
    fn compare(&self, req: &CompareRequest) -> StoreResult<Bounded<Comparison>> {
        self.inner.compare(req)
    }
    fn correlate(&self, req: &CorrelateRequest) -> StoreResult<AnalysisRun<Bounded<Vec<EventId>>>> {
        self.inner.correlate(req)
    }
    fn traces(&self, req: &TraceRequest) -> StoreResult<AnalysisRun<TracesReply>> {
        self.inner.traces(req)
    }
    fn requests(&self, req: &RequestsRequest) -> StoreResult<AnalysisRun<Bounded<Vec<RequestSpan>>>> {
        self.inner.requests(req)
    }
    fn moment(&self, req: &MomentRequest) -> StoreResult<Bounded<MomentSummary>> {
        self.inner.moment(req)
    }
    fn overview(&self, req: &QueryRequest) -> StoreResult<Bounded<Vec<Finding>>> {
        self.inner.overview(req)
    }
    fn runs(&self, req: &debrief_core::spans::RunsRequest) -> StoreResult<debrief_core::spans::RunsReply> {
        self.inner.runs(req)
    }
}

impl<S: Profiles> Profiles for Delegating<'_, S> {
    fn active_profile(&self) -> StoreResult<Profile> {
        self.inner.active_profile()
    }
    fn validate_profile(&self, profile: &Profile) -> StoreResult<()> {
        self.inner.validate_profile(profile)
    }
    fn set_profile(&self, profile: Profile) -> StoreResult<ImportSession> {
        self.inner.set_profile(profile)
    }
    fn parsers(&self) -> StoreResult<Bounded<Vec<ParserUse>>> {
        self.inner.parsers()
    }
    fn set_parsers(&self, setup: &debrief_core::parser::ParserSetup) -> StoreResult<Bounded<Vec<SourceId>>> {
        self.inner.set_parsers(setup)
    }
    fn reread_parsers(&self) -> StoreResult<ImportSession> {
        self.inner.reread_parsers()
    }
    fn classify_parser(&self, parser: &ParserDef) -> StoreResult<ParserChange> {
        self.inner.classify_parser(parser)
    }
    fn assign_parser(&self, source: SourceId, parser: Option<&str>) -> StoreResult<ImportSession> {
        self.inner.assign_parser(source, parser)
    }
    fn preview_parse(&self, req: &ParsePreviewRequest) -> StoreResult<ParsePreview> {
        self.inner.preview_parse(req)
    }
    fn preview_extractor(&self, req: &ExtractPreviewRequest) -> StoreResult<Bounded<ExtractPreview>> {
        self.inner.preview_extractor(req)
    }
    fn propose_span_rule(
        &self,
        req: &debrief_core::spans::infer::SpanRuleRequest,
    ) -> StoreResult<debrief_core::spans::infer::SpanProposal> {
        self.inner.propose_span_rule(req)
    }
    fn preview_spans(&self, req: &debrief_core::spans::SpanPreviewRequest) -> StoreResult<Bounded<debrief_core::spans::SpanPreview>> {
        self.inner.preview_spans(req)
    }
    fn evaluate_span_rule(
        &self,
        req: &debrief_core::spans::infer::SpanRuleCheck,
    ) -> StoreResult<Bounded<debrief_core::spans::infer::SpanEvaluation>> {
        self.inner.evaluate_span_rule(req)
    }
}

impl<S: Diagnostics> Diagnostics for Delegating<'_, S> {
    fn problems(&self) -> StoreResult<Bounded<Vec<DiagnosticRow>>> {
        match &self.problems {
            Some(rows) => rows.clone(),
            None => self.inner.problems(),
        }
    }
    fn evaluate_fix(&self, fix: &QuickFix) -> StoreResult<FixEvaluation> {
        self.inner.evaluate_fix(fix)
    }
}

impl<S: Search> Search for Delegating<'_, S> {
    fn search(&self, req: &SearchRequest) -> StoreResult<Bounded<Vec<EventId>>> {
        self.inner.search(req)
    }
    fn index_status(&self) -> StoreResult<IndexStatus> {
        self.inner.index_status()
    }
    fn partial_matches(&self, filter: &Filter) -> StoreResult<PartialMatches> {
        self.inner.partial_matches(filter)
    }
}

impl<S: Projects> Projects for Delegating<'_, S> {
    fn store_dir(&self) -> PathBuf {
        self.inner.store_dir()
    }
    fn save_project(&self, manifest: &debrief_core::package::ProjectManifest) -> StoreResult<debrief_core::package::ProjectManifest> {
        self.inner.save_project(manifest)
    }
    fn export_project(&self, manifest: &debrief_core::package::ProjectManifest, out: &std::path::Path) -> StoreResult<u64> {
        self.inner.export_project(manifest, out)
    }
    fn close(&self) {
        self.inner.close()
    }
}

impl<S: Inspect> Inspect for Delegating<'_, S> {
    fn store_overview(&self) -> StoreResult<StoreOverview> {
        match &self.overview {
            Some(o) => Ok(o.clone()),
            None => self.inner.store_overview(),
        }
    }
    fn store_segments(&self, req: &SegmentsRequest) -> StoreResult<Bounded<Vec<SegmentRow>>> {
        self.inner.store_segments(req)
    }
    fn store_fields(&self) -> StoreResult<StoreFields> {
        self.inner.store_fields()
    }
    fn store_index(&self) -> StoreResult<StoreIndex> {
        self.inner.store_index()
    }
    fn store_memory(&self) -> StoreResult<StoreMemory> {
        self.inner.store_memory()
    }
}

impl<S: Maintain> Maintain for Delegating<'_, S> {
    fn maintain(&self, action: MaintenanceAction) -> StoreResult<MaintenanceReport> {
        self.inner.maintain(action)
    }
}

impl<S: Console> Console for Delegating<'_, S> {
    fn sql_schema(&self) -> StoreResult<SqlSchema> {
        self.inner.sql_schema()
    }
    fn sql_run(&self, req: &SqlRequest) -> StoreResult<SqlResult> {
        self.inner.sql_run(req)
    }
    fn sql_page(&self, req: &SqlPageRequest) -> StoreResult<Bounded<Vec<SqlRow>>> {
        self.inner.sql_page(req)
    }
    fn sql_ids(&self, req: &SqlIdsRequest) -> StoreResult<Bounded<Vec<EventId>>> {
        self.inner.sql_ids(req)
    }
    fn sql_export(&self, req: &SqlExportRequest) -> StoreResult<SqlExportResult> {
        self.inner.sql_export(req)
    }
}

impl<S: Redaction> Redaction for Delegating<'_, S> {
    fn export_redacted_project(
        &self,
        req: &debrief_core::redact::copy::RedactedExportRequest,
    ) -> StoreResult<debrief_core::redact::copy::RedactedExport> {
        self.inner.export_redacted_project(req)
    }
    fn redaction_summary(
        &self,
        req: &debrief_core::redact::RedactionSummaryRequest,
    ) -> StoreResult<Bounded<debrief_core::redact::RedactionSummary>> {
        self.inner.redaction_summary(req)
    }
}

impl<S: Skew> Skew for Delegating<'_, S> {
    fn clock_offsets(&self) -> StoreResult<debrief_core::skew::ClockOffsets> {
        self.inner.clock_offsets()
    }
    fn set_clock_offsets(&self, offsets: &debrief_core::skew::ClockOffsets) -> StoreResult<()> {
        self.inner.set_clock_offsets(offsets)
    }
    fn set_source_offset(&self, req: &debrief_core::skew::SetOffsetRequest) -> StoreResult<debrief_core::skew::OffsetChange> {
        self.inner.set_source_offset(req)
    }
    fn suggest_offsets(&self, req: &debrief_core::skew::SuggestRequest) -> StoreResult<Bounded<debrief_core::skew::SuggestResult>> {
        self.inner.suggest_offsets(req)
    }
}

impl<S: Tail> Tail for Delegating<'_, S> {
    fn tail_files(&self) -> StoreResult<Bounded<Vec<TailFile>>> {
        self.inner.tail_files()
    }
    fn open_at_end(&self, paths: &[PathBuf]) -> StoreResult<ImportSession> {
        self.inner.open_at_end(paths)
    }
}
