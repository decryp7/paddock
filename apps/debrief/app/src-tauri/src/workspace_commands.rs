//! Workspace commands: open/reload/clear/remove, queries, export, projects,
//! import progress and live tail. Each acts on the calling window's store
//! ([`CurrentWindow`], in the store worker).

use crate::activity::{domain_event, privacy, OpId};
use crate::app::App;
use crate::engine::{with_store, StoreKind};
use crate::jobs::{JobKind, JobLink, JobSpec};
use crate::live;
use crate::profile::ProfileDoc;
use crate::services::project::OpenedProject;
use crate::windows::CurrentWindow;
use crate::{err, CmdError, CmdResult};
use debrief_core::api::{
    ChartData, ChartRequest, ContextRequest, ExportRequest, ExtractPreview, ExtractPreviewRequest, Facet, FacetRequest, Finding,
    SourceContext, WorkspaceSummary,
};
use debrief_core::batch::SourceId;
use debrief_core::events::SubscriberMetrics;
use debrief_core::package::ProjectManifest;
use debrief_core::plugin::annotate::{AnnotationDto, AnnotationsRequest};
use debrief_core::ports::{BarsReply, BarsRequest, Bounded, ImportReport, LanesReply, LanesRequest, PageQuery, PageReply};
use debrief_core::Profile;
use serde_json::Value;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// The window's summary: the store's (when one is open) with the host's profile and plugins.
pub(crate) async fn summary_of(state: &CurrentWindow) -> CmdResult<WorkspaceSummary> {
    let win = state.clone();
    crate::sync::blocking("the log store", move || summary_now(&win)).await
}

/// [`summary_of`] on the calling thread (a job's, or a worker's): the store's reply can take a moment.
pub(crate) fn summary_now(state: &CurrentWindow) -> CmdResult<WorkspaceSummary> {
    let win = state.arc().clone();
    let reply = match win.engine.opened() {
        Some(store) => store.summary().map_err(CmdError::from)?,
        // Nothing opened yet: an empty summary without starting the store worker.
        None => debrief_core::ports::SummaryReply {
            total: 0,
            untimed: 0,
            from: None,
            to: None,
            levels: debrief_core::model::Level::ALL.iter().map(|l| (*l, 0)).collect(),
            sources: vec![],
            unrecognized: vec![],
            fields: Bounded::complete(vec![]),
            default_group_by: vec![],
            marker_kinds: win.host.compiled().markers.iter().map(|m| m.kind.clone()).collect(),
            profile_name: win.host.compiled().profile.name.clone(),
        },
    };
    Ok(crate::engine::summary::compose(
        reply,
        &state.host,
        state.engine.last_report().as_ref(),
    ))
}

pub async fn workspace_summary(state: CurrentWindow) -> CmdResult<WorkspaceSummary> {
    summary_of(&state).await
}

/// What Retry of an import needs: it opens `paths` again.
pub(crate) fn opens_again(paths: &[String]) -> Value {
    serde_json::json!({"op": "open", "paths": paths})
}

/// The spec of an import of `paths` (Retry opens them again).
fn open_spec(paths: &[String]) -> JobSpec {
    let title = match paths {
        [one] => format!(
            "Open {}",
            std::path::Path::new(one)
                .file_name()
                .map_or(one.clone(), |n| n.to_string_lossy().into_owned())
        ),
        many => format!("Open {} files and folders", many.len()),
    };
    let mut spec = JobSpec::new(JobKind::Import, title).retry_with(opens_again(paths));
    if let Some(first) = paths.first() {
        spec = spec.link(JobLink::Path { path: first.clone() });
    }
    spec
}

/// Retry of an import: the window opens the paths again (through its UI, as after a launch).
pub(crate) fn retry_import(app: &App, job: &crate::jobs::model::Job) -> Result<Option<crate::jobs::JobId>, String> {
    let label = job.window().ok_or("this import has no window")?;
    let paths: Vec<String> = job
        .request
        .as_ref()
        .and_then(|r| r.get("paths"))
        .and_then(|p| serde_json::from_value(p.clone()).ok())
        .filter(|p: &Vec<String>| !p.is_empty() && p.len() <= 1000 && p.iter().all(|s| !s.is_empty() && s.len() <= 4096))
        .ok_or("this import cannot be run again")?;
    let existing = crate::instance::existing(&paths.iter().map(std::path::PathBuf::from).collect::<Vec<_>>());
    if existing.is_empty() {
        return Err("none of these files exist any more".into());
    }
    crate::windows::queue_open(app, label, existing);
    Ok(None)
}

/// What the store says the user should know although the import worked (e.g. the events could not be put in time
/// order, which the next open or import tries again) becomes a warning message, one per text.
pub(crate) fn report_notices(app: &App, label: &str, notices: &[String]) {
    use crate::notification_centre::centre::{NewNotice, NoticeScope, NoticeSeverity, NoticeSource};
    for text in notices {
        let notice = NewNotice::new(
            format!("import:notice:{text}"),
            NoticeSource::Import,
            NoticeSeverity::Warning,
            "The import needs attention",
            NoticeScope::Project,
        )
        .body(text.clone());
        crate::notification_centre::post(app, Some(label), notice, None);
    }
}

/// Files of an import that Debrief could not use (not crashed: those are engine errors) become one message
/// with "Set up format".
fn report_not_imported(app: &App, label: &str, files: &[debrief_core::api::UnrecognizedFile]) {
    use crate::notification_centre::centre::{NewNotice, NoticeAction, NoticeLink, NoticeScope, NoticeSeverity, NoticeSource};
    let new: Vec<_> = files
        .iter()
        .filter(|u| !u.crashed && u.limit.is_none() && u.reason != debrief_core::workspace::NOT_IMPORTED)
        .collect();
    // A limit stopped these: their format is known, and the reason says what raises it.
    for u in files.iter().filter(|u| u.limit.is_some()).take(MAX_LIMIT_NOTICES) {
        let notice = NewNotice::new(
            format!("import:over-limit:{}", u.path),
            NoticeSource::Import,
            NoticeSeverity::Warning,
            format!("{} was not imported", u.name),
            NoticeScope::Project,
        )
        .body(u.reason.clone())
        .link(NoticeLink {
            path: Some(u.path.clone()),
            ..NoticeLink::default()
        });
        crate::notification_centre::post(app, Some(label), notice, None);
    }
    let Some(first) = new.first() else { return };
    let title = match new.len() {
        1 => format!("{} was not imported", first.name),
        n => format!("{n} files were not imported"),
    };
    let names: Vec<&str> = new.iter().take(5).map(|u| u.name.as_str()).collect();
    let notice = NewNotice::new(
        format!("import:not-imported:{}", first.path),
        NoticeSource::Import,
        NoticeSeverity::Warning,
        title,
        NoticeScope::Project,
    )
    .body(format!("Debrief does not know their format yet: {}.", names.join(", ")))
    .primary(NoticeAction::SetUpFormat { path: first.path.clone() })
    .link(NoticeLink {
        path: Some(first.path.clone()),
        ..NoticeLink::default()
    });
    crate::notification_centre::post(app, Some(label), notice, None);
}

/// A source whose timestamps could not be read for many events becomes a message with "Fix timestamps"
/// (the format wizard, pre-filled with the format the engine verified). Once per file: a reload or a
/// second import of the same file does not repeat it. The body carries counts and the format, never
/// lines of the file (messages are saved with the project).
pub(crate) fn timestamp_notice(source: &debrief_core::api::SourceInfo) -> Option<crate::notification_centre::centre::NewNotice> {
    use crate::notification_centre::centre::{NewNotice, NoticeAction, NoticeLink, NoticeScope, NoticeSeverity, NoticeSource};
    let issue = source.timestamp_issue.as_ref()?;
    let format = issue.suggestion.as_ref().map(|s| s.format.clone());
    let mut body = format!(
        "{} of {} events have no readable timestamp, so they are missing from the timeline.",
        issue.unparsed_lines, issue.total_lines
    );
    if let Some(f) = &format {
        body.push_str(&format!(" The format {f} reads them."));
    }
    let notice = NewNotice::new(
        format!("import:timestamps:{}", source.path),
        NoticeSource::Import,
        NoticeSeverity::Warning,
        format!("Timestamps not recognised in {}", source.name),
        NoticeScope::Project,
    )
    .body(body)
    .primary(NoticeAction::FixTimestamps {
        path: source.path.clone(),
        format,
    })
    .once()
    .link(NoticeLink {
        path: Some(source.path.clone()),
        ..NoticeLink::default()
    });
    Some(notice)
}

fn report_timestamp_issues(app: &App, label: &str, sources: &[debrief_core::api::SourceInfo]) {
    for notice in sources.iter().filter_map(timestamp_notice) {
        crate::notification_centre::post(app, Some(label), notice, None);
    }
}

/// Most paths one open request may name (a folder opens everything in it).
pub(crate) const MAX_OPEN_PATHS: usize = 1024;

/// The paths of an open request, bounded and checked: each one granted to the window (chosen in a
/// dialog, dropped, from the command line or Debrief's own output) or an entry of the recent list (granted
/// again now), canonicalised. A recent entry that no longer exists keeps its spelling, so the import
/// reports it as not found.
pub(crate) fn open_request(app: &App, window: &str, paths: Vec<String>) -> CmdResult<Vec<PathBuf>> {
    if paths.len() > MAX_OPEN_PATHS {
        return Err(crate::CmdError::from(format!(
            "{} files at once are too many: open at most {MAX_OPEN_PATHS}, or open their folder",
            paths.len()
        )));
    }
    let grants = crate::paths::WindowGrants::of(app, window);
    let recents = crate::recent::recents(app);
    paths
        .iter()
        .map(|raw| match grants.read_or_listed(raw, &[], |p| recents.has_file(p)) {
            Ok(g) => Ok(g.path().to_path_buf()),
            Err(_) if recents.has_file(raw) => Ok(crate::paths::parse(raw)?.to_path_buf()),
            Err(e) => Err(e),
        })
        .inspect(|p| {
            // A bundle folder the user opens counts as used now (the start-up sweep goes by last use). The sources of
            // saved sessions are marked at start-up (`share::init_bundles_root`) and when a project opens.
            if let Ok(p) = p {
                crate::share::touch_bundle_folder(p);
            }
        })
        .collect()
}

/// Opens the paths the user chose as an import job and returns its id at once; the job's value is the
/// [`WorkspaceSummary`] (`jobs_wait`, or the Jobs events).
pub async fn open_paths(app: App, state: CurrentWindow, paths: Vec<String>) -> CmdResult<u64> {
    let paths: Vec<String> = open_request(&app, state.label(), paths)?
        .into_iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let (recorder, recorded) = (app.clone(), paths.clone());
    start_open_at(&app, &state, paths, false, move |_| {
        crate::recent::opened_files(&recorder, &recorded)
    })
}

/// What an import reported to the user and the logs: files not imported, crashes (typed engine errors),
/// unreadable timestamps.
pub(crate) fn after_import(app: &App, state: &CurrentWindow, before: &crate::engine_errors::HealthSnapshot, report: &ImportReport) {
    let after = crate::engine_errors::HealthSnapshot::new(&state.host.registry.plugins(), &report.unrecognized);
    for e in crate::engine_errors::new_errors(before, &after) {
        crate::snapshots::emit_engine_error(app, state.label(), &e);
    }
    log_unrecognized(&report.unrecognized);
    report_not_imported(app, state.label(), &report.unrecognized);
    report_timestamp_issues(app, state.label(), &report.sources);
    report_notices(app, state.label(), &report.notices);
    // Counts only: file names and contents stay out of the logs.
    log::info!(
        Sources = report.sources.len() as u64,
        Unrecognized = report.unrecognized.len() as u64,
        Events = report.events as u64,
        ElapsedMs = report.elapsed_ms;
        "Workspace opened"
    );
    state.set_loaded(true);
}

/// Starts the import of paths that were checked already (granted, or Debrief's own: see [`open_request`]) as a job and
/// returns its id at once, optionally at the end of the files (only the lines written from now on are read). The job
/// does everything after the engine import (the report's messages, the summary, the notification); `then` runs with the
/// summary once it is done.
pub(crate) fn start_open_at(
    app: &App,
    state: &CurrentWindow,
    paths: Vec<String>,
    at_end: bool,
    then: impl FnOnce(&WorkspaceSummary) + Send + 'static,
) -> CmdResult<u64> {
    let (controls, flag) = crate::engine::import::controls();
    let (handle, win) = (app.clone(), state.clone());
    let spec = open_spec(&paths).window(state.label());
    // The same sources (in any order) read the same way while the import runs: one job (a second ask joins it, and its `then`
    // does not run).
    let key = crate::jobs::key::JobKey::new("import", Some(state.label()))
        .paths(&paths)
        .text(if at_end { "at-end" } else { "from-start" });
    let spec = crate::jobs::key::keyed(spec, Some(key));
    crate::jobs::start_value(app, spec, controls, move |ctx: &crate::jobs::JobCtx| {
        let summary = open_in_job(&handle, &win, ctx, &flag, paths, at_end)?;
        then(&summary);
        Ok(crate::jobs::Done::new(summary).with_result(crate::jobs::JobResult::workspace()))
    })
}

/// The body of an open job: diagnostics reports become the folders of their logs, the rest is imported.
pub(crate) fn open_in_job(
    app: &App,
    state: &CurrentWindow,
    ctx: &crate::jobs::JobCtx,
    cancel: &std::sync::atomic::AtomicBool,
    paths: Vec<String>,
    at_end: bool,
) -> CmdResult<WorkspaceSummary> {
    let paths = crate::runtime::block_on(crate::activity::report::open::divert(app, state.label(), paths));
    if paths.is_empty() {
        return summary_now(state);
    }
    let files: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
    import_in_job(
        app,
        state,
        ctx,
        cancel,
        Box::new(move |store| if at_end { store.open_at_end(&files) } else { store.open(&files) }),
    )
}

