//! The in-memory workspace behind the store ports: the reference implementation the DuckDB store is checked
//! against (differential tests) and the store of the engine's own tests (code written over the ports, such
//! as the folder survey, dashboard tiles and the AI tools, is tested here without a database). The app uses
//! the DuckDB store (ADR 0014 6c); this adapter is not wired into it.
//!
//! Operations the workspace has no equivalent for answer [`StoreError::Unsupported`] (positions, full-text
//! search, projects, quick fixes, span rule inference).

use super::Workspace;
use crate::analysis::{Anomaly, Comparison, FieldStats, LastWords, RequestSpan};
use crate::api::{
    ChartData, ChartRequest, CompareRequest, CompletionRequest, ContextRequest, CorrelateRequest, ExportRequest, ExportResult,
    ExtractPreview, ExtractPreviewRequest, Facet, FacetRequest, FieldStatsRequest, Finding, LastWordsRequest, MomentRequest, MomentSummary,
    ParsePreview, ParsePreviewRequest, QueryRequest, RecordView, RequestsRequest, SourceContext, TraceRequest, WorkspaceState,
    WorkspaceSummary,
};
use crate::batch::{EventBatch, EventId, SourceId, TsState};
use crate::exceptions::ExceptionGroup;
use crate::limits::{EVENTS, SEARCH_HITS};
use crate::patterns::Pattern;
use crate::ports::{
    page, Analysis, AnalysisRun, BarsReply, BarsRequest, Bounded, Cut, DiagnosticRow, Diagnostics, EventView, EventsReply, EventsRequest,
    Filter, FixEvaluation, ImportReport, ImportSession, IndexStatus, Ingest, LanesReply, LanesRequest, PageQuery, PageReply,
    PartialMatches, Positions, Profiles, Projects, Query, QuickFix, ReadQuery, ReadReply, ScreenPages, Search, SearchRequest, StoreError,
    StoreResult, SummaryReply, TracesReply,
};
use crate::ql::{Completion, QlError, QlResult, QueryControl};
use crate::store::LogStore;
use crate::Profile;
use paddock_limits::{FieldPath, Total};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};

/// A [`Workspace`] behind the store ports (locks recover from poisoning).
pub struct WorkspaceStore(RwLock<Workspace>);

pub(super) fn invalid(e: anyhow::Error) -> StoreError {
    StoreError::Invalid(format!("{e:#}"))
}

fn unsupported(operation: &'static str) -> StoreError {
    StoreError::unsupported(operation, "the DuckDB store (the in-memory workspace has none)")
}

impl WorkspaceStore {
    pub fn new(ws: Workspace) -> WorkspaceStore {
        WorkspaceStore(RwLock::new(ws))
    }

    pub fn read(&self) -> RwLockReadGuard<'_, Workspace> {
        self.0.read().unwrap_or_else(|p| p.into_inner())
    }

    pub fn write(&self) -> RwLockWriteGuard<'_, Workspace> {
        self.0.write().unwrap_or_else(|p| p.into_inner())
    }

    /// What an import did, as the store reports it.
    fn report(&self, elapsed_ms: u64) -> ImportReport {
        let s = self.read().summary();
        ImportReport {
            events: s.total,
            sources: s.sources,
            unrecognized: s.unrecognized,
            bytes: 0,
            elapsed_ms,
            notices: Vec::new(),
        }
    }

    /// A finished import session (the workspace imports while it is called).
    fn done(&self, work: impl FnOnce(&mut Workspace) -> anyhow::Result<()>) -> StoreResult<ImportSession> {
        let started = std::time::Instant::now();
        work(&mut self.write()).map_err(invalid)?;
        let report = self.report(started.elapsed().as_millis() as u64);
        let progress = self.read().progress();
        ImportSession::spawn(progress, move |_| Ok(report))
    }

    fn look(&self, req: &PageQuery) -> StoreResult<page::Look> {
        let ws = self.read();
        let (rows, cut, total) = ws.look(req)?;
        let mut rows: Vec<EventView> = rows.iter().map(event_view).collect();
        crate::ports::mark_search_matches(&mut rows, &req.query);
        Ok(page::Look {
            rows,
            place: page::Placed::Cut(cut),
            matches: Total::Exact { n: total },
            // An import holds the workspace until it is over.
            reading_in: false,
            version: ws.data_version(),
        })
    }

    /// What an analysis of `query` says about the events it didn't look at, in its list `of`.
    fn unread(&self, query: &crate::query::Query, of: &'static str) -> StoreResult<Option<Cut>> {
        let looked_at = self
            .read()
            .analysis_coverage(&QueryRequest { query: query.clone() })
            .map_err(invalid)?;
        Ok(looked_at.cut(&EVENTS, FieldPath::lit(of)))
    }

    /// The answer of `look` with the version of the data. It is read before the look: then it is never newer than what was read.
    fn run<T>(&self, look: impl FnOnce() -> StoreResult<T>) -> StoreResult<AnalysisRun<T>> {
        let version = self.read().data_version();
        Ok(AnalysisRun::not_kept(look()?, version))
    }

    /// The answer of an analysis that lists `found` from the events of `query`.
    fn listed<T>(
        &self,
        query: &crate::query::Query,
        look: impl FnOnce(&Workspace) -> anyhow::Result<Vec<T>>,
    ) -> StoreResult<AnalysisRun<Bounded<Vec<T>>>> {
        self.run(|| {
            let found = look(&self.read()).map_err(invalid)?;
            Ok(Bounded::with(found, self.unread(query, "events")?))
        })
    }
}

/// The store's summary of a workspace's.
pub fn summary_reply(s: WorkspaceSummary) -> SummaryReply {
    SummaryReply {
        untimed: s.untimed,
        total: s.total,
        from: s.from,
        to: s.to,
        levels: s.levels,
        sources: s.sources,
        unrecognized: s.unrecognized,
        // A workspace has no time window for its imports.
        too_old: 0,
        fields: s.fields,
        default_group_by: s.default_group_by,
        marker_kinds: s.marker_kinds.into_iter().map(|m| m.kind).collect(),
        profile_name: s.profile_name,
    }
}

/// A grid row of the workspace as the store's event view.
pub fn event_view(r: &RecordView<'_>) -> EventView {
    EventView {
        id: EventId::from(r.id),
        ts: r.ts,
        ts_state: if r.ts.is_some() { TsState::Parsed } else { TsState::Untimed },
        level: r.level,
        message: r.message.to_string(),
        template: r.template.as_ref().map(|t| t.to_string()),
        exception: r.exception.as_ref().map(|x| x.to_string()),
        fields: r.fields.clone().into_owned(),
        source: SourceId(r.source),
        source_name: r.source_name.to_string(),
        line: r.line,
        ordinal: r.ordinal,
        byte_offset: 0,
        group: r.group.clone(),
        markers: r.markers.iter().map(|m| m.to_string()).collect(),
        search_match: None,
    }
}