/// One import with what follows it, on the calling job's thread: the report's messages and logs, the window loaded,
/// the summary, the "import finished" notification.
fn import_in_job(
    app: &App,
    state: &CurrentWindow,
    ctx: &crate::jobs::JobCtx,
    cancel: &std::sync::atomic::AtomicBool,
    start: crate::engine::import::Start,
) -> CmdResult<WorkspaceSummary> {
    let before = crate::engine_errors::HealthSnapshot::new(&state.host.registry.plugins(), &[]);
    let report = crate::engine::import::in_job(app, state, ctx, cancel, &start)?;
    after_import(app, state, &before, &report);
    let summary = summary_now(state)?;
    crate::window_manager::import_finished(app, state.label(), summary.total as u64);
    Ok(summary)
}

/// Messages per import about files that a limit stopped (all of them are in the import's result).
const MAX_LIMIT_NOTICES: usize = 5;

/// Files logged per import as not imported (the rest are counted).
const MAX_LOGGED_FILES: usize = 20;

/// Logs each file an import could not use, with why: a crashed importer at Error, an unknown format or
/// unreadable file at Warning. The path as the privacy settings allow; the reason is redacted and capped (it
/// never carries file contents, but may quote a path or a value).
pub(crate) fn log_unrecognized(files: &[debrief_core::api::UnrecognizedFile]) {
    for u in files.iter().take(MAX_LOGGED_FILES) {
        let file = privacy::safe_path(std::path::Path::new(&u.path));
        let reason: String = privacy::redact(&u.reason).chars().take(300).collect();
        if u.crashed {
            log::error!(File = file.as_str(), Reason = reason.as_str(); "Importer crashed on a file");
        } else {
            log::warn!(File = file.as_str(), Reason = reason.as_str(); "File not imported");
        }
    }
    if files.len() > MAX_LOGGED_FILES {
        log::warn!(More = (files.len() - MAX_LOGGED_FILES) as u64; "More files not imported");
    }
}

/// Limits what the next imports of the window read to a time range (epoch ms; both open: everything), ADR 0047.
pub async fn set_import_window(state: CurrentWindow, from: Option<i64>, to: Option<i64>) -> CmdResult<()> {
    let window = debrief_core::ingest::ImportWindow::new(from, to)
        .map_err(CmdError::invalid)?
        .unwrap_or_default();
    with_store(&state, move |s| s.set_import_window(&window)).await
}

pub async fn remove_source(state: CurrentWindow, source_id: u32) -> CmdResult<WorkspaceSummary> {
    let win = state.arc().clone();
    with_store(&state, move |s| {
        let path = s.summary()?.sources.into_iter().find(|x| x.id == source_id).map(|x| x.path);
        s.remove_source(SourceId(source_id))?;
        // Pasted text has no other file: closing it is removing it.
        if let Some(path) = path.filter(|_| !crate::lifecycle::sessions::planted("closing_pasted_text_removes")) {
            crate::paste::remove_text(&s.store_dir(), std::path::Path::new(&path))?;
        }
        crate::engine::annotate::run(&win, s, &|_| {});
        Ok(())
    })
    .await?;
    summary_of(&state).await
}

/// What "Close everything" frees on the disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Frees {
    pub bytes: u64,
    /// Not everything could be counted: it is at least this much.
    pub at_least: bool,
}

/// How much "Close everything" frees in the window, for its question.
pub async fn everything_frees(app: App, state: CurrentWindow) -> CmdResult<Frees> {
    crate::sync::blocking("the size of the window's work", move || {
        let folders = [
            app.state::<crate::lifecycle::Lifecycle>().folder_of(state.label()),
            state.engine.goes_with_its_store(),
        ];
        let mut budget = crate::storage::walk::Budget::standard();
        let mut frees = Frees { bytes: 0, at_least: false };
        for folder in folders.into_iter().flatten() {
            let size = crate::storage::walk::size_of(&folder, &mut budget);
            frees.bytes += size.bytes;
            frees.at_least |= size.capped || size.unread > 0;
        }
        Ok(frees)
    })
    .await
}

/// The window stays and begins empty. Its files, notes, chats and reports are closed, and its saved work goes with its store and the pasted
/// text in it. The store of a project that the person opened stays. When the saved work can't be removed, nothing is closed.
pub async fn close_everything(app: App, state: CurrentWindow) -> CmdResult<WorkspaceSummary> {
    let label = state.label().to_string();
    // Its store goes once nobody works with it any more: this command must not be the one who does.
    drop(state);
    let next = crate::sync::blocking("closing everything in the window", move || {
        let life = app.state::<crate::lifecycle::Lifecycle>();
        // First, as when a window closes: a break-off behind it leaves a store that nobody names, never work without its store.
        let closed = life
            .close_session(&label)
            .map_err(|e| CmdError::new(crate::ErrorCode::Io, format!("The saved work could not be removed: {e}")));
        if !crate::lifecycle::sessions::planted("when_the_saved_work_cannot_be_removed") {
            closed?;
        }
        crate::window_scoped::destroyed(&app, &label);
        let renewed = app.state::<crate::windows::Windows>().renew(&label);
        // What the window holds is saved again, also when it could not begin empty.
        if !crate::lifecycle::sessions::planted("closing_everything_leaves_nothing") {
            life.begins_anew(&label);
        }
        renewed.map_err(err)?;
        CurrentWindow::of(&app, &label)
    })
    .await?;
    summary_of(&next).await
}

/// Reads the opened files again as an import job; returns its id at once (the job's value is the [`WorkspaceSummary`]).
pub async fn reload_workspace(app: App, state: CurrentWindow) -> CmdResult<u64> {
    // A reload asked while one runs queues one more (the files may have changed since it began); asked while one waits, it joins.
    let spec = crate::jobs::key::keyed_while_queued(
        JobSpec::new(JobKind::Import, "Reload the files").window(state.label()),
        crate::jobs::key::JobKey::new("reload", Some(state.label())),
    );
    let (controls, flag) = crate::engine::import::controls();
    let (handle, win) = (app.clone(), state.clone());
    crate::jobs::start_value(&app, spec, controls, move |ctx: &crate::jobs::JobCtx| {
        let summary = import_in_job(&handle, &win, ctx, &flag, Box::new(|store| store.reload()))?;
        Ok(crate::jobs::Done::new(summary).with_result(crate::jobs::JobResult::workspace()))
    })
}

pub async fn query_page(state: CurrentWindow, request: PageQuery) -> CmdResult<PageReply> {
    let view = state.host.redacted_view();
    with_store(&state, move |s| {
        let mut page = s.page(&request)?;
        if let Some(r) = &view {
            r.view_page(&mut page);
        }
        Ok(page)
    })
    .await
}

/// One page of the list of lanes of the timeline.
pub async fn query_lanes(state: CurrentWindow, request: LanesRequest) -> CmdResult<LanesReply> {
    with_store(&state, move |s| s.timeline_lanes(&request)).await
}

/// The bars of some lanes.
pub async fn query_bars(state: CurrentWindow, request: BarsRequest) -> CmdResult<BarsReply> {
    with_store(&state, move |s| s.timeline_bars(&request)).await
}

pub async fn query_facet(state: CurrentWindow, request: FacetRequest) -> CmdResult<Facet> {
    let view = state.host.redacted_view();
    with_store(&state, move |s| {
        let mut facet = s.facet(&request)?;
        if let Some(r) = &view {
            r.view_facet(&mut facet);
        }
        Ok(facet)
    })
    .await
}

pub async fn query_chart(state: CurrentWindow, request: ChartRequest) -> CmdResult<ChartData> {
    with_store(&state, move |s| s.chart(&request)).await
}

pub async fn preview_extractor(state: CurrentWindow, request: ExtractPreviewRequest) -> CmdResult<Bounded<ExtractPreview>> {
    with_store(&state, move |s| s.preview_extractor(&request)).await
}

/// Progress of the running import (the import job's, which the Jobs pane also shows).
pub async fn import_progress(state: CurrentWindow) -> debrief_core::workspace::ProgressSnapshot {
    state.engine.progress()
}

/// The automatic health check: findings, most severe first, with how much of the data it covered.
pub async fn overview(app: App, state: CurrentWindow, request: debrief_core::api::QueryRequest) -> CmdResult<Bounded<Vec<Finding>>> {
    let ql = request.query.ql.clone();
    crate::insights::analysis(&app, &state, "Check the data", "overview", &ql, move |s| s.overview(&request)).await
}

/// The Home dashboard's summary: counts, the history by level with its markers and anomalies, exception groups.
/// An analysis job (Jobs pane, progress and Cancel), because its anomaly and exception analyses scan the events.
pub async fn home_summary(
    app: App,
    state: CurrentWindow,
    request: debrief_core::home::HomeRequest,
) -> CmdResult<debrief_core::home::HomeSummary> {
    let ql = request.query.ql.clone();
    crate::insights::analysis(&app, &state, "Summarise the data", "home", &ql, move |s| {
        debrief_core::home::home_summary(s, &request)
    })
    .await
}

/// Ranges and points found by plugin annotators (reboots, service uptime, ...) overlapping the request, by
/// start time: what they found when they last ran over the store (after each import, see `engine::annotate`).
pub async fn annotations(state: CurrentWindow, request: AnnotationsRequest) -> CmdResult<Vec<AnnotationDto>> {
    Ok(state.host.registry.annotations(&request))
}

/// Runs between lifecycle markers (`[[span]]`): a sorted page for the Runs view plus every span kind's
/// summary over the selection. The request is bounded in the engine (page size, lane list).
pub async fn query_runs(state: CurrentWindow, request: debrief_core::spans::RunsRequest) -> CmdResult<debrief_core::spans::RunsReply> {
    with_store(&state, move |s| s.runs(&request)).await
}

/// The Runs editor's preview of a candidate rule over the loaded data: field errors, warnings, counts, the
/// first runs and anomalies, and what saving writes (the store pairs it like the Runs table).
pub async fn preview_spans(
    state: CurrentWindow,
    request: debrief_core::spans::SpanPreviewRequest,
) -> CmdResult<Bounded<debrief_core::spans::SpanPreview>> {
    with_store(&state, move |s| s.preview_spans(&request)).await
}

/// Import problems of the window's sources (ADR 0014 §5): unreadable timestamps, lines too long, files no
/// importer reads... counted per source and kind, with sample lines and a checked fix where there is one.
pub async fn import_problems(state: CurrentWindow) -> CmdResult<Bounded<Vec<debrief_core::ports::DiagnosticRow>>> {
    if state.engine.opened().is_none() {
        return Ok(Bounded::complete(Vec::new()));
    }
    with_store(&state, |s| s.problems()).await
}

/// How many affected events a proposed fix (a profile override, from the engine or the AI) would repair,
/// checked on the stored events before the user applies it.
pub async fn evaluate_fix(state: CurrentWindow, fix: debrief_core::ports::QuickFix) -> CmdResult<debrief_core::ports::FixEvaluation> {
    with_store(&state, move |s| s.evaluate_fix(&fix)).await
}

/// How far the full-text index is (search covers indexed events only).
pub async fn index_status(state: CurrentWindow) -> CmdResult<debrief_core::ports::IndexStatus> {
    if state.engine.opened().is_none() {
        return Ok(debrief_core::ports::IndexStatus {
            indexed: 0,
            total: 0,
            ready: true,
        });
    }
    with_store(&state, |s| s.index_status()).await
}

/// Delivery counters of the plugins' event subscribers (plugin health).
pub async fn plugin_events(state: CurrentWindow) -> Vec<SubscriberMetrics> {
    state.event_metrics()
}

/// Writes the events matching the query to a file chosen by the user (an export job; Cancel stops it).
pub async fn export_events(app: App, state: CurrentWindow, op: OpId, mut request: ExportRequest) -> CmdResult<u64> {
    let target = crate::paths::WindowGrants::of(&app, state.label())
        .write(&request.path, &[])?
        .path()
        .to_path_buf();
    request.path = target.to_string_lossy().into_owned();
    // The same export already running serves this ask (before the overwrite question: the file exists because that job made it),
    // and another export of the file with other settings is refused.
    let spec = crate::jobs::export_spec_for(&state, "Export events to", &target, &request, request.redact);
    if let Some(id) = crate::jobs::preflight(&app, &spec)? {
        return Ok(id);
    }
    // Checked now, so the dialog can ask to replace the file; the store checks again when it writes.
    debrief_core::overwrite::check_overwrite(&target, request.overwrite)?;
    let redact = request.redact;
    crate::jobs::export(&app, &state, spec, &target, move |store| {
        let result = store.export(&request).map_err(CmdError::from)?;
        log::info!(Format = result.format.as_str(), Events = result.events as u64; "Events exported");
        let path = privacy::safe_path(std::path::Path::new(&result.path));
        let rows = result.events.to_string();
        domain_event(
            "export.written",
            op.as_deref(),
            &[("Export", "events"), ("Format", &result.format), ("Path", &path), ("Rows", &rows)],
        );
        Ok(exported_line(&result, redact))
    })
}

/// "Exported 1204 events (redacted, 3 values masked)": the line the export's message shows.
fn exported_line(result: &debrief_core::api::ExportResult, redacted: bool) -> String {
    let masked: usize = result.redactions.values().sum();
    match (redacted, masked) {
        (true, 1) => format!("Exported {} events (redacted, 1 value masked).", result.events),
        (true, n) => format!("Exported {} events (redacted, {n} values masked).", result.events),
        (false, _) => format!("Exported {} events.", result.events),
    }
}

pub async fn source_context(state: CurrentWindow, request: ContextRequest) -> CmdResult<SourceContext> {
    let view = state.host.redacted_view();
    with_store(&state, move |s| {
        let mut context = s.source_context(&request)?;
        if let Some(r) = &view {
            r.view_context(&mut context);
        }
        Ok(context)
    })
    .await
}

/// The calling window's workspace as a workspace file (its session): the store folder to reopen, the opened
/// roots, the profile and the UI state.
pub(crate) async fn session_of(state: &CurrentWindow, name: String, ui: Value) -> CmdResult<debrief_core::project::ProjectFile> {
    let (roots, store) = match state.engine.opened() {
        Some(s) => {
            let dir = s.store_dir().to_string_lossy().into_owned();
            let saved = crate::sync::blocking("the log store", move || {
                s.save_project(&ProjectManifest::default()).map_err(CmdError::from)
            })
            .await?;
            (saved.roots, Some(dir))
        }
        None => (Vec::new(), None),
    };
    Ok(crate::services::project::session(name, state.profile_doc().toml, roots, store, ui))
}

/// Whether the calling window holds any work: a store with something in it. What cannot be found out counts as work.
pub(crate) async fn holds(state: &CurrentWindow) -> crate::lifecycle::Holds {
    use crate::lifecycle::Holds;
    if state.engine.opened().is_none() {
        return Holds::Nothing;
    }
    match summary_of(state).await {
        Ok(s) if s.sources.is_empty() && s.total == 0 => Holds::Nothing,
        Ok(_) => Holds::Work,
        Err(e) => {
            log::warn!("whether the window holds any work is not known ({e}): it is saved as if it did");
            Holds::Work
        }
    }
}

/// Saves the window's store as a project: `<name>.debriefz`, self-contained (events, sources, diagnostics, the
/// profile, the UI state and reports) and shareable; it opens without the original log files. Written by a
/// file job (it can take a while for a large store): the command returns the job's id at once and the job's
/// value (`jobs_wait`) is the saved project's path and name.
#[allow(clippy::too_many_arguments)] // the command's arguments are its wire contract
pub async fn save_project(
    app: App,
    state: CurrentWindow,
    grants: crate::paths::WindowGrants,
    op: OpId,
    path: String,
    name: String,
    ui: Value,
    reports: Option<Vec<Value>>,
    overwrite: Option<bool>,
) -> CmdResult<u64> {
    crate::share::refuse_bundle_folder(&path)?;
    let target = grants.write(&path, &[debrief_core::package::ARCHIVE_EXTENSION])?;
    let reports = crate::share::parse_reports(reports.unwrap_or_default())?;
    let file = target.path().to_path_buf();
    // "Save" to the project's own file passes `overwrite`; "Save As" over another file asks first.
    debrief_core::overwrite::check_overwrite(&file, overwrite.unwrap_or(false))?;
    let store = state.engine.store()?;
    let manifest = ProjectManifest {
        name: name.clone(),
        profile_overrides: state.profile_doc().toml,
        ..ProjectManifest::default()
    };
    let (n, out) = (name.clone(), file.clone());
    // A file job: the Jobs pane shows the phases and the bytes packed, and Cancel stops the copy of the store.
    let spec = crate::jobs::export_spec("Saving", Some(state.label()), &file);
    let (controls, control) = crate::jobs::store_cancel(Default::default());
    let controls = crate::jobs::with_stage_probe(controls, &control, "Reading the events", "Writing the project file");
    let win = state.arc().clone();
    let app2 = app.clone();
    crate::jobs::start_value(
        &app,
        spec,
        controls,
        move |ctx: &crate::jobs::JobCtx| -> CmdResult<crate::jobs::Done<crate::services::project::SavedProject>> {
            ctx.phase("Saving the notes and reports", crate::jobs::PhaseScale::Indeterminate, 0, 0);
            crate::services::project::write_ui(&store.store_dir(), &ui, &reports)?;
            if ctx.is_cancelled() {
                return Err(CmdError::new(crate::ErrorCode::Cancelled, "saving the project was cancelled"));
            }
            ctx.phase("Preparing the store", crate::jobs::PhaseScale::Indeterminate, 0, 0);
            let bytes = control.scope(|| store.export_project(&manifest, &out)).map_err(CmdError::from)?;
            log::info!(Bytes = bytes; "Project saved");
            // "Save" writes here again without a dialog.
            grants.grant(&out, crate::paths::Access::Write, crate::paths::GrantSource::Project)?;
            win.set_project(Some(path.clone()));
            crate::recent::opened_project(&app2, &path, &n);
            let safe = privacy::safe_path(std::path::Path::new(&path));
            domain_event("project.saved", op.as_deref(), &[("Path", &safe)]);
            Ok(crate::jobs::Done::new(crate::services::project::SavedProject { path, name: n })
                .with_result(crate::jobs::JobResult::file(out.display().to_string())))
        },
    )
}

/// Opens a project the user chose (or one from the recent list): an `.debriefz` (extracted into Debrief's stores
/// folder) or a `.debrief` project folder; its events open without the original log files. Debrief's own workspace
/// files (`.debriefproj`: the autosaved session, the activity log) reopen their store or import their files.
/// An import job does the work and the command returns its id at once; the job's value is the [`OpenedProject`].
pub async fn open_project(app: App, state: CurrentWindow, grants: crate::paths::WindowGrants, op: OpId, path: String) -> CmdResult<u64> {
    start_opening(app, state, grants, op, path, ReadFrom::Store)
}

/// Opens a session or another workspace file whose store could not be opened: its files are read into a new store. The old store is
/// not touched, and a session stays listed, because notes and pasted text may stand only there.
pub async fn read_project_files_again(
    app: App,
    state: CurrentWindow,
    grants: crate::paths::WindowGrants,
    op: OpId,
    path: String,
) -> CmdResult<u64> {
    start_opening(app, state, grants, op, path, ReadFrom::Files)
}

/// Where the events of a workspace file come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReadFrom {
    /// Its store; its files only when the store's folder is gone.
    Store,
    /// Its files, because the person asks for it.
    Files,
}

fn start_opening(
    app: App,
    state: CurrentWindow,
    grants: crate::paths::WindowGrants,
    op: OpId,
    path: String,
    from: ReadFrom,
) -> CmdResult<u64> {
    let recents = crate::recent::recents(&app);
    let file = grants
        .read_or_listed(
            &path,
            &[
                debrief_core::package::ARCHIVE_EXTENSION,
                "debriefproj",
                debrief_core::package::PROJECT_EXTENSION,
            ],
            |p| recents.has_project(p),
        )?
        .path()
        .to_path_buf();
    let is_workspace_file = file.extension().is_some_and(|e| e == "debriefproj");
    let session = app.state::<crate::lifecycle::Lifecycle>().is_session(&file);
    let spec = JobSpec::new(JobKind::Import, "Open the project")
        .window(state.label())
        .link(JobLink::Path { path: path.clone() })
        .keyed(
            crate::jobs::key::JobKey::new("open-project", Some(state.label()))
                .path(&file)
                .finish(),
        );
    let (controls, flag) = crate::engine::import::controls();
    let (handle, win) = (app.clone(), state.clone());
    crate::jobs::start_value(&app, spec, controls, move |ctx: &crate::jobs::JobCtx| {
        let opened = if is_workspace_file {
            open_project_file_in_job(&handle, &win, ctx, &flag, op, file.clone(), path.clone(), from)?
        } else {
            open_store_project_in_job(&handle, &win, ctx, &flag, op, file.clone(), path.clone())?
        };
        if !session {
            // The project's own file: "Save" writes it back without a dialog.
            if let Err(e) = grants.grant(&file, crate::paths::Access::Write, crate::paths::GrantSource::Project) {
                log::debug!("the project file is not writable from this window: {e}");
            }
            win.set_project(Some(path.clone()));
            crate::recent::opened_project(&handle, &path, &opened.name);
        }
        // Last, once the project is open (and annotated): an incomplete time order is repaired by its own job.
        crate::store_pane::order_events_after_open(&handle, &win);
        Ok(crate::jobs::Done::new(opened).with_result(crate::jobs::JobResult::workspace()))
    })
}

/// Opens a saved project (`.debriefz` or `.debrief`) as the window's store, on the calling job's thread.
fn open_store_project_in_job(
    app: &App,
    state: &CurrentWindow,
    ctx: &crate::jobs::JobCtx,
    cancel: &std::sync::atomic::AtomicBool,
    op: OpId,
    file: PathBuf,
    shown: String,
) -> CmdResult<OpenedProject> {
    ctx.message("Opening the project");
    let base = state.engine.profile();
    let dest = state.engine.unpack_root();
    let (store, manifest) = state.engine.host().open_project(&file, &dest, &base).map_err(CmdError::from)?;
    crate::engine::annotate::run_in_job(state, store.as_ref(), ctx, cancel);
    if ctx.is_cancelled() || cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(CmdError::new(crate::ErrorCode::Cancelled, "opening the project was cancelled"));
    }
    let (ui, reports) = crate::services::project::read_ui(&store.store_dir());
    // The project's profile: its overrides merged over the window's (what the store applied).
    let profile = store.active_profile().map_err(CmdError::from)?;
    let doc = if manifest.profile_overrides.trim().is_empty() {
        state.profile_doc()
    } else {
        ProfileDoc {
            name: profile.name.clone(),
            path: None,
            toml: manifest.profile_overrides.clone(),
        }
    };
    apply_window_profile(state, profile)?;
    state.set_profile_doc(doc.clone());
    state.engine.replace(store, StoreKind::Project)?;
    state.set_loaded(true);
    let captures = crate::services::project::captures(&ui);
    crate::paths::grant_read_all(app, state.label(), &captures, crate::paths::GrantSource::Output);
    let summary = summary_now(state)?;
    log::info!(Sources = summary.sources.len() as u64; "Project opened");
    let safe = privacy::safe_path(std::path::Path::new(&shown));
    domain_event("project.opened", op.as_deref(), &[("Path", &safe)]);
    crate::window_manager::import_finished(app, state.label(), summary.total as u64);
    Ok(OpenedProject {
        path: shown,
        name: manifest.name,
        summary,
        profile: doc,
        ui,
        reports,
        missing: Vec::new(),
        read_only: false,
        bundle: None,
        folder: None,
    })
}

/// The window's host and new stores follow `profile`.
fn apply_window_profile(state: &CurrentWindow, profile: Profile) -> CmdResult<()> {
    let compiled = state.host.compile(profile.clone()).map_err(err)?;
    state.host.set_compiled(compiled);
    state.engine.set_profile(profile);
    Ok(())
}

/// Opens a workspace file that was checked already (granted, or Debrief's own: a session, an unpacked bundle's).
/// `shown` is the path as the UI names it. Its store folder is reopened when it is still there; otherwise its
/// files are imported. A store that is there and can't be opened is an error: a new one would hide the notes and the pasted text that
/// stand only in the old one. Grants the window the captures the project's UI state reopens.
#[allow(clippy::too_many_arguments)] // what the two callers know about the file
pub(crate) fn open_project_file_in_job(
    app: &App,
    state: &CurrentWindow,
    ctx: &crate::jobs::JobCtx,
    cancel: &std::sync::atomic::AtomicBool,
    op: OpId,
    file: PathBuf,
    shown: String,
    from: ReadFrom,
) -> CmdResult<OpenedProject> {
    ctx.message("Reading the project");
    let life = app.state::<crate::lifecycle::Lifecycle>();
    // None for a project of the person's. A session stays as it is on the disk, whatever fails on the way.
    let restoring = life.restoring(state.label(), &file).map_err(err)?;
    let project = crate::services::project::load(&file)?;
    // Opening a project marks the bundle folders its sources are in as used now.
    for source in &project.sources {
        crate::share::touch_bundle_folder(std::path::Path::new(source));
    }
    let profile = Profile::from_toml(&project.profile).map_err(|e| CmdError::invalid(e.message).line(e.line))?;
    let doc = ProfileDoc {
        name: profile.name.clone(),
        path: None,
        toml: project.profile.clone(),
    };
    apply_window_profile(state, profile)?;
    state.set_profile_doc(doc.clone());
    let store = project.store.as_deref().map(PathBuf::from);
    let (store_gone, reopen) = match &store {
        None => (true, None),
        Some(dir) => match paddock_env::there(dir.symlink_metadata()) {
            paddock_env::There::No => (true, None),
            _ if from == ReadFrom::Files || crate::lifecycle::sessions::planted("a_store_that_cannot_be_opened_is_replaced") => {
                (false, None)
            }
            paddock_env::There::Yes(_) => (false, Some(dir)),
            paddock_env::There::NotKnown(e) => {
                return Err(CmdError::new(
                    crate::ErrorCode::Io,
                    format!("Debrief can't see whether the saved events are still there: {e}"),
                )
                .hint("Check the folder's drive and permissions, then open it again."));
            }
        },
    };
    let reopened = reopen.is_some();
    if let Some(dir) = reopen {
        // A session's store goes with its window, once no session needs it any more; that of a project the user opens stays.
        let own = restoring.is_some() && dir.starts_with(state.engine.scratch_root());
        let kind = if own { StoreKind::Scratch } else { StoreKind::Project };
        let store = state.engine.reopen(dir, kind, while_locked(ctx, cancel)).map_err(|mut e| {
            e.hint
                .get_or_insert_with(|| "Open it again, or read its files again into a new store.".into());
            e
        })?;
        crate::engine::annotate::run(state, store.as_ref(), &|_| {});
    }
    let mut missing = Vec::new();
    if !reopened {
        let existing: Vec<String> = project.sources.iter().filter(|p| source_exists(p)).cloned().collect();
        missing = project.sources.iter().filter(|p| !source_exists(p)).cloned().collect();
        if !existing.is_empty() {
            let before = crate::engine_errors::HealthSnapshot::new(&state.host.registry.plugins(), &[]);
            let files: Vec<PathBuf> = existing.iter().map(PathBuf::from).collect();
            let report = crate::engine::import::in_job(
                app,
                state,
                ctx,
                cancel,
                &(Box::new(move |store: &dyn debrief_core::ports::Store| store.open(&files)) as crate::engine::import::Start),
            )?;
            after_import(app, state, &before, &report);
        }
    }
    state.set_loaded(true);
    let captures = crate::services::project::captures(&project.ui);
    crate::paths::grant_read_all(app, state.label(), &captures, crate::paths::GrantSource::Output);
    let summary = summary_now(state)?;
    log::info!(Sources = project.sources.len() as u64, Missing = missing.len() as u64; "Project opened");
    let safe = privacy::safe_path(std::path::Path::new(&shown));
    let (sources, missing_n) = (project.sources.len().to_string(), missing.len().to_string());
    domain_event(
        "project.opened",
        op.as_deref(),
        &[("Path", &safe), ("Sources", &sources), ("Missing", &missing_n)],
    );
    crate::window_manager::import_finished(app, state.label(), summary.total as u64);
    // All of it is here: its store, or every file it names when the store is gone.
    if restoring.is_some() {
        if let Some(why) = app
            .state::<crate::jobs::Jobs>()
            .restore(state.label(), project.ui.get(crate::jobs::UI_KEY))
        {
            log::warn!("The jobs of the saved work were not restored as they were: {why}");
        }
    }
    if let Some(restoring) = restoring.filter(|_| reopened || (store_gone && missing.is_empty())) {
        restoring.done();
    }
    Ok(OpenedProject {
        path: shown,
        name: project.name,
        summary,
        profile: doc,
        ui: project.ui,
        reports: project.reports.into_iter().filter_map(|r| serde_json::to_value(r).ok()).collect(),
        missing,
        read_only: false,
        bundle: None,
        folder: None,
    })
}