impl Ingest for WorkspaceStore {
    fn open(&self, paths: &[PathBuf]) -> StoreResult<ImportSession> {
        self.done(|ws| ws.open(paths))
    }
    fn reload(&self) -> StoreResult<ImportSession> {
        self.done(|ws| ws.reload())
    }
    fn refresh(&self, changed: &[PathBuf]) -> StoreResult<ImportSession> {
        self.done(|ws| ws.refresh_files(changed).map(|_| ()))
    }
    fn remove_source(&self, id: SourceId) -> StoreResult<()> {
        let mut ws = self.write();
        if !ws.sources().iter().any(|s| s.id == id.0) {
            return Err(StoreError::NotFound(format!("source {}", id.0)));
        }
        ws.remove_source(id.0);
        Ok(())
    }
    fn clear(&self) -> StoreResult<()> {
        self.write().clear();
        Ok(())
    }
    fn restore(&self, state: &WorkspaceState) -> StoreResult<ImportSession> {
        self.done(|ws| {
            let profile = ws.profile().clone();
            ws.restore(profile, state).map(|_| ())
        })
    }
    fn append_tail(&self, changed: &[PathBuf]) -> StoreResult<crate::ports::TailAppend> {
        let r = self.write().refresh_tail(changed).map_err(invalid)?;
        Ok(crate::ports::TailAppend {
            appended: r.appended,
            sources_changed: r.sources_changed,
            added: r.added,
            truncated: r.truncated,
            reimported: r.reimported,
            deleted: r.deleted,
            held: Vec::new(),
            first_new: None,
            wrote: r.wrote,
            notices: Vec::new(),
            order_incomplete: false,
            // Each look of this store tries again what it could not read.
            retrying: false,
        })
    }
}

impl ScreenPages for WorkspaceStore {
    fn page(&self, req: &PageQuery) -> StoreResult<PageReply> {
        Ok(self.look(req)?.screen(None))
    }
}

impl Query for WorkspaceStore {
    fn summary(&self) -> StoreResult<SummaryReply> {
        Ok(summary_reply(self.read().summary()))
    }
    fn read(&self, req: &ReadQuery) -> StoreResult<ReadReply> {
        self.look(&req.page)?.read()
    }
    fn events(&self, req: &EventsRequest) -> StoreResult<EventsReply> {
        req.check()?;
        let ws = self.read();
        let cq = ws.compile(&Filter {
            group_by: req.group_by.clone(),
            ..Filter::default()
        });
        let cq = cq.map_err(invalid)?;
        Ok(EventsReply::of(&req.ids, |id| {
            let r = ws
                .records
                .get(usize::try_from(id.get()).ok()?)
                .filter(|r| u64::from(r.id) == id.get())?;
            let source_name = ws.source_name(r.source);
            Some(EventView {
                id,
                ts: r.ts,
                ts_state: if r.ts.is_some() { TsState::Parsed } else { TsState::Untimed },
                level: r.level,
                message: r.message.clone(),
                template: r.template.clone(),
                exception: r.exception.clone(),
                fields: r.fields.clone(),
                source: SourceId(r.source),
                source_name: source_name.to_string(),
                line: r.line,
                ordinal: r.number_in_source(),
                byte_offset: 0,
                group: cq.group_key(r, source_name),
                markers: Vec::new(),
                search_match: None,
            })
        }))
    }
    fn timeline_lanes(&self, req: &LanesRequest) -> StoreResult<LanesReply> {
        self.read().lanes(req)
    }
    fn timeline_bars(&self, req: &BarsRequest) -> StoreResult<BarsReply> {
        self.read().bars(req)
    }
    fn facet(&self, req: &FacetRequest) -> StoreResult<Facet> {
        self.read().facet(req).map_err(invalid)
    }
    fn scan(&self, _filter: &Filter, _visit: &mut dyn FnMut(&EventBatch) -> ControlFlow<()>) -> StoreResult<()> {
        Err(unsupported("scan"))
    }
    fn chart(&self, req: &ChartRequest) -> StoreResult<ChartData> {
        self.read().chart(req).map_err(invalid)
    }
    fn field_stats(&self, req: &FieldStatsRequest) -> StoreResult<Bounded<FieldStats>> {
        let found = self.read().field_stats(req).map_err(invalid)?;
        Ok(Bounded::with(found, self.unread(&req.query, "events")?))
    }
    fn source_context(&self, req: &ContextRequest) -> StoreResult<SourceContext> {
        self.read().source_context(req).map_err(invalid)
    }
    fn run_query_with(&self, req: &QueryRequest, control: &QueryControl) -> StoreResult<QlResult> {
        Ok(LogStore::run_query_with(&*self.read(), req, control)?)
    }
    fn check_query(&self, text: &str) -> StoreResult<Option<QlError>> {
        Ok(self.read().check_query(text))
    }
    fn complete_query(&self, req: &CompletionRequest) -> StoreResult<Bounded<Vec<Completion>>> {
        Ok(Bounded::complete(self.read().complete_query(req)))
    }
    fn export(&self, req: &ExportRequest) -> StoreResult<ExportResult> {
        self.read().export(req).map_err(invalid)
    }
    fn catalogue(&self, req: &crate::catalogue::CatalogueRequest) -> StoreResult<crate::catalogue::CatalogueReply> {
        Ok(self.read().catalogue(req))
    }
}