/// How long a locked store is waited for. The worker of a Debrief that was ended goes within about 1.5 s.
const LOCKED_AT_MOST: Duration = Duration::from_secs(10);
/// How often it is tried in that time.
const LOCKED_LOOK: Duration = Duration::from_millis(200);

/// Asked while another process has the store locked: waits a moment and says whether to try again. Cancel ends it.
fn while_locked<'a>(ctx: &'a crate::jobs::JobCtx, cancel: &'a std::sync::atomic::AtomicBool) -> impl FnMut() -> CmdResult<bool> + 'a {
    let mut since = None;
    move || {
        if ctx.is_cancelled() || cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(CmdError::new(crate::ErrorCode::Cancelled, "opening the project was cancelled"));
        }
        let since = *since.get_or_insert_with(|| {
            log::info!("The store is still locked by another program: waiting for it");
            ctx.message("Waiting until another program lets go of the saved events");
            Instant::now()
        });
        if since.elapsed() >= LOCKED_AT_MOST {
            return Ok(false);
        }
        std::thread::sleep(LOCKED_LOOK);
        Ok(true)
    }
}

/// Whether a project's source still exists (an archive member: its archive).
fn source_exists(p: &str) -> bool {
    let file = p.split("!/").next().unwrap_or(p);
    std::path::Path::new(file).exists()
}

/// Turns live tail on or off for the calling window. While on, the opened
/// files and folders are watched (OS events, or polling for network shares
/// and after a watcher error); appended lines are read by the store and
/// `debrief://workspace-changed` is emitted to this window (at most about four per
/// second). Returns how many folders are watched.
pub async fn set_live(app: App, state: CurrentWindow, enabled: bool, options: Option<live::LiveOptions>) -> CmdResult<usize> {
    let window = state.arc().clone();
    crate::runtime::spawn_blocking(move || live::set(&app, &window, enabled, options.unwrap_or_default()))
        .await
        .map_err(err)?
}