impl Positions for WorkspaceStore {
    fn order_complete(&self) -> StoreResult<bool> {
        Err(unsupported("positions"))
    }
}

impl Analysis for WorkspaceStore {
    fn patterns(&self, req: &QueryRequest) -> StoreResult<AnalysisRun<Bounded<Vec<Pattern>>>> {
        // 7a: the events beyond `analysis.patterns` are counted as other messages, and the live index doesn't say so.
        self.listed(&req.query, |ws| ws.patterns(req))
    }
    fn exception_groups(&self, req: &QueryRequest) -> StoreResult<AnalysisRun<Bounded<Vec<ExceptionGroup>>>> {
        self.listed(&req.query, |ws| ws.exception_groups(req))
    }
    fn anomalies(&self, req: &QueryRequest) -> StoreResult<AnalysisRun<Bounded<Vec<Anomaly>>>> {
        self.listed(&req.query, |ws| ws.anomalies(req))
    }
    fn last_words(&self, req: &LastWordsRequest) -> StoreResult<AnalysisRun<Bounded<Vec<LastWords>>>> {
        req.check().map_err(StoreError::Invalid)?;
        self.run(|| {
            let (mut all, mut cuts) = (Vec::new(), Vec::new());
            for log in req.logs.iter().filter(|log| !log.sources.is_empty()) {
                let query = crate::query::Query {
                    time: crate::query::Times::During(log.span),
                    sources: log.sources.clone(),
                    groups: log.instances.clone(),
                    ..Default::default()
                };
                let (found, cut) = self.read().last_words(&query).map_err(invalid)?.into_parts();
                all.extend(found);
                cuts.extend(cut);
                cuts.extend(self.unread(&query, "events")?);
            }
            Ok(cuts.into_iter().fold(Bounded::with(all, None), |all, cut| all.and(Some(cut))))
        })
    }
    fn compare(&self, req: &CompareRequest) -> StoreResult<Bounded<Comparison>> {
        let found = self.read().compare(req).map_err(invalid)?;
        let (a, b) = (self.unread(&req.a, "a.events")?, self.unread(&req.b, "b.events")?);
        Ok(Bounded::with(found, a).and(b))
    }
    fn correlate(&self, req: &CorrelateRequest) -> StoreResult<AnalysisRun<Bounded<Vec<EventId>>>> {
        self.run(|| Ok(self.read().correlate(req)))
    }
    fn traces(&self, req: &TraceRequest) -> StoreResult<AnalysisRun<TracesReply>> {
        self.run(|| {
            let found = self.read().traces(req).map_err(invalid)?;
            Ok(found.and(self.unread(&req.query, "events")?))
        })
    }
    fn requests(&self, req: &RequestsRequest) -> StoreResult<AnalysisRun<Bounded<Vec<RequestSpan>>>> {
        self.run(|| {
            let found = self.read().requests(req).map_err(invalid)?;
            Ok(found.and(self.unread(&req.query, "events")?))
        })
    }
    fn moment(&self, req: &MomentRequest) -> StoreResult<Bounded<MomentSummary>> {
        let found = self.read().moment(req).map_err(invalid)?;
        let (window, previous, all) = crate::analysis::moment::moment_queries(&req.query, req.span);
        let before = previous.map(|q| self.unread(&q, "before.events")).transpose()?.flatten();
        Ok(Bounded::with(found, self.unread(&window, "events")?)
            .and(before)
            .and(self.unread(&all, "anomalies.events")?))
    }
    fn overview(&self, req: &QueryRequest) -> StoreResult<Bounded<Vec<Finding>>> {
        let found = self.read().overview(req).map_err(invalid)?;
        Ok(Bounded::with(found, self.unread(&req.query, "events")?))
    }
    fn runs(&self, req: &crate::spans::RunsRequest) -> StoreResult<crate::spans::RunsReply> {
        Ok(self.read().runs(req))
    }
}

impl Profiles for WorkspaceStore {
    fn active_profile(&self) -> StoreResult<Profile> {
        Ok(self.read().profile().clone())
    }
    fn validate_profile(&self, profile: &Profile) -> StoreResult<()> {
        LogStore::validate_profile(&*self.read(), profile.clone()).map_err(invalid)
    }
    fn set_profile(&self, profile: Profile) -> StoreResult<ImportSession> {
        self.done(|ws| ws.set_profile(profile))
    }
    fn preview_parse(&self, req: &ParsePreviewRequest) -> StoreResult<ParsePreview> {
        Ok(LogStore::preview_parse(&*self.read(), req))
    }
    fn preview_extractor(&self, req: &ExtractPreviewRequest) -> StoreResult<Bounded<ExtractPreview>> {
        Ok(Bounded::complete(LogStore::preview_extractor(&*self.read(), req)))
    }
    fn parsers(&self) -> StoreResult<Bounded<Vec<crate::ports::ParserUse>>> {
        let ws = self.read();
        let mut uses: Vec<(crate::ports::ParserRef, Vec<SourceId>)> = Vec::new();
        for s in ws.sources() {
            let Some(r) = ws.parser_of(s.id) else { continue };
            match uses.iter_mut().find(|(parser, _)| parser == r) {
                Some((_, sources)) => sources.push(SourceId(s.id)),
                None => uses.push((r.clone(), vec![SourceId(s.id)])),
            }
        }
        uses.sort_by(|(a, _), (b, _)| (&a.id, &a.hash).cmp(&(&b.id, &b.hash)));
        let uses = uses.into_iter().map(|(parser, mut sources)| {
            sources.sort_by_key(|s| s.0);
            crate::ports::ParserUse {
                parser,
                sources: Bounded::complete(sources),
                // The in-memory store has no "Parse with…": every source is matched automatically.
                chosen: Bounded::complete(Vec::new()),
            }
        });
        Ok(Bounded::complete(uses.collect()))
    }
    fn set_parsers(&self, setup: &crate::parser::ParserSetup) -> StoreResult<Bounded<Vec<SourceId>>> {
        let mut ws = self.write();
        let mut setup = setup.clone();
        setup.overrides = ws.parsers().setup().overrides.clone();
        let stale = ws.set_parsers(&setup).map_err(invalid)?;
        Ok(Bounded::complete(stale.into_iter().map(SourceId).collect()))
    }
    fn reread_parsers(&self) -> StoreResult<ImportSession> {
        self.done(|ws| {
            let stale = ws.stale_sources();
            ws.reread(&stale)
        })
    }
    fn classify_parser(&self, parser: &crate::ports::ParserDef) -> StoreResult<crate::ports::ParserChange> {
        let ws = self.read();
        let new = crate::parser::Parser::from_toml(&parser.toml).map_err(|e| StoreError::Invalid(e.to_string()))?;
        let r = new.reference();
        let sources: Vec<SourceId> = ws
            .sources()
            .iter()
            .filter(|s| ws.parser_of(s.id).is_some_and(|u| u.id == r.id && u.hash != r.hash))
            .map(|s| SourceId(s.id))
            .collect();
        Ok(crate::ports::ParserChange {
            class: if sources.is_empty() {
                crate::profile_change::ChangeClass::Presentation
            } else {
                crate::profile_change::ChangeClass::Parsing
            },
            sections: if sources.is_empty() { Vec::new() } else { vec!["format".into()] },
            sources: Bounded::complete(sources),
        })
    }
    fn assign_parser(&self, source: SourceId, parser: Option<&str>) -> StoreResult<ImportSession> {
        let path = {
            let ws = self.read();
            let s = ws
                .sources()
                .iter()
                .find(|s| s.id == source.0)
                .ok_or_else(|| StoreError::NotFound(format!("source {source}")))?;
            if let Some(id) = parser.filter(|id| ws.parsers().parser(id).is_none()) {
                return Err(StoreError::NotFound(format!("parser \"{id}\" (it is not in the library)")));
            }
            s.path.clone()
        };
        self.done(move |ws| {
            let mut setup = ws.parsers().setup().clone();
            match parser {
                Some(id) => setup.overrides.insert(path.clone(), id.to_string()),
                None => setup.overrides.remove(&path),
            };
            ws.set_parsers(&setup)?;
            ws.reread(&[source.0])
        })
    }
    fn preview_spans(&self, req: &crate::spans::SpanPreviewRequest) -> StoreResult<Bounded<crate::spans::SpanPreview>> {
        Ok(Bounded::complete(self.read().preview_spans(req)))
    }
    fn propose_span_rule(&self, _req: &crate::spans::infer::SpanRuleRequest) -> StoreResult<crate::spans::infer::SpanProposal> {
        Err(unsupported("span rule inference"))
    }
    fn evaluate_span_rule(&self, _req: &crate::spans::infer::SpanRuleCheck) -> StoreResult<Bounded<crate::spans::infer::SpanEvaluation>> {
        Err(unsupported("span rule evaluation"))
    }
}