/// Paths waiting to be opened in the calling window (launch arguments, files
/// opened from the OS, a restored session). Projects and workspace files should be opened
/// with `open_project`, others with `open_paths`. Only Rust queues them, so they are granted to the
/// window as they are handed over.
pub async fn take_pending_open(state: CurrentWindow, grants: crate::paths::WindowGrants) -> CmdResult<Vec<String>> {
    let pending = state.take_pending();
    for p in &pending {
        let _ = grants.grant(
            std::path::Path::new(p),
            crate::paths::Access::Read,
            crate::paths::GrantSource::CommandLine,
        );
    }
    Ok(pending)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lifecycle::keep::{Asks, Kept};
    use crate::test_support::Json as _;
    use crate::test_support::Now as _;
    use crate::test_support::{block, main_window, samples, test_app, window, TempDir};
    use crate::windows::{queue_open, Windows};
    use debrief_core::ports::timeline::{BarsOf, LaneOrder};
    use debrief_core::query::Query;
    use debrief_core::DEFAULT_PROFILE_TOML;
    use serde_json::json;

    /// An app whose main workspace has `paths` opened, as the UI does after startup.
    fn opened(dir: Option<PathBuf>, paths: &[PathBuf]) -> App {
        opened_in(test_app(dir), paths)
    }

    fn opened_in(app: App, paths: &[PathBuf]) -> App {
        main_window(&app).queue(crate::instance::existing(paths));
        let pending = take_pending_open(main_window(&app), crate::paths::WindowGrants::of(app.handle(), "main"))
            .now()
            .unwrap();
        crate::test_support::finished(&app, block(open_paths(app.handle().clone(), main_window(&app), pending)))
            .unwrap()
            .json();
        app
    }

    fn page(limit: usize, query: Query) -> PageQuery {
        debrief_core::ports::ReadQuery::first(query, limit).page
    }

    #[test]
    fn the_export_line_counts_events_and_masked_values() {
        let r = |n: usize| debrief_core::api::ExportResult {
            format: "csv".into(),
            path: "x".into(),
            events: 7,
            redactions: [("email".to_string(), n)].into_iter().collect(),
        };
        assert_eq!(exported_line(&r(0), false), "Exported 7 events.");
        assert_eq!(exported_line(&r(1), true), "Exported 7 events (redacted, 1 value masked).");
        assert_eq!(exported_line(&r(3), true), "Exported 7 events (redacted, 3 values masked).");
    }

    /// Opening returns the job's id at once; the import, the summary and the notification are the job's. The summary
    /// is what `jobs_wait` hands the UI, and the job stays a workspace result so View still opens it.
    #[test]
    fn opening_and_reloading_return_at_once_and_the_job_carries_the_summary() {
        let dir = TempDir::new("open-fast");
        let app = test_app(Some(dir.0.clone()));
        let st = || main_window(&app);
        crate::paths::allow_under(app.handle(), "main", &samples());
        let files = vec![samples().join("serilog-clef").to_string_lossy().into_owned()];
        let started = crate::test_support::returns_fast(app.handle(), "open_paths", open_paths(app.handle().clone(), st(), files));
        let end = crate::test_support::job_end(&app, started.unwrap());
        assert_eq!(end.state, crate::jobs::JobState::Done, "{end:?}");
        let Some(crate::jobs::JobResult::Workspace { detail: Some(summary) }) = end.result else {
            panic!("an open job ends with the workspace summary: {end:?}");
        };
        assert!(summary["total"].as_u64().unwrap() > 0);
        assert!(!summary["sources"].as_array().unwrap().is_empty());
        assert!(!st().is_pristine(), "the post-processing ran inside the job");

        let started = crate::test_support::returns_fast(app.handle(), "reload_workspace", reload_workspace(app.handle().clone(), st()));
        let reloaded = crate::test_support::job_value(&app, started.unwrap()).unwrap();
        assert_eq!(reloaded["total"], summary["total"]);
    }

    /// A project that cannot be opened is reported by its job (with the reason), not by the command, which has
    /// already returned.
    #[test]
    fn a_damaged_project_fails_its_job_with_the_reason() {
        let dir = TempDir::new("open-bad");
        let app = test_app(Some(dir.0.join("profiles")));
        crate::paths::allow_under(app.handle(), "w-2", &dir.0);
        std::fs::write(dir.0.join("bad.debriefz"), "not a zip").unwrap();
        std::fs::write(
            dir.0.join("bad.debriefproj"),
            r#"{"version":1,"name":"x","sources":[],"profile":"[parse"}"#,
        )
        .unwrap();
        for name in ["bad.debriefz", "bad.debriefproj"] {
            let w2 = crate::windows::CurrentWindow::of(app.handle(), "w-2").unwrap();
            let started = crate::test_support::returns_fast(
                app.handle(),
                "open_project",
                open_project(
                    app.handle().clone(),
                    w2,
                    crate::paths::WindowGrants::of(app.handle(), "w-2"),
                    OpId::default(),
                    dir.0.join(name).to_string_lossy().into_owned(),
                ),
            );
            let end = crate::test_support::job_end(&app, started.unwrap());
            assert_eq!(end.state, crate::jobs::JobState::Failed, "{name}: {end:?}");
            assert!(!end.error.unwrap_or_default().is_empty(), "{name}: the job says why");
        }
        let w2 = crate::windows::CurrentWindow::of(app.handle(), "w-2").unwrap();
        assert!(w2.is_pristine(), "a failed open leaves the window as it was");
    }

    /// Imports run one at a time per window: a second open waits in the queue while one runs (and the command returns at
    /// once), Cancel takes it out before it reads anything, and the next one runs when the first ends.
    #[test]
    fn a_second_import_waits_for_the_running_one_and_cancel_removes_it() {
        use crate::jobs::{Controls, Done, JobKind, JobSpec, JobState, Jobs};
        let dir = TempDir::new("open-queue");
        let app = test_app(Some(dir.0.clone()));
        let st = || main_window(&app);
        crate::paths::allow_under(app.handle(), "main", &samples());
        let (release, hold) = std::sync::mpsc::channel::<()>();
        let (running, is_running) = std::sync::mpsc::channel::<()>();
        let blocker = crate::jobs::spawn(
            app.handle(),
            JobSpec::new(JobKind::Import, "an import that is running").window("main"),
            Controls::default(),
            move |_| -> Result<Done<()>, String> {
                let _ = running.send(());
                // Held until the test lets go (or ends: the sender is dropped).
                let _ = hold.recv();
                Ok(Done::new(()))
            },
        )
        .unwrap();
        paddock_testkit::recv("the first import to be running", &is_running);

        let open = |name: &str| {
            let files = vec![samples().join(name).to_string_lossy().into_owned()];
            crate::test_support::returns_fast(app.handle(), "open_paths", open_paths(app.handle().clone(), st(), files)).unwrap()
        };
        let (cancelled, kept) = (open("csv"), open("log4net"));
        let jobs = app.state::<Jobs>();
        let state_of = |id: u64| jobs.state_of(crate::jobs::JobId(id));
        assert_eq!(
            (state_of(cancelled), state_of(kept)),
            (Some(JobState::Queued), Some(JobState::Queued))
        );
        jobs.cancel(crate::jobs::JobId(cancelled)).unwrap();
        assert_eq!(crate::test_support::job_end(&app, cancelled).state, JobState::Cancelled);

        release.send(()).unwrap();
        assert_eq!(crate::test_support::job_end(&app, blocker.0).state, JobState::Done);
        let summary = crate::test_support::job_value(&app, kept).unwrap();
        let names: Vec<String> = summary["sources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["name"].to_string())
            .collect();
        assert!(
            !names.is_empty() && names.iter().all(|n| !n.contains("csv")),
            "the cancelled open read nothing: {names:?}"
        );
    }

    #[test]
    fn commands_round_trip() {
        let dir = TempDir::new("cmds");
        let app = opened(
            Some(dir.0.clone()),
            &[samples().join("serilog-clef"), PathBuf::from("/does/not/exist")],
        );
        let st = || main_window(&app);

        let summary = block(workspace_summary(st())).unwrap().json();
        assert_eq!(summary["sources"].as_array().unwrap().len(), 2);
        assert_eq!(summary["profileName"], "Default (Serilog)");

        let summary = crate::test_support::finished(
            &app,
            block(open_paths(
                app.handle().clone(),
                st(),
                vec![samples().join("log4net").to_string_lossy().into_owned()],
            )),
        )
        .unwrap()
        .json();
        assert_eq!(summary["sources"].as_array().unwrap().len(), 3);
        assert!(
            crate::test_support::finished(&app, block(open_paths(app.handle().clone(), st(), vec!["/does/not/exist".into()])))
                .unwrap_err()
                .contains("does/not/exist")
        );

        let p = block(query_page(st(), page(5, Query::default()))).unwrap().json();
        assert_eq!(p["rows"].as_array().unwrap().len(), 5);
        assert!(p["rows"][0]["sourceName"].is_string());
        let bad = Query {
            text: "(".into(),
            regex: true,
            ..Default::default()
        };
        assert!(block(query_page(st(), page(5, bad))).is_err());

        let asked = LanesRequest::first(Query::default(), LaneOrder::Events, 50).unwrap();
        let lanes = block(query_lanes(st(), asked)).unwrap();
        assert!(!lanes.lanes.parts().0.is_empty());
        let asked = lanes.bars(Query::default(), BarsOf::Together, 50).unwrap();
        assert!(!block(query_bars(st(), asked)).unwrap().rows[0].bars.is_empty());
        let facet: FacetRequest = serde_json::from_value(json!({"field": "MachineName"})).unwrap();
        let values = block(query_facet(st(), facet)).unwrap().values;
        assert_eq!((values.is_complete(), values.parts().0.len()), (true, 2));
        let chart: ChartRequest = serde_json::from_value(json!({"chartId": "events-by-level"})).unwrap();
        assert!(block(query_chart(st(), chart)).unwrap().json()["series"]["result"].is_array());
        let preview: ExtractPreviewRequest = serde_json::from_value(json!({"toml": DEFAULT_PROFILE_TOML, "extractor": "x"})).unwrap();
        assert!(block(preview_extractor(st(), preview)).unwrap().json()["result"]["error"].is_string());

        let id = summary["sources"][0]["id"].as_u64().unwrap() as u32;
        let summary = block(remove_source(st(), id)).unwrap().json();
        assert_eq!(summary["sources"].as_array().unwrap().len(), 2);
        let summary = crate::test_support::finished(&app, block(reload_workspace(app.handle().clone(), st())))
            .unwrap()
            .json();
        assert_eq!(summary["sources"].as_array().unwrap().len(), 2);
        let summary = block(close_everything(app.handle().clone(), st())).unwrap().json();
        assert_eq!(summary["total"], 0);
    }

    #[test]
    fn runs_and_their_preview_of_the_calling_window() {
        let dir = TempDir::new("runs");
        let line = |t: &str, msg: &str, pid: u32| {
            format!("{{\"@t\":\"2026-10-14T{t}Z\",\"@mt\":\"{msg}\",\"ProcessId\":{pid},\"MachineName\":\"WEB01\"}}\n")
        };
        let text = [
            line("10:00:00", "Application started", 1),
            line("10:01:00", "Application started", 2),
            line("10:05:00", "working", 1),
            line("10:09:00", "Application stopped", 1),
            line("10:10:00", "working", 2),
        ]
        .concat();
        std::fs::write(dir.0.join("app.clef"), text).unwrap();
        let app = opened(None, std::slice::from_ref(&dir.0));

        let req: debrief_core::spans::RunsRequest = serde_json::from_value(json!({"sort": "duration", "descending": true})).unwrap();
        let reply = serde_json::to_value(block(query_runs(main_window(&app), req)).unwrap()).unwrap();
        // The wire shape the UI reads.
        let (runs, summaries) = (&reply["runs"]["result"], &reply["summaries"]["result"]);
        assert_eq!(runs.as_array().unwrap().len(), 2);
        assert_eq!(summaries[0]["kind"], "run");
        assert_eq!(summaries[0]["closed"], 1);
        assert_eq!(summaries[0]["open"], 1);
        let first = &runs[0];
        assert_eq!(first["run"]["status"], "closed");
        assert_eq!(first["run"]["durationMs"], 9 * 60_000);
        assert_eq!(first["run"]["start"]["message"], "Application started");
        assert_eq!(first["instance"], "1");
        assert_eq!(runs[1]["run"]["status"], "open");
        // Another window has its own (empty) workspace.
        window(&app, "w-2");
        let other = crate::windows::CurrentWindow::of(app.handle(), "w-2").unwrap();
        assert_eq!(block(query_runs(other, Default::default())).unwrap().runs.parts().0.len(), 0);
    }
    #[test]
    fn problems_fixes_and_the_index_of_the_calling_window() {
        let dir = TempDir::new("problems");
        std::fs::write(
            dir.0.join("odd.log"),
            "14.10.2026 10:00:00 INFO first\n14.10.2026 10:00:01 INFO second\n",
        )
        .unwrap();
        let app = test_app(None);
        // Nothing opened: nothing to report, without starting the store.
        assert!(block(import_problems(main_window(&app))).unwrap().parts().0.is_empty());
        assert!(block(index_status(main_window(&app))).unwrap().ready);
        crate::paths::allow_under(app.handle(), "main", &dir.0);
        crate::test_support::finished(
            &app,
            block(open_paths(
                app.handle().clone(),
                main_window(&app),
                vec![dir.0.to_string_lossy().into_owned()],
            )),
        )
        .unwrap();
        let problems = block(import_problems(main_window(&app))).unwrap();
        assert!(!problems.parts().0.is_empty(), "the unreadable timestamps are a problem");
        let fix: debrief_core::ports::QuickFix =
            serde_json::from_value(json!({"parserOverride": "[format]\ntimestamp_formats = ['%d.%m.%Y %H:%M:%S']\n"})).unwrap();
        let e = block(evaluate_fix(main_window(&app), fix)).unwrap();
        assert!(
            e.fixed <= e.checked && (e.checked > 0 || !e.notes.is_empty()),
            "the store says what it checked: {e:?}"
        );
        let bad: debrief_core::ports::QuickFix = serde_json::from_value(json!({"parserOverride": "[format"})).unwrap();
        assert_eq!(
            block(evaluate_fix(main_window(&app), bad)).unwrap_err().code,
            crate::ErrorCode::Invalid
        );
        let index = block(index_status(main_window(&app))).unwrap();
        assert!(index.indexed <= index.total, "{index:?}");
    }

    #[test]
    fn event_metrics_and_annotations_of_the_calling_window() {
        let app = test_app(None);
        // The built-in plugins subscribe to nothing yet; metrics are a list either way.
        let metrics = plugin_events(main_window(&app)).now();
        assert!(metrics.iter().all(|m| !m.plugin.is_empty()));
        // Annotators do not run over the store yet: nothing is stored, nothing fails.
        assert!(block(annotations(main_window(&app), AnnotationsRequest::default()))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn plugins_and_export() {
        let dir = TempDir::new("export");
        let app = opened(
            Some(dir.0.clone()),
            &[samples().join("windows").join("registry-export.reg"), samples().join("csv")],
        );
        let st = || main_window(&app);
        crate::paths::allow_under(app.handle(), "main", &dir.0);
        let summary = block(workspace_summary(st())).unwrap().json();
        assert!(summary["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == "net.decryptology.registry"));
        assert!(summary["sources"].as_array().unwrap().iter().any(|s| s["importer"] == "registry"));
        assert_eq!(summary["exporters"].as_array().unwrap().len(), 2);

        let out = dir.0.join("events.clef");
        let req: ExportRequest = serde_json::from_value(json!({"format": "clef", "path": out.to_string_lossy()})).unwrap();
        let job = crate::test_support::returns_fast(
            app.handle(),
            "export_events",
            export_events(app.handle().clone(), st(), OpId::default(), req),
        )
        .unwrap();
        assert_eq!(
            crate::test_support::job_done(&app, job),
            format!("Exported {} events.", summary["total"])
        );
        assert!(std::fs::read_to_string(&out).unwrap().lines().count() > 0);
        let bad: ExportRequest = serde_json::from_value(json!({"format": "pdf", "path": dir.0.join("x.pdf").to_string_lossy()})).unwrap();
        // What only the engine knows (the format) fails the job, with the reason.
        let job = block(export_events(app.handle().clone(), st(), OpId::default(), bad)).unwrap();
        let end = crate::test_support::job_end(&app, job);
        assert_eq!(end.state, crate::jobs::JobState::Failed);
        assert!(end.error.unwrap_or_default().contains("unknown export format"));
    }

    fn save(
        app: &App,
        label: &str,
        path: &str,
        name: &str,
        ui: Value,
        reports: Option<Vec<Value>>,
        overwrite: Option<bool>,
    ) -> CmdResult<crate::services::project::SavedProject> {
        let st = crate::windows::CurrentWindow::of(app.handle(), label).unwrap();
        let started = crate::test_support::returns_fast(
            app.handle(),
            "save_project",
            save_project(
                app.handle().clone(),
                st,
                crate::paths::WindowGrants::of(app.handle(), label),
                OpId::default(),
                path.to_string(),
                name.to_string(),
                ui,
                reports,
                overwrite,
            ),
        );
        crate::test_support::finished(app, started).map(|v| serde_json::from_value(v).expect("the saved project"))
    }

    fn open(app: &App, label: &str, path: &str) -> CmdResult<Value> {
        let st = crate::windows::CurrentWindow::of(app.handle(), label).unwrap();
        crate::test_support::finished(
            app,
            block(open_project(
                app.handle().clone(),
                st,
                crate::paths::WindowGrants::of(app.handle(), label),
                OpId::default(),
                path.to_string(),
            )),
        )
    }

    /// A project is the store saved as an `.debriefz`: it opens without the log files, with its profile, view and
    /// reports.
    #[test]
    fn projects_are_self_contained_and_open_without_their_files() {
        let dir = TempDir::new("project");
        let logs = dir.0.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
            std::fs::create_dir_all(to).unwrap();
            for f in std::fs::read_dir(from).unwrap().flatten() {
                if f.path().is_dir() {
                    copy_dir(&f.path(), &to.join(f.file_name()));
                } else {
                    std::fs::copy(f.path(), to.join(f.file_name())).unwrap();
                }
            }
        }
        copy_dir(&samples().join("log4net"), &logs);
        let app = test_app(Some(dir.0.join("profiles")));
        crate::paths::allow_under(app.handle(), "main", &dir.0);
        let st = || main_window(&app);
        let opened = crate::test_support::finished(
            &app,
            block(open_paths(app.handle().clone(), st(), vec![logs.to_string_lossy().into_owned()])),
        )
        .unwrap();
        assert!(opened["total"].as_u64().unwrap() > 0, "{:?}", opened["unrecognized"]);
        let shared = || app.state::<crate::AppState>();
        crate::test_support::job_done(
            &app,
            crate::profile::save_profile(
                app.handle().clone(),
                shared(),
                st(),
                OpId::default(),
                "name = 'Project profile'".into(),
            )
            .now()
            .unwrap(),
        );
        let total = block(workspace_summary(st())).unwrap().total;
        assert!(total > 0);
        let file = dir.0.join("incident.debriefz").to_string_lossy().into_owned();
        let report = || Some(vec![json!({"id": "r1", "title": "R"})]);
        let saved = save(&app, "main", &file, "Incident", json!({"bookmarks": [3]}), report(), None).unwrap();
        assert_eq!(saved.name, "Incident");
        // "Save As" over an existing file is refused until confirmed; "Save" to it passes `overwrite`.
        let again = save(&app, "main", &file, "Incident", json!({}), None, None);
        assert_eq!(again.unwrap_err().code, crate::ErrorCode::FileExists);
        save(&app, "main", &file, "Incident", json!({"bookmarks": [3]}), report(), Some(true)).unwrap();
        assert_eq!(st().project().as_deref(), Some(file.as_str()));
        // Only projects are written, and reports must be valid.
        assert!(save(
            &app,
            "main",
            &dir.0.join("x.debriefproj").to_string_lossy(),
            "x",
            Value::Null,
            None,
            None
        )
        .is_err());
        assert!(save(&app, "main", &file, "x", Value::Null, Some(vec![json!({})]), Some(true)).is_err());

        let ctx: ContextRequest = serde_json::from_value(json!({"recordId": 5, "before": 1, "after": 1})).unwrap();
        assert!(!block(source_context(st(), ctx)).unwrap().lines.parts().0.is_empty());

        // The log files go away; the project opens in another window all the same.
        std::fs::remove_dir_all(&logs).unwrap();
        crate::paths::allow_under(app.handle(), "w-2", &dir.0);
        let opened = open(&app, "w-2", &file).unwrap();
        assert_eq!(opened["name"], "Incident");
        assert_eq!(opened["ui"]["bookmarks"][0], 3);
        assert_eq!(opened["reports"][0]["title"], "R");
        assert_eq!(opened["profile"]["name"], "Project profile");
        assert_eq!(opened["summary"]["total"], json!(total));
        assert!(opened["missing"].as_array().unwrap().is_empty());
        let w2 = crate::windows::CurrentWindow::of(app.handle(), "w-2").unwrap();
        assert_eq!(crate::profile::get_profile(w2).now().unwrap().name, "Project profile");
        // Missing and damaged projects are refused with a message.
        assert!(open(&app, "w-2", &dir.0.join("nope.debriefz").to_string_lossy()).is_err());
        std::fs::write(dir.0.join("bad.debriefz"), "not a zip").unwrap();
        assert!(open(&app, "w-2", &dir.0.join("bad.debriefz").to_string_lossy()).is_err());
        std::fs::write(
            dir.0.join("bad.debriefproj"),
            r#"{"version":1,"name":"x","sources":[],"profile":"[parse"}"#,
        )
        .unwrap();
        assert!(open(&app, "w-2", &dir.0.join("bad.debriefproj").to_string_lossy()).is_err());
        block(close_everything(app.handle().clone(), st())).unwrap();
        assert!(st().project().is_none());
    }

    /// An imported workspace's autosaved session, saved to a file: the app, the session, the file, the folder that holds it and
    /// the workspace's event total.
    fn a_saved_session() -> (App, debrief_core::project::ProjectFile, PathBuf, TempDir, usize) {
        a_saved_session_of(crate::lifecycle::InstanceScope::Main, std::process::id())
    }

    /// The same where Debrief runs in `scope` as the process `pid`.
    fn a_saved_session_of(
        scope: crate::lifecycle::InstanceScope,
        pid: u32,
    ) -> (App, debrief_core::project::ProjectFile, PathBuf, TempDir, usize) {
        let dir = TempDir::new("session-store");
        let life = crate::lifecycle::Lifecycle::begin_with(Some(dir.0.join("data")), true, scope, pid, &|_| crate::lifecycle::Look::Gone);
        let app = crate::test_support::test_app_with(None, |p| p.lifecycle = life.into());
        let app = opened_in(app, &[samples().join("log4net")]);
        let total = block(workspace_summary(main_window(&app))).unwrap().total;
        let session = block(session_of(&main_window(&app), "Last session".into(), json!({"zoom": 1}))).unwrap();
        assert!(session.store.is_some() && !session.sources.is_empty());
        // The import is on record in the window's own saved work. Here that one names no store, so that only the next one does.
        let own = debrief_core::project::ProjectFile {
            store: None,
            sources: Vec::new(),
            ..session.clone()
        };
        let life = app.state::<crate::lifecycle::Lifecycle>();
        life.save_session("main", &own, crate::lifecycle::Holds::Work).unwrap();
        // Saved by another process, or by an earlier one.
        let (_, file) = crate::lifecycle::SessionStore::new(dir.0.join("data")).save_new(&session).unwrap();
        (app, session, file, dir, total)
    }

    /// Opens the session file in the window `label`.
    fn reopen(app: &App, label: &str, file: PathBuf) -> OpenedProject {
        try_reopen(app, label, file).unwrap()
    }

    fn try_reopen(app: &App, label: &str, file: PathBuf) -> CmdResult<OpenedProject> {
        try_open_from(app, label, file, ReadFrom::Store)
    }

    fn try_open_from(app: &App, label: &str, file: PathBuf, from: ReadFrom) -> CmdResult<OpenedProject> {
        let w = crate::windows::CurrentWindow::of(app.handle(), label).unwrap();
        open_project_file_in_job(
            app.handle(),
            &w,
            &crate::jobs::JobCtx::detached(),
            &std::sync::atomic::AtomicBool::new(false),
            OpId::default(),
            file,
            String::new(),
            from,
        )
    }

    // The two cases were one test of three imports in a row, stopped at 92.5 s on the loaded CI Mac (run 8061: the import 29.6 s,
    // the reopen 12.4 s, the import again 20 s; 1.4-2.1 s in all on a quiet Mac). One test each (ADR 0103): an import and one step.

    /// The autosaved session names the store folder: reopening it reopens the store instead of importing again.
    #[test]
    fn a_session_reopens_its_store() {
        let (app, _, file, _dir, total) = a_saved_session();
        let opened = reopen(&app, "w-2", file);
        assert_eq!(opened.summary.total, total);
        assert_eq!(opened.ui["zoom"], 1);
    }

    /// The job that rebuilds the names can outlive the window's store: it opens no other one.
    #[test]
    fn a_names_job_opens_no_store_after_the_window_closed_its_own() {
        let (app, ..) = a_saved_session();
        let w = crate::windows::CurrentWindow::of(app.handle(), "main").unwrap();
        w.engine.shutdown(true);
        crate::names::schedule_rebuild(app.handle(), "main");
        let jobs = app.state::<crate::jobs::Jobs>().clone();
        for id in jobs.find_active(|j| j.kind == crate::jobs::JobKind::Names) {
            assert_eq!(
                jobs.wait_end(id).state,
                crate::jobs::JobState::Cancelled,
                "the window closed: no failure"
            );
        }
        assert!(w.engine.opened().is_none(), "the names job opened a new store");
    }

    /// Its store gone, the session imports its files again.
    #[test]
    fn a_session_whose_store_is_gone_imports_its_files_again() {
        let (app, session, file, dir, total) = a_saved_session();
        let mut gone = session;
        gone.store = Some(dir.0.join("no-store").to_string_lossy().into_owned());
        gone.save(&file).unwrap();
        let opened = reopen(&app, "w-3", file);
        assert_eq!(opened.summary.total, total);
    }

    /// Debrief with a data folder, and a session of its main window, whose `broken` part keeps it from being restored. The session's file.
    fn a_session_that_fails(broken: impl FnOnce(&mut debrief_core::project::ProjectFile)) -> (App, PathBuf, TempDir) {
        let (app, mut session, file, dir, _) = a_saved_session();
        app.state::<Windows>().get_or_create("main").unwrap().shutdown(true);
        broken(&mut session);
        session.save(&file).unwrap();
        (app, file, dir)
    }

    fn autosave(app: &App, label: &str) {
        let w = crate::windows::CurrentWindow::of(app.handle(), label).unwrap();
        block(crate::lifecycle::save_session(app.handle(), w, Value::Null, None)).unwrap();
    }

    /// The sessions that could not be opened, as Home lists them.
    fn listed(app: &App) -> Vec<debrief_core::project::ProjectFile> {
        crate::lifecycle::keep::tests::listed(app.state::<crate::lifecycle::Lifecycle>())
    }

    /// The window is empty after a session could not be restored: neither its autosave nor "Restart", which saves first, loses it.
    #[test]
    fn the_autosave_of_an_empty_window_keeps_the_session_that_could_not_be_restored() {
        let (app, file, _dir) = a_session_that_fails(|s| s.profile = "not a profile [".into());
        assert!(try_reopen(&app, "w-2", file).is_err(), "it cannot be restored");
        autosave(&app, "w-2");
        assert_eq!(listed(&app).len(), 1, "the saved session is kept");
        let w = crate::windows::CurrentWindow::of(app.handle(), "w-2").unwrap();
        // A page that asks for something opens an empty store: still no work.
        w.engine.store().unwrap();
        autosave(&app, "w-2");
        assert_eq!(listed(&app)[0].profile, "not a profile [");
    }

    /// The store of a session is gone and one of its files too: what is left opens, and the session waits for the file to come back.
    #[test]
    fn a_session_with_a_missing_file_goes_on_waiting() {
        for lost in [false, true] {
            let mut away = PathBuf::new();
            let (app, file, _dir) = a_session_that_fails(|s| {
                let store = PathBuf::from(s.store.as_ref().unwrap());
                away = store.with_file_name("away.log");
                s.store = Some(store.with_file_name("gone").to_string_lossy().into_owned());
                if lost {
                    s.sources.push(away.to_string_lossy().into_owned());
                }
            });
            let opened = reopen(&app, "w-2", file);
            assert!(opened.summary.total > 0);
            assert_eq!(opened.missing.len(), usize::from(lost));
            autosave(&app, "w-2");
            let listed = listed(&app);
            assert_eq!(listed.len(), usize::from(lost), "a file is missing: {lost}");
            assert!(listed.iter().all(|s| s.sources.iter().any(|p| std::path::Path::new(p) == away)));
        }
    }

    /// A session whose store is there and can't be opened: nothing takes its place by itself, and the session stays listed. Its files
    /// are read again only when the person asks, and the old store stays then too: its notes are nowhere else.
    #[test]
    fn a_store_that_cannot_be_opened_is_replaced_only_when_the_person_asks() {
        let mut damaged = PathBuf::new();
        let (app, file, _dir) = a_session_that_fails(|s| {
            damaged = PathBuf::from(s.store.as_ref().unwrap()).with_file_name("damaged");
            std::fs::create_dir_all(&damaged).unwrap();
            std::fs::write(damaged.join("data.duckdb"), "no database").unwrap();
            s.store = Some(damaged.to_string_lossy().into_owned());
        });
        let life = app.state::<crate::lifecycle::Lifecycle>();
        let stays = || crate::lifecycle::keep::tests::stays(life, &damaged);
        let refused = try_reopen(&app, "w-2", file.clone()).unwrap_err();
        assert!(refused.hint.is_some(), "it names a next step: {refused}");
        let w = crate::windows::CurrentWindow::of(app.handle(), "w-2").unwrap();
        assert!(w.engine.opened().is_none(), "no new store by itself");
        assert_eq!((listed(&app).len(), stays()), (1, Some(crate::lifecycle::keep::Kept::Session)));

        let opened = try_open_from(&app, "w-2", file, ReadFrom::Files).unwrap();
        assert!(opened.summary.total > 0, "its files are read again");
        autosave(&app, "w-2");
        assert_eq!((listed(&app).len(), stays()), (1, Some(crate::lifecycle::keep::Kept::Session)));
    }

    /// Debrief is killed while it reads three files, and one of them was read before. The saved work names the import before it begins; the
    /// next start opens the work and offers Retry, which reads the two others and no event twice.
    #[test]
    fn an_import_that_was_cut_off_is_named_and_retry_reads_the_rest() {
        let logs = TempDir::new("cut-off-logs");
        let files: Vec<String> = (1..=3)
            .map(|n| {
                let file = logs.0.join(format!("{n}.log"));
                std::fs::write(&file, format!("2026-01-0{n} 10:00:00,000 INFO line of {n}\n")).unwrap();
                file.to_string_lossy().into_owned()
            })
            .collect();
        let dir = TempDir::new("cut-off");
        let begin = |pid| {
            let life = crate::lifecycle::Lifecycle::begin_with(
                Some(dir.0.join("data")),
                false,
                crate::lifecycle::InstanceScope::Main,
                pid,
                &|_| crate::lifecycle::Look::Gone,
            );
            crate::test_support::test_app_with(None, |p| p.lifecycle = life.into())
        };
        let app = opened_in(begin(1), &[PathBuf::from(&files[0])]);
        let w = main_window(&app);
        let killed = dir.0.join("as-it-was-when-killed");
        let (sessions, copy) = (dir.0.join("data").join("sessions"), killed.clone());
        let start: crate::engine::import::Start = Box::new(move |_| {
            // The import would begin now.
            std::fs::copy(sessions.join("1").join(SESSION), &copy)?;
            Err(debrief_core::ports::StoreError::Engine("killed".into()))
        });
        block(crate::engine::import::run(app.handle(), &w, open_spec(&files), start)).unwrap_err();
        app.state::<Windows>().get_or_create("main").unwrap().shutdown(true);
        std::fs::copy(&killed, dir.0.join("data").join("sessions").join("1").join(SESSION)).unwrap();

        let app = begin(2);
        let last = app.state::<crate::lifecycle::Lifecycle>().open_last();
        let [(_, file)] = last.as_slice() else {
            panic!("one piece of work: {last:?}")
        };
        assert_eq!(reopen(&app, "main", file.clone()).summary.total, 1, "the file that was read");
        let record = serde_json::to_value(app.state::<crate::jobs::Jobs>().record("main")).unwrap();
        let cut: Vec<crate::jobs::model::Job> = record["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|job| job["state"] == "interrupted")
            .map(|job| serde_json::from_value(job.clone()).unwrap())
            .collect();
        assert_eq!(cut.len(), 1, "{record}");
        retry_import(app.handle(), &cut[0]).unwrap();
        let pending = main_window(&app).take_pending();
        assert_eq!(pending.len(), 3);
        let app = opened_in(app, &pending.iter().map(PathBuf::from).collect::<Vec<_>>());
        assert_eq!(block(workspace_summary(main_window(&app))).unwrap().total, 3, "each line once");
    }

    /// A window with files and pasted text closes everything: nothing of it stays in Debrief's folder, nothing comes back at the next
    /// start, and the window goes on empty.
    #[test]
    fn closing_everything_leaves_nothing_of_it_behind() {
        paddock_testkit::only_on_ci!("removes a session and its store");
        let dir = TempDir::new("close-everything");
        let life =
            crate::lifecycle::Lifecycle::begin_with(Some(dir.0.join("data")), false, crate::lifecycle::InstanceScope::Main, 1, &|_| {
                crate::lifecycle::Look::Gone
            });
        let app = crate::test_support::test_app_with(None, |p| p.lifecycle = life.into());
        let (h, w) = (app.handle().clone(), main_window(&app));
        let pasted = crate::paste::paste_log(
            h.clone(),
            w.clone(),
            OpId::default(),
            "2026-10-14 10:00:00 INFO mine\n".into(),
            None,
        );
        crate::test_support::finished(&app, block(pasted)).unwrap();
        autosave(&app, "main");
        let stores = w.engine.scratch_root().to_path_buf();
        let text = crate::storage::walk::size_of(&stores, &mut crate::storage::walk::Budget::standard()).bytes;
        let frees = block(everything_frees(h.clone(), w.clone())).unwrap();
        assert!(
            frees.bytes > text && !frees.at_least,
            "the saved work counts too: {frees:?}, store {text}"
        );
        let old = std::sync::Arc::downgrade(w.arc());
        // Files of another app, which the person is being asked about.
        let asked = samples().join("log4net").to_string_lossy().into_owned();
        crate::window_manager::ask_open(&h, "main", vec![asked.clone()]);

        let summary = block(close_everything(h.clone(), w)).unwrap();
        assert_eq!((summary.total, summary.sources.len()), (0, 0));
        block(crate::window_manager::resolve_open(
            h.clone(),
            main_window(&app),
            crate::window_manager::OpenChoice::Here,
        ))
        .unwrap();
        assert_eq!(
            main_window(&app).take_pending(),
            [asked],
            "the question is still open, and its answer opens them"
        );
        paddock_testkit::wait_until("the store's folder to go", || std::fs::read_dir(&stores).unwrap().next().is_none());
        let sessions = dir.0.join("data").join("sessions");
        assert_eq!(std::fs::read_dir(&sessions).unwrap().count(), 0);
        assert!(
            app.state::<crate::jobs::Jobs>().record("main").jobs.is_empty(),
            "no job names the closed files"
        );
        assert!(
            old.upgrade()
                .is_none_or(|old| !std::sync::Arc::ptr_eq(&old, main_window(&app).arc())),
            "a window state of its own"
        );

        // What comes next in the window is saved again.
        let app = opened_in(app, &[samples().join("log4net")]);
        autosave(&app, "main");
        assert_eq!(std::fs::read_dir(&sessions).unwrap().count(), 1);
    }

    /// The saved work can't be removed: the window keeps everything.
    #[test]
    fn when_the_saved_work_cannot_be_removed_nothing_is_closed() {
        paddock_testkit::only_on_ci!("removes a session");
        let (app, _, _, dir, total) = a_saved_session();
        autosave(&app, "main");
        let number = app.state::<crate::lifecycle::Lifecycle>().folder_of("main").unwrap();
        // A folder that is not empty stands where it would be renamed to.
        std::fs::create_dir_all(number.with_extension("going").join("in the way")).unwrap();
        let refused = block(close_everything(app.handle().clone(), main_window(&app))).unwrap_err();
        assert_eq!(refused.code, crate::ErrorCode::Io);
        assert_eq!(block(workspace_summary(main_window(&app))).unwrap().total, total);
        assert!(number.try_exists().unwrap());
        drop(dir);
    }

    const SESSION: &str = "last-session.debriefproj";

    /// Debrief in `scope` as the process `pid` reopens a session whose store this test made, in window `w-2`, after the window that
    /// made it let go of it. Its file is called `name`. The store's folder.
    fn reopened_by(scope: crate::lifecycle::InstanceScope, pid: u32, name: &str) -> (App, PathBuf, TempDir) {
        let (app, session, saved, dir, _) = a_saved_session_of(scope, pid);
        let file = saved.with_file_name(name);
        std::fs::rename(saved, &file).unwrap();
        app.state::<Windows>().get_or_create("main").unwrap().shutdown(true);
        reopen(&app, "w-2", file);
        let store = PathBuf::from(session.store.unwrap());
        let reopened = crate::windows::CurrentWindow::of(app.handle(), "w-2")
            .unwrap()
            .engine
            .opened()
            .unwrap()
            .store_dir();
        assert_eq!(reopened, store, "reopened, not imported again");
        (app, store, dir)
    }

    /// Why the store stays once the window and the jobs that it started there have let go of it; `None`: nothing needs it.
    fn kept_in_the_end(app: &App, store: &std::path::Path) -> Option<Kept> {
        let life = app.state::<crate::lifecycle::Lifecycle>();
        let why = || life.why_kept(store.parent().unwrap(), store, &Asks::Window("w-2"));
        paddock_testkit::wait_until("the store to be let go of", || !matches!(why(), Some(Kept::Open | Kept::InUse)));
        why()
    }

    /// A second process opens a session of the main instance, as a file: the main one still names that store.
    #[test]
    fn a_separate_instance_keeps_the_store_it_reopened_when_the_window_closes() {
        let (app, store, _dir) = reopened_by(crate::lifecycle::InstanceScope::Separate, std::process::id(), SESSION);
        app.state::<Windows>().remove("w-2", crate::desk::Gone::Closed).unwrap();
        assert_eq!(
            kept_in_the_end(&app, &store),
            Some(Kept::Session),
            "a session of the main instance names it"
        );
        assert!(store.try_exists().unwrap());
    }

    /// The same when another project takes its place in the window.
    #[test]
    fn a_separate_instance_keeps_the_store_it_reopened_when_another_project_opens() {
        let (app, store, dir) = reopened_by(crate::lifecycle::InstanceScope::Separate, std::process::id(), SESSION);
        let w = crate::windows::CurrentWindow::of(app.handle(), "w-2").unwrap();
        let other = dir.0.join("other.debriefz");
        w.engine
            .opened()
            .unwrap()
            .export_project(&ProjectManifest::default(), &other)
            .unwrap();
        crate::paths::allow_under(app.handle(), "w-2", &dir.0);
        open(&app, "w-2", &other.to_string_lossy()).unwrap();
        assert_ne!(w.engine.opened().unwrap().store_dir(), store, "the other project is open");
        assert_eq!(
            kept_in_the_end(&app, &store),
            Some(Kept::Session),
            "a session of the main instance names it"
        );
        assert!(store.try_exists().unwrap());
    }

    /// Debrief quits while a session is still opening: its store is let go of, and nothing is imported in its place. The folder
    /// stays, because the session names it.
    #[test]
    fn a_session_that_opens_while_debrief_quits_keeps_its_store() {
        let (app, session, file, _dir, _) = a_saved_session_of(crate::lifecycle::InstanceScope::Main, 1);
        let windows = app.state::<Windows>();
        windows.get_or_create("main").unwrap().shutdown(true);
        windows.get_or_create("w-2").unwrap().shutdown(true);
        let ended = try_reopen(&app, "w-2", file).err().map(|e| e.code);
        assert_eq!(ended, Some(crate::ErrorCode::Cancelled));
        assert!(windows.get_or_create("w-2").unwrap().engine.opened().is_none());
        assert!(PathBuf::from(session.store.unwrap()).try_exists().unwrap(), "the session names it");
    }

    /// In the main instance a reopened store goes with its window, once the jobs that it started there let go of it. (One that a window
    /// made itself: `engine::tests`.)
    #[test]
    fn the_main_instance_lets_a_reopened_store_go_with_its_window() {
        let (app, store, _dir) = reopened_by(crate::lifecycle::InstanceScope::Main, 4_294_967_294, SESSION);
        app.state::<Windows>().remove("w-2", crate::desk::Gone::Closed).unwrap();
        // While it is removed it has the other name.
        let names = [store.with_extension("going"), store];
        paddock_testkit::wait_until("the store's folder to go", || !names.iter().any(|name| name.try_exists().unwrap()));
    }

    /// The store of a project that a person opens stays, also when it lies among Debrief's own, as in a copy of a session.
    #[test]
    fn the_store_of_an_opened_project_stays_when_its_window_closes() {
        let (app, store, _dir) = reopened_by(crate::lifecycle::InstanceScope::Main, 4_294_967_294, "copy.debriefproj");
        app.state::<Windows>().remove("w-2", crate::desk::Gone::Closed).unwrap();
        assert!(store.try_exists().unwrap());
    }

    #[test]
    fn exports_and_projects_are_domain_events_with_the_operation_id() {
        let _g = crate::activity::test_capture();
        let dir = TempDir::new("domain-events");
        let app = opened(Some(dir.0.clone()), &[samples().join("log4net")]);
        let st = || main_window(&app);
        crate::paths::allow_under(app.handle(), "main", &dir.0);
        let op = |id: &str| OpId(Some(id.into()));
        let out = dir.0.join("events.clef");
        let req: ExportRequest = serde_json::from_value(json!({"format": "clef", "path": out.to_string_lossy()})).unwrap();
        let job = block(export_events(app.handle().clone(), st(), op("op-export"), req)).unwrap();
        crate::test_support::job_done(&app, job);
        let e = crate::tools::tests::domain_event("export.written", "op-export");
        assert_eq!((e.props["Export"].as_str(), e.props["Format"].as_str()), ("events", "clef"));
        assert!(
            e.props["Path"].ends_with("/events.clef") && e.props["Path"].starts_with("<dir#"),
            "{:?}",
            e.props
        );
        assert!(e.props["Rows"].parse::<u64>().unwrap() > 0);
        let file = dir.0.join("p.debriefz").to_string_lossy().into_owned();
        crate::test_support::finished(
            &app,
            block(save_project(
                app.handle().clone(),
                st(),
                crate::paths::WindowGrants::of(app.handle(), "main"),
                op("op-save"),
                file.clone(),
                "P".into(),
                json!({}),
                None,
                None,
            )),
        )
        .unwrap();
        assert!(crate::tools::tests::domain_event("project.saved", "op-save").props["Path"].starts_with("<dir#"));
        crate::test_support::finished(
            &app,
            block(open_project(
                app.handle().clone(),
                st(),
                crate::paths::WindowGrants::of(app.handle(), "main"),
                op("op-open"),
                file,
            )),
        )
        .unwrap();
        let opened = crate::tools::tests::domain_event("project.opened", "op-open");
        assert!(opened.props["Path"].starts_with("<dir#"));
        // Nothing of the files' content or folders is logged.
        let all = format!("{:?}", crate::activity::captured());
        assert!(!all.contains(&dir.0.to_string_lossy().to_string()));
    }

    #[test]
    fn files_that_were_not_imported_are_logged_one_by_one() {
        let _g = crate::activity::test_capture();
        let dir = TempDir::new("unrecognized-log");
        std::fs::write(dir.0.join("mystery.bin"), [0u8, 159, 146, 150, 1, 2, 3]).unwrap();
        let files = vec![
            debrief_core::api::UnrecognizedFile {
                path: "/secret/a.bin".into(),
                name: "a.bin".into(),
                reason: "not a recognised format".into(),
                crashed: false,
                limit: None,
            },
            debrief_core::api::UnrecognizedFile {
                path: "/secret/b.log".into(),
                name: "b.log".into(),
                reason: "importer x failed: index out of bounds".into(),
                crashed: true,
                limit: None,
            },
        ];
        log_unrecognized(&files);
        let logged: Vec<_> = crate::activity::captured()
            .into_iter()
            .filter(|c| c.props.contains_key("File"))
            .collect();
        assert_eq!(logged.len(), 2, "{logged:?}");
        assert_eq!(
            (logged[0].level, logged[0].message.as_str()),
            (log::Level::Warn, "File not imported")
        );
        assert_eq!(
            (logged[1].level, logged[1].message.as_str()),
            (log::Level::Error, "Importer crashed on a file")
        );
        assert!(logged.iter().all(|c| !c.props["File"].contains("secret")));
        let many: Vec<_> = (0..MAX_LOGGED_FILES + 3)
            .map(|i| debrief_core::api::UnrecognizedFile {
                path: format!("/x/{i}"),
                name: i.to_string(),
                reason: "r".into(),
                crashed: false,
                limit: None,
            })
            .collect();
        log_unrecognized(&many);
        assert!(crate::activity::captured()
            .iter()
            .any(|c| c.message == "More files not imported" && c.props["More"] == "3"));
        let _ = dir;
    }

    #[test]
    fn unreadable_timestamps_become_one_message_per_file() {
        use crate::notification_centre::centre::{NoticeAction, NoticeSeverity};
        use debrief_core::api::{SourceInfo, TimestampIssue, TimestampSuggestion};
        let mut source = SourceInfo {
            id: 0,
            path: "/logs/app.csv".into(),
            name: "app.csv".into(),
            group: "app.csv".into(),
            importer: "csv".into(),
            records: 4,
            skipped: 0,
            split_events: 0,
            dropped: 0,
            step_stats: Vec::new(),
            error: None,
            from: None,
            to: None,
            offset_ms: 0,
            file_kind: Default::default(),
            timestamp_issue: None,
            routed_from: None,
            encoding: None,
            problems: Vec::new(),
            identity: Vec::new(),
            parser: None,
        };
        assert_eq!(timestamp_notice(&source), None);
        source.timestamp_issue = Some(TimestampIssue {
            unparsed_lines: 4,
            total_lines: 4,
            examples: vec!["Sat Nov 08 00:04:37 2025,secret".into()],
            example_lines: vec![1],
            suggestion: Some(TimestampSuggestion {
                format: "%a %b %d %H:%M:%S %Y".into(),
                sample: "Sat Nov 08 00:04:37 2025".into(),
                parser_snippet: String::new(),
                parsed_samples: 4,
                checked_samples: 4,
            }),
        });
        let n = timestamp_notice(&source).unwrap();
        assert_eq!(
            (n.severity, n.title.as_str()),
            (NoticeSeverity::Warning, "Timestamps not recognised in app.csv")
        );
        assert!(
            n.body.contains("4 of 4 events") && n.body.contains("%a %b %d %H:%M:%S %Y"),
            "{}",
            n.body
        );
        // No line of the file goes into the message (it is saved with the project).
        assert!(!n.body.contains("secret"));
        assert_eq!(
            n.primary,
            Some(NoticeAction::FixTimestamps {
                path: "/logs/app.csv".into(),
                format: Some("%a %b %d %H:%M:%S %Y".into())
            })
        );
        assert!(n.once && n.cause == "import:timestamps:/logs/app.csv");
        // Without a suggestion the wizard opens empty.
        source.timestamp_issue.as_mut().unwrap().suggestion = None;
        let n = timestamp_notice(&source).unwrap();
        assert!(matches!(n.primary, Some(NoticeAction::FixTimestamps { format: None, .. })));
        assert!(!n.body.contains("format"));
        // Posted twice (a reload), it is one message.
        let centre = crate::notification_centre::NotificationCentre::new(
            None,
            std::sync::Arc::new(crate::jobs::SystemClock),
            std::time::Duration::ZERO,
        );
        centre.post(Some("main"), timestamp_notice(&source).unwrap());
        centre.post(Some("main"), timestamp_notice(&source).unwrap());
        let snap = centre.snapshot("main");
        assert_eq!((snap.notices.len(), snap.notices[0].count), (1, 1));
    }

    #[test]
    fn pending_open_queue() {
        let app = test_app(None);
        main_window(&app).queue(crate::instance::existing(&[
            samples().join("csv"),
            PathBuf::from("/does/not/exist"),
        ]));
        assert_eq!(
            take_pending_open(main_window(&app), crate::paths::WindowGrants::of(app.handle(), "main"))
                .now()
                .unwrap()
                .len(),
            1,
            "missing paths are not queued"
        );
        assert!(
            take_pending_open(main_window(&app), crate::paths::WindowGrants::of(app.handle(), "main"))
                .now()
                .unwrap()
                .is_empty()
        );
        queue_open(app.handle(), "main", vec!["/a/b.debriefproj".into()]);
        queue_open(app.handle(), "main", vec![]);
        assert_eq!(
            take_pending_open(main_window(&app), crate::paths::WindowGrants::of(app.handle(), "main"))
                .now()
                .unwrap(),
            ["/a/b.debriefproj"]
        );
        // A closed window's queue cannot be recreated.
        app.state::<Windows>().remove("w-9", crate::desk::Gone::Closed);
        queue_open(app.handle(), "w-9", vec!["/x".into()]);
        assert!(app.state::<Windows>().get("w-9").is_none());
    }

    /// Two windows, one process: each command runs on the calling window's
    /// own workspace, resolved from the window label through the real IPC path.
    #[test]
    fn commands_are_routed_to_the_calling_window() {
        let app = crate::test_support::test_app_with_commands(None);
        let a = window(&app, "main");
        crate::paths::allow_under(app.handle(), "w-2", &samples());
        let b = window(&app, "w-2");
        let invoke = |w: &crate::test_window::TestWindow, cmd: &str, body: Value| {
            let reply = crate::ask::ask(w, w.label(), cmd, body, None);
            crate::test_support::settle(w, cmd, reply).unwrap()
        };
        let csv = samples().join("csv").to_string_lossy().into_owned();
        let log4net = samples().join("log4net").to_string_lossy().into_owned();
        let sa = invoke(&a, "open_paths", json!({ "paths": [csv] }));
        let sb = invoke(&b, "open_paths", json!({ "paths": [log4net] }));
        assert_ne!(sa["total"], sb["total"]);
        let summary_a = invoke(&a, "workspace_summary", json!({}));
        let summary_b = invoke(&b, "workspace_summary", json!({}));
        assert_eq!(summary_a["total"], sa["total"]);
        assert_eq!(summary_b["total"], sb["total"]);
        assert_eq!(summary_a["sources"][0]["importer"], "csv");
        assert_ne!(summary_b["sources"][0]["importer"], "csv");
        // Clearing one window leaves the other alone.
        invoke(&b, "close_everything", json!({}));
        assert_eq!(invoke(&a, "workspace_summary", json!({}))["total"], sa["total"]);
        assert_eq!(invoke(&b, "workspace_summary", json!({}))["total"], 0);
        let windows = app.state::<Windows>();
        assert_eq!(windows.all().len(), 2);
    }

    /// Only granted paths open; the recent lists (filled by Rust after a granted open or save) grant
    /// their entries again; a project grants the captures its UI state reopens.
    #[test]
    fn opening_needs_a_grant_or_a_recent_entry() {
        let dir = TempDir::new("open-grants");
        let log = dir.0.join("a.log");
        std::fs::write(&log, "2026-10-14 10:00:00 INFO one\n").unwrap();
        let capture = dir.0.join("x.cpuprofile");
        std::fs::write(&capture, "{}").unwrap();
        let app = test_app(None);
        let st = || main_window(&app);
        let s = |p: &std::path::Path| p.to_string_lossy().into_owned();
        let grants = || crate::paths::WindowGrants::of(app.handle(), "main");
        let e = crate::test_support::finished(&app, block(open_paths(app.handle().clone(), st(), vec![s(&log)]))).unwrap_err();
        assert!(e.contains("only reads files you choose"), "{e}");
        assert!(crate::recent::recents(app.handle()).list().files.is_empty());
        // Chosen (dropped, picked): opens and becomes a recent file.
        crate::paths::grant(
            app.handle(),
            "main",
            &log,
            crate::paths::Access::Read,
            crate::paths::GrantSource::Drop,
        )
        .unwrap();
        crate::test_support::finished(&app, block(open_paths(app.handle().clone(), st(), vec![s(&log)])))
            .unwrap()
            .json();
        let recent: Vec<String> = crate::recent::recents(app.handle())
            .list()
            .files
            .into_iter()
            .map(|f| f.path)
            .collect();
        assert_eq!(recent.len(), 1);
        // Another window may reopen it from the recent list (granted again there); a file that is not
        // listed stays refused.
        let w2 = crate::windows::CurrentWindow::of(app.handle(), "w-2").unwrap();
        crate::test_support::finished(&app, block(open_paths(app.handle().clone(), w2.clone(), recent.clone())))
            .unwrap()
            .json();
        assert!(crate::paths::WindowGrants::of(app.handle(), "w-2")
            .read_file(&recent[0], &[])
            .is_ok());
        assert!(crate::test_support::finished(&app, block(open_paths(app.handle().clone(), w2, vec![s(&capture)]))).is_err());

        // A project: saved where the user chose, listed, reopened from the list by another window.
        let project = dir.0.join("p.debriefz");
        crate::paths::grant(
            app.handle(),
            "main",
            &project,
            crate::paths::Access::Write,
            crate::paths::GrantSource::Dialog,
        )
        .unwrap();
        let ui = json!({ "profiling": { "captures": [s(&capture), "relative.cpuprofile"] } });
        crate::test_support::finished(
            &app,
            block(save_project(
                app.handle().clone(),
                st(),
                grants(),
                OpId::default(),
                s(&project),
                "P".into(),
                ui,
                None,
                None,
            )),
        )
        .unwrap();
        let listed = crate::recent::recents(app.handle()).list().projects;
        assert_eq!((listed[0].name.as_str(), listed.len()), ("P", 1));
        let w3 = crate::windows::CurrentWindow::of(app.handle(), "w-3").unwrap();
        let g3 = || crate::paths::WindowGrants::of(app.handle(), "w-3");
        assert!(g3().read_file(&s(&capture), &[]).is_err());
        let opened = crate::test_support::finished(
            &app,
            block(open_project(app.handle().clone(), w3.clone(), g3(), OpId::default(), s(&project))),
        )
        .unwrap();
        assert_eq!(opened["name"], "P");
        assert!(g3().read_file(&s(&capture), &[]).is_ok(), "the project's captures may be reopened");
        assert!(g3().write(&s(&project), &["debriefz"]).is_ok(), "Save writes the project back");
        assert_eq!(w3.project().as_deref(), Some(s(&project).as_str()));
        // A project nobody chose is refused.
        let other = dir.0.join("other.debriefz");
        std::fs::copy(&project, &other).unwrap();
        let e = crate::test_support::finished(
            &app,
            block(open_project(app.handle().clone(), w3, g3(), OpId::default(), s(&other))),
        )
        .unwrap_err();
        assert!(e.contains("only reads files you choose"), "{e}");
        assert!(crate::services::project::captures(&json!(null)).is_empty());
    }

    /// Starts an events export to `name` that holds its job until the returned sender is used (or dropped); the job's key is
    /// made from the target and `params`. `Err` when another export is writing the file with other parameters.
    fn try_held_export(app: &App, dir: &std::path::Path, name: &str, params: &str) -> CmdResult<(u64, std::sync::mpsc::Sender<()>)> {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let path = dir.join(name);
        let key = crate::jobs::export_key("Export events to", Some("main"), &path).text(params);
        let spec = crate::jobs::export_spec_with("Export events to", Some("main"), &path, Some(key));
        let id = crate::jobs::export(app.handle(), &main_window(app), spec, &path, move |_| {
            let _ = rx.recv();
            Ok("Exported.".to_string())
        })?;
        Ok((id, tx))
    }

    fn held_export(app: &App, dir: &std::path::Path, name: &str, params: &str) -> (u64, std::sync::mpsc::Sender<()>) {
        try_held_export(app, dir, name, params).unwrap()
    }

    #[test]
    fn the_same_export_started_twice_while_it_runs_is_one_job_and_another_file_runs_beside_it() {
        let dir = TempDir::new("export-twice");
        let app = opened(Some(dir.0.clone()), &[samples().join("log4net")]);
        let (first, release_first) = held_export(&app, &dir.0, "a.clef", "clef");
        // The same target with the same parameters, from the dialog again or the menu: it joins the running job.
        let (again, _unused) = held_export(&app, &dir.0, "a.clef", "clef");
        assert_eq!(again, first, "a second export of the same file started a second job");
        let exports = || app.state::<crate::jobs::Jobs>().find_active(|j| j.kind == JobKind::Export);
        assert_eq!(exports().len(), 1);
        // Another target is another job; the same target with other parameters is refused (two writers in one file).
        let (other_file, release_other_file) = held_export(&app, &dir.0, "b.clef", "clef");
        assert_ne!(other_file, first);
        let refused = try_held_export(&app, &dir.0, "a.clef", "json").expect_err("a second writer of one file was started");
        assert!(
            refused.message.contains("Another job is still writing this file"),
            "{}",
            refused.message
        );
        assert_eq!(exports().len(), 2);
        for tx in [release_first, release_other_file] {
            tx.send(()).unwrap();
        }
        for id in [first, other_file] {
            assert_eq!(crate::test_support::job_end(&app, id).state, crate::jobs::JobState::Done);
        }
        // A finished export frees its key: asking again exports again.
        let (fresh, release_fresh) = held_export(&app, &dir.0, "a.clef", "clef");
        assert_ne!(fresh, first);
        release_fresh.send(()).unwrap();
        crate::test_support::job_end(&app, fresh);
    }

    #[test]
    fn the_same_import_started_twice_while_it_runs_is_one_job_and_other_sources_run_beside_it() {
        let dir = TempDir::new("import-twice");
        let app = opened(Some(dir.0.clone()), &[samples().join("log4net")]);
        let start = |path: &str, at_end: bool| {
            let (tx, rx) = std::sync::mpsc::channel::<()>();
            // `then` runs inside the job after the import: holding it holds the job.
            let id = start_open_at(
                app.handle(),
                &main_window(&app),
                vec![samples().join(path).to_string_lossy().into_owned()],
                at_end,
                move |_| {
                    let _ = rx.recv();
                },
            )
            .unwrap();
            (id, tx)
        };
        let (first, release_first) = start("csv", false);
        let (again, _unused) = start("csv", false);
        assert_eq!(again, first, "the same source imported twice started a second job");
        let imports = || app.state::<crate::jobs::Jobs>().find_active(|j| j.kind == JobKind::Import);
        assert_eq!(imports().len(), 1);
        // The user is told the second ask joined the running job (through the notification centre).
        let told = app.state::<crate::notification_centre::NotificationCentre>().snapshot("main");
        assert!(told
            .notices
            .iter()
            .any(|n| n.body == "Already importing these files; follow it in the Jobs pane."));
        // Another source, or the same one read from its end, is another job.
        let (other, release_other) = start("log4net", false);
        let (tail, release_tail) = start("csv", true);
        assert!(other != first && tail != first && other != tail);
        assert_eq!(imports().len(), 3);
        for tx in [release_first, release_other, release_tail] {
            tx.send(()).unwrap();
        }
        for id in [first, other, tail] {
            crate::test_support::job_end(&app, id);
        }
    }

    fn told(app: &App, body: &str) -> bool {
        app.state::<crate::notification_centre::NotificationCentre>()
            .snapshot("main")
            .notices
            .iter()
            .any(|n| n.body == body)
    }

    #[test]
    fn an_export_asked_again_joins_the_running_one_even_though_its_file_exists_and_another_writer_is_refused() {
        let dir = TempDir::new("export-exists");
        let app = opened(Some(dir.0.clone()), &[samples().join("log4net")]);
        crate::paths::allow_under(app.handle(), "main", &dir.0);
        let jobs = app.state::<crate::jobs::Jobs>().clone();
        let out = dir.0.join("events.clef");
        let ask = |format: &str, overwrite: bool| {
            let req: ExportRequest =
                serde_json::from_value(json!({"format": format, "path": out.to_string_lossy(), "overwrite": overwrite})).unwrap();
            block(export_events(app.handle().clone(), main_window(&app), OpId::default(), req))
        };
        jobs.hold_starts(true);
        let first = ask("clef", false).unwrap();
        // The job (or the user's earlier ask) made the file; asking again must not stop at "the file exists".
        std::fs::write(&out, "x").unwrap();
        assert_eq!(ask("clef", false).unwrap(), first, "the file's existence stopped a repeated export");
        assert_eq!(
            ask("clef", true).unwrap(),
            first,
            "confirming the replacement started a second writer"
        );
        assert!(told(&app, "Already exporting this; follow it in the Jobs pane."));
        // Another export of the same file with other settings is refused, with the reason, before any question.
        let refused = ask("json", true).unwrap_err();
        assert!(
            refused.message.contains("Another job is still writing this file"),
            "{}",
            refused.message
        );
        assert_eq!(jobs.find_active(|j| j.kind == JobKind::Export).len(), 1);
        jobs.hold_starts(false);
        crate::test_support::job_end(&app, first);
        // Once it ended the file exists and the plain ask is the user's question again.
        assert!(ask("clef", false).is_err());
    }

    #[test]
    fn imports_in_another_order_are_one_job_and_a_cancelled_import_does_not_serve_the_next_ask() {
        let dir = TempDir::new("import-order");
        let app = opened(Some(dir.0.clone()), &[samples().join("log4net")]);
        let jobs = app.state::<crate::jobs::Jobs>().clone();
        let (a, b) = (
            samples().join("csv").to_string_lossy().into_owned(),
            samples().join("log4net").to_string_lossy().into_owned(),
        );
        let start = |paths: Vec<String>| start_open_at(app.handle(), &main_window(&app), paths, false, |_| {}).unwrap();
        jobs.hold_starts(true);
        let first = start(vec![a.clone(), b.clone()]);
        assert_eq!(
            start(vec![b.clone(), a.clone()]),
            first,
            "the same files in another order started a second job"
        );
        // Cancelled, the job serves nobody: the next ask is a new job.
        jobs.cancel(crate::jobs::JobId(first)).unwrap();
        let next = start(vec![a, b]);
        assert_ne!(next, first);
        jobs.hold_starts(false);
        crate::test_support::job_end(&app, next);
    }

    #[test]
    fn reload_open_project_and_open_bundle_are_keyed() {
        let dir = TempDir::new("keyed-opens");
        let app = opened(Some(dir.0.clone()), &[samples().join("log4net")]);
        crate::paths::allow_under(app.handle(), "main", &dir.0);
        let jobs = app.state::<crate::jobs::Jobs>().clone();
        let key_of = |id: u64| jobs.get(crate::jobs::JobId(id)).and_then(|j| j.key).expect("the job has no key");
        jobs.hold_starts(true);
        // A reload asked while one waits joins it.
        let reload = block(reload_workspace(app.handle().clone(), main_window(&app))).unwrap();
        assert_eq!(block(reload_workspace(app.handle().clone(), main_window(&app))).unwrap(), reload);
        assert!(key_of(reload).starts_with("main|reload|"));
        // The project and the bundle are keyed by the file they resolve to, however it is spelled.
        std::fs::write(dir.0.join("bad.debriefz"), "not a zip").unwrap();
        let spelled = [dir.0.join("bad.debriefz"), dir.0.join(".").join("bad.debriefz")];
        let grants = || crate::paths::WindowGrants::of(app.handle(), "main");
        let open = |p: &std::path::Path| {
            block(open_project(
                app.handle().clone(),
                main_window(&app),
                grants(),
                OpId::default(),
                p.to_string_lossy().into_owned(),
            ))
            .unwrap()
        };
        let project = open(&spelled[0]);
        assert_eq!(open(&spelled[1]), project, "two spellings of one project file started two jobs");
        assert!(key_of(project).starts_with("main|open-project|"));
        let bundle = |p: &std::path::Path| {
            block(crate::share::open_bundle(
                app.handle().clone(),
                main_window(&app),
                grants(),
                OpId::default(),
                p.to_string_lossy().into_owned(),
            ))
            .unwrap()
        };
        let first = bundle(&spelled[0]);
        assert_eq!(bundle(&spelled[1]), first, "two spellings of one bundle started two jobs");
        assert!(key_of(first).starts_with("main|open-bundle|"));
        jobs.hold_starts(false);
        for id in [reload, project, first] {
            crate::test_support::job_end(&app, id);
        }
    }

    #[test]
    fn a_second_save_to_a_file_being_saved_is_refused_not_joined_so_its_note_is_not_lost() {
        let dir = TempDir::new("save-twice");
        let app = opened(Some(dir.0.clone()), &[samples().join("log4net")]);
        crate::paths::allow_under(app.handle(), "main", &dir.0);
        let jobs = app.state::<crate::jobs::Jobs>().clone();
        let file = dir.0.join("p.debriefz").to_string_lossy().into_owned();
        let save = |ui: Value| {
            block(save_project(
                app.handle().clone(),
                main_window(&app),
                crate::paths::WindowGrants::of(app.handle(), "main"),
                OpId::default(),
                file.clone(),
                "P".into(),
                ui,
                None,
                Some(true),
            ))
        };
        jobs.hold_starts(true);
        let first = save(json!({"note": "first"})).unwrap();
        let refused = save(json!({"note": "second"})).unwrap_err();
        assert!(
            refused.message.contains("Another job is still writing this file"),
            "{}",
            refused.message
        );
        assert_eq!(jobs.find_active(|j| j.kind == JobKind::Export).len(), 1);
        jobs.hold_starts(false);
        crate::test_support::job_end(&app, first);
    }

    #[test]
    fn an_export_identical_to_a_running_one_that_is_being_cancelled_says_so_and_runs_once_it_ended() {
        let dir = TempDir::new("export-cancelling");
        let app = opened(Some(dir.0.clone()), &[samples().join("log4net")]);
        crate::paths::allow_under(app.handle(), "main", &dir.0);
        let jobs = app.state::<crate::jobs::Jobs>().clone();
        let out = dir.0.join("events.clef");
        let target = crate::paths::WindowGrants::of(app.handle(), "main")
            .write(&out.to_string_lossy(), &[])
            .unwrap()
            .path()
            .to_path_buf();
        let request = |overwrite: bool| -> ExportRequest {
            serde_json::from_value(json!({"format": "clef", "path": out.to_string_lossy(), "overwrite": overwrite})).unwrap()
        };
        // The running job the command would have started for this request, held inside its work.
        let mut keyed = request(false);
        keyed.path = target.to_string_lossy().into_owned();
        let spec = crate::jobs::export_spec_for(&main_window(&app), "Export events to", &target, &keyed, false);
        let (release, held) = std::sync::mpsc::channel::<()>();
        let running = crate::jobs::export(app.handle(), &main_window(&app), spec, &target, move |_| {
            let _ = held.recv();
            Ok("Exported.".to_string())
        })
        .unwrap();
        crate::jobs::wait_until("the export runs", || {
            jobs.state_of(crate::jobs::JobId(running)) == Some(crate::jobs::JobState::Running)
        });
        jobs.cancel(crate::jobs::JobId(running)).unwrap();
        let ask = || {
            block(export_events(
                app.handle().clone(),
                main_window(&app),
                OpId::default(),
                request(false),
            ))
        };
        // Still running (its work has not noticed the Cancel): the same request is not joined, and the reason is its own.
        let refused = ask().unwrap_err();
        assert!(refused.message.contains("is being cancelled"), "{}", refused.message);
        release.send(()).unwrap();
        crate::test_support::job_end(&app, running);
        // Ended: the same request starts a new job.
        let again = ask().unwrap();
        assert_ne!(again, running);
        crate::test_support::job_end(&app, again);
    }
}