impl Diagnostics for WorkspaceStore {
    fn problems(&self) -> StoreResult<Bounded<Vec<DiagnosticRow>>> {
        let s = self.read().summary();
        let logs = s.sources.into_iter().flat_map(|log| {
            let (id, name, path) = (SourceId(log.id), log.name, log.path);
            log.problems
                .into_iter()
                .map(move |p| DiagnosticRow::new(id, name.clone(), path.clone(), p))
        });
        Ok(Bounded::complete(
            logs.chain(s.unrecognized.into_iter().map(DiagnosticRow::not_read)).collect(),
        ))
    }
    fn evaluate_fix(&self, _fix: &QuickFix) -> StoreResult<FixEvaluation> {
        Err(unsupported("quick-fix evaluation"))
    }
}

impl Search for WorkspaceStore {
    fn search(&self, req: &SearchRequest) -> StoreResult<Bounded<Vec<EventId>>> {
        let ws = self.read();
        let words = crate::words::WordQuery::parse(&req.text);
        let limit = if req.limit == 0 {
            1000
        } else {
            req.limit.min(SEARCH_HITS.limit() as usize)
        };
        let mut total = 0u64;
        let mut ids = Vec::new();
        for r in ws.records() {
            let texts: Vec<&str> = [Some(r.message.as_str()), r.exception.as_deref(), r.template.as_deref()]
                .into_iter()
                .flatten()
                .collect();
            if words.matches(&texts) {
                total += 1;
                if ids.len() < limit {
                    ids.push(EventId::from(r.id));
                }
            }
        }
        Ok(Bounded::counted(ids, total, &SEARCH_HITS, FieldPath::root()))
    }
    fn partial_matches(&self, filter: &Filter) -> StoreResult<PartialMatches> {
        let ws = self.read();
        let mut sub = filter.clone();
        sub.text_mode = crate::query::TextMode::Substring;
        let mut words = filter.clone();
        words.text_mode = crate::query::TextMode::Words;
        let (sub, words) = (ws.compile(&sub).map_err(invalid)?, ws.compile(&words).map_err(invalid)?);
        let control = crate::ql::QueryControl::current();
        let mut added = 0;
        for r in ws.records() {
            if control.as_ref().is_some_and(|c| c.is_cancelled()) {
                return Err(StoreError::Cancelled);
            }
            let name = ws.source_name(r.source);
            if sub.matches(r, name) && !words.matches(r, name) {
                added += 1;
            }
        }
        Ok(PartialMatches {
            added: Total::Exact { n: added },
        })
    }
    fn index_status(&self) -> StoreResult<IndexStatus> {
        let total = self.read().records().len() as u64;
        Ok(IndexStatus {
            indexed: 0,
            total,
            ready: false,
        })
    }
}

impl Projects for WorkspaceStore {
    fn store_dir(&self) -> PathBuf {
        PathBuf::new()
    }
    fn save_project(&self, manifest: &crate::package::ProjectManifest) -> StoreResult<crate::package::ProjectManifest> {
        let mut m = manifest.clone();
        m.roots = self.read().state().roots;
        Ok(m)
    }
    fn export_project(&self, _manifest: &crate::package::ProjectManifest, _out: &Path) -> StoreResult<u64> {
        Err(unsupported("projects"))
    }
}

/// The in-memory engine has no store to inspect, maintain or query in SQL: the ports' defaults (unsupported).
impl crate::ports::Inspect for WorkspaceStore {}
impl crate::ports::Maintain for WorkspaceStore {}
impl crate::ports::Console for WorkspaceStore {}

/// The reference the store's redaction summary is checked against.
impl crate::ports::Redaction for WorkspaceStore {
    fn redaction_summary(&self, req: &crate::redact::RedactionSummaryRequest) -> StoreResult<Bounded<crate::redact::RedactionSummary>> {
        self.read().redaction_summary(req).map_err(invalid)
    }
}

/// The workspace's own clock-skew correction (the reference the store is checked against).
impl crate::ports::Skew for WorkspaceStore {
    fn clock_offsets(&self) -> StoreResult<crate::skew::ClockOffsets> {
        Ok(self.read().clock_offsets().clone())
    }
    fn set_clock_offsets(&self, offsets: &crate::skew::ClockOffsets) -> StoreResult<()> {
        let mut ws = self.write();
        let mut state = ws.state();
        state.offsets = offsets.clone();
        let profile = ws.profile().clone();
        ws.restore(profile, &state).map(|_| ()).map_err(invalid)
    }
    fn set_source_offset(&self, req: &crate::skew::SetOffsetRequest) -> StoreResult<crate::skew::OffsetChange> {
        self.write().set_source_offset(req).map_err(|e| StoreError::Invalid(e.to_string()))
    }
    fn suggest_offsets(&self, req: &crate::skew::SuggestRequest) -> StoreResult<Bounded<crate::skew::SuggestResult>> {
        Ok(self.read().suggest_offsets(req))
    }
}

/// Opening at the end; the per-file state is the workspace's own (`Workspace::tail_status`).
impl crate::ports::Tail for WorkspaceStore {
    fn tail_files(&self) -> StoreResult<Bounded<Vec<crate::ports::TailFile>>> {
        let ws = self.read();
        let records: std::collections::HashMap<u32, usize> = ws.sources().iter().map(|s| (s.id, s.records)).collect();
        let files = ws
            .tail_status()
            .files
            .into_iter()
            .map(|f| crate::ports::TailFile {
                source: f.source_id,
                lines: records.get(&f.source_id).copied().unwrap_or(0) as u64,
                read: if f.state == crate::workspace::TailFileState::Whole {
                    crate::ports::TailRead::Whole
                } else {
                    crate::ports::TailRead::Append
                },
                path: f.path,
                name: f.name,
                offset: f.offset,
                size: f.size,
                note: None,
                changed_ms: f.last_event,
            })
            .collect();
        Ok(Bounded::complete(files))
    }

    fn open_at_end(&self, paths: &[PathBuf]) -> StoreResult<ImportSession> {
        self.done(|ws| ws.open_with(paths, &crate::workspace::OpenOptions { start_at_end: true }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_store_pane_ports_are_unsupported_in_memory() {
        use crate::ports::{Console, Inspect, Maintain, MaintenanceAction, SegmentsRequest, SqlPageRequest, SqlRequest};
        let store = WorkspaceStore::new(Workspace::new(Profile::default_profile()).unwrap());
        let unsupported = |e: StoreError| assert!(matches!(e, StoreError::Unsupported { .. }), "{e}");
        unsupported(store.store_overview().unwrap_err());
        unsupported(store.store_segments(&SegmentsRequest::default()).unwrap_err());
        unsupported(store.store_fields().unwrap_err());
        unsupported(store.store_index().unwrap_err());
        unsupported(store.store_memory().unwrap_err());
        unsupported(store.maintain(MaintenanceAction::Compact).unwrap_err());
        unsupported(store.sql_schema().unwrap_err());
        unsupported(store.sql_run(&SqlRequest::default()).unwrap_err());
        unsupported(store.sql_page(&SqlPageRequest { result: 1, offset: 0 }).unwrap_err());
    }

    fn samples() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples")
    }

    #[test]
    fn the_workspace_answers_through_the_ports() {
        let store = WorkspaceStore::new(Workspace::new(Profile::default_profile()).unwrap());
        let report = store.open(&[samples().join("serilog-clef")]).unwrap().wait().unwrap();
        assert!(report.events > 0);
        let s = Query::summary(&store).unwrap();
        assert_eq!(s.total, report.events);
        let page = store
            .page(&PageQuery {
                query: Filter::default(),
                anchor: page::PageAnchor::Start,
                before: 0,
                after: 4,
                descending: false,
            })
            .unwrap();
        assert_eq!(page.rows.len(), 5);
        let again = store
            .events(&EventsRequest {
                ids: vec![page.rows[2].id, EventId::from(u32::MAX)],
                group_by: vec![],
            })
            .unwrap();
        assert_eq!((again.rows.len(), again.missing), (1, vec![EventId::from(u32::MAX)]));
        assert_eq!(again.rows[0].message, page.rows[2].message);
        let patterns = store.patterns(&QueryRequest { query: Filter::default() }).unwrap().result;
        assert!(patterns.is_complete() && !patterns.parts().0.is_empty());
        let first = page.rows[0].message.split_whitespace().next().unwrap_or_default().to_string();
        let hits = store
            .search(&SearchRequest {
                text: first.clone(),
                limit: 1,
            })
            .unwrap();
        assert_eq!(hits.parts().0.len(), 1, "{first}: {hits:?}");
        assert!(matches!(crate::limits::found(&hits), Total::Exact { .. }), "{first}: {hits:?}");
        let words = Filter {
            text: first,
            text_mode: crate::query::TextMode::Words,
            ..Filter::default()
        };
        assert!(matches!(store.partial_matches(&words).unwrap().added, Total::Exact { .. }));
        let control = QueryControl::new();
        control.cancel();
        assert!(matches!(
            control.scope(|| store.partial_matches(&words)),
            Err(StoreError::Cancelled)
        ));
        assert!(matches!(store.remove_source(SourceId(999)), Err(StoreError::NotFound(_))));
        let bad = QueryRequest {
            query: Filter {
                ql: "where ===".into(),
                ..Filter::default()
            },
        };
        assert!(matches!(store.run_query(&bad), Err(StoreError::Query(_))));
        assert_eq!(store.save_project(&Default::default()).unwrap().roots.len(), 1);
        store.clear().unwrap();
        assert_eq!(Query::summary(&store).unwrap().total, 0);
    }
}
