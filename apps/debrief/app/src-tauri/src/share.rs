//! Explain and share: the redacted view, redaction previews, dashboard
//! tiles, incident report exports (HTML/PDF), chart and timeline images, and
//! shareable `.debriefz` bundles. Engine work runs on the calling window's
//! workspace ([`CurrentWindow`]); every path and payload from the webview is
//! validated here before anything is written.

use crate::activity::{domain_event, privacy, OpId};
use crate::lifecycle::NeededSources;
use crate::paths::{plain, WindowGrants};
use crate::windows::CurrentWindow;
use crate::{err, CmdError, CmdResult, ErrorCode};
use base64::Engine;
use debrief_core::bundle::{BundleEstimate, BundleOptions};
use debrief_core::dashboard::{TileData, TileRequest};
use debrief_core::overwrite::check_overwrite;
use debrief_core::redact::RedactionPreview;
use debrief_core::redact::{RedactionPreviewRequest, RedactionSummary, RedactionSummaryRequest};
use debrief_core::report::html::HtmlRenderer;
use debrief_core::report::{Report, ReportRenderer, Theme};
use paddock_env::{there, There};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Runtime};

/// Largest image a visual export writes (decoded PNG or SVG text).
const MAX_VISUAL_BYTES: usize = 32 << 20;
/// Largest report accepted from the UI (JSON).
const MAX_REPORT_JSON: usize = 64 << 20;

/// Where bundles are extracted to be opened: `<local data>/bundles`, set once by [`init_bundles_root`] at start-up. `None`
/// when Debrief has no local data folder: bundles then cannot be opened (never a fixed folder in the shared temp folder, which
/// another local user could plant).
#[cfg(not(test))]
pub(crate) fn bundles_root() -> Option<PathBuf> {
    BUNDLES_ROOT.get().cloned()
}

#[cfg(not(test))]
static BUNDLES_ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// The folder of extracted bundles below the local (not roaming) data folder, or the message that opening bundles is
/// unavailable.
pub(crate) fn bundles_under(local: tauri::Result<PathBuf>) -> Result<PathBuf, String> {
    crate::app_dirs::require_data(local, "Opening bundles").map(|d| d.join("bundles"))
}

/// An extracted bundle not touched for this long is removed at start-up (they are copies; the bundle file is kept).
const STALE_BUNDLE_AGE: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);

/// Resolves the folder of extracted bundles; `None` without a local folder.
fn resolve_bundles_root(local: tauri::Result<PathBuf>) -> Option<PathBuf> {
    match bundles_under(local) {
        Ok(root) => Some(root),
        Err(message) => {
            log::error!("{message}");
            None
        }
    }
}

/// Marks the folders that the saved sessions need as in use now, and only then starts the sweep of old extractions on its own thread, in
/// the main instance only. When one cannot be marked, nothing is swept.
fn start_bundle_sweep(root: &Path, needed: &NeededSources, main_instance: bool) -> Option<std::thread::JoinHandle<usize>> {
    match touch_session_sources(root, needed, std::time::SystemTime::now()) {
        Ok(touched) => log::info!(Folders = touched as u64; "Bundle folders named by saved sessions were marked as in use"),
        Err(e) => {
            log::warn!("No old bundle folder was removed at this start: one that a saved session names could not be marked as in use ({e}). Check the rights on Debrief's data folder");
            return None;
        }
    }
    crate::app_dirs::sweep_in_background(
        root.to_path_buf(),
        None,
        STALE_BUNDLE_AGE,
        "extracted bundles",
        crate::app_dirs::keep_never,
        main_instance,
    )
}

/// Marks the extraction folder that holds `path` as in use now, so the start-up sweep counts age from the last use (an
/// opened or restored bundle), not from the extraction. Anything outside the bundle folder is ignored.
pub(crate) fn touch_bundle_folder(path: &Path) {
    let Some(root) = bundles_root() else { return };
    if let Err(e) = touch_folder_under(&root, path, std::time::SystemTime::now()) {
        // The bundle opens all the same; at worst its copy goes after a week and is unpacked again from the bundle file.
        log::warn!("An opened bundle could not be marked as in use: {e}");
    }
}

/// Marks the extraction folders that saved sessions name as in use now, before the sweep can look at them: a window
/// restored later from such a session finds its sources. Returns how many folders were touched.
fn touch_session_sources(root: &Path, sources: &NeededSources, now: std::time::SystemTime) -> std::io::Result<usize> {
    let mut touched = 0;
    for source in sources.iter() {
        touched += usize::from(touch_folder_under(root, source, now)?);
    }
    Ok(touched)
}

/// The bundle folder in `root` that holds `path`; `None` when it is elsewhere.
pub(crate) fn bundle_folder_of(root: &Path, path: &Path) -> Option<PathBuf> {
    let below = |root: &Path, path: &Path| {
        path.strip_prefix(root)
            .ok()
            .and_then(|rel| rel.components().next().map(|c| root.join(c)))
    };
    // By name first: a folder that nobody may look at has no real path. On Windows only one of the two may have `\\?\` in front.
    let by_name = below(&plain(root.to_path_buf()), &plain(path.to_path_buf()));
    // Else by the nearest folder that has a real path: a source that is gone, or an entry of an archive, has none itself. For a
    // source on a disk that is not connected that folder lies elsewhere, if there is one: it is none of ours.
    let real = || {
        let nearest = path.ancestors().find_map(|p| std::fs::canonicalize(p).ok())?;
        below(&std::fs::canonicalize(root).ok()?, &nearest)
    };
    by_name.or_else(real)
}

/// [`touch_bundle_folder`] for a given root and time; true when a folder was touched.
fn touch_folder_under(root: &Path, path: &Path, now: std::time::SystemTime) -> std::io::Result<bool> {
    let Some(folder) = bundle_folder_of(root, path) else {
        return Ok(false);
    };
    match there(crate::app_dirs::set_folder_mtime(&folder, now)) {
        There::Yes(()) => Ok(true),
        // The copy is gone already.
        There::No => Ok(false),
        There::NotKnown(why) => Err(why),
    }
}

/// The start-up work on the folder of extracted bundles: asks what the saved sessions need and starts the sweep of the rest
/// ([`start_bundle_sweep`]). When that is not known, nothing is swept at this start. Returns the sweep thread, when one was started.
fn prepare_bundles(root: &Path, life: Option<&crate::lifecycle::Lifecycle>, main_instance: bool) -> Option<std::thread::JoinHandle<usize>> {
    match crate::lifecycle::needed_sources(life) {
        Ok(needed) => start_bundle_sweep(root, &needed, main_instance),
        Err(unread) => {
            unread.log_kept_at_start("old bundle folder");
            None
        }
    }
}

/// Fixes the folder of extracted bundles under the app's local data folder (call from `setup`, in its own step) and
/// prepares it ([`prepare_bundles`]).
pub(crate) fn init_bundles_root<R: Runtime>(app: &AppHandle<R>) {
    #[cfg(not(test))]
    use tauri::Manager as _;
    #[cfg(not(test))]
    if let Some(root) = resolve_bundles_root(crate::app_dirs::webview_data(app)) {
        let main_instance = app.try_state::<crate::instance::SingleInstance>().is_some_and(|s| s.0);
        prepare_bundles(&root, app.try_state::<crate::lifecycle::Lifecycle>().as_deref(), main_instance);
        let _ = BUNDLES_ROOT.set(root);
    }
    #[cfg(test)]
    let _ = app;
}

/// The error of a command that needs the bundle folder when there is none.
fn bundles_unavailable() -> CmdError {
    CmdError::unavailable(crate::app_dirs::data_missing_message(
        "Opening bundles",
        &"no data folder was resolved at start-up",
    ))
}

/// Tests extract into a folder of the test process, removed when it exits.
#[cfg(test)]
pub(crate) fn bundles_root() -> Option<PathBuf> {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    Some(ROOT.get_or_init(|| crate::test_support::process_scratch_dir("bundles")).clone())
}

/// Refuses to save a project into an opened bundle's folder (bundles open read-only).
pub(crate) fn refuse_bundle_folder(path: &str) -> CmdResult<()> {
    let Some(root) = bundles_root() else { return Ok(()) };
    let root = std::fs::canonicalize(&root).unwrap_or(root);
    let parent = Path::new(path).parent().and_then(|p| std::fs::canonicalize(p).ok());
    if parent.is_some_and(|p| p.starts_with(&root)) {
        return Err("this bundle is opened read-only: save the project somewhere else (Save As)".into());
    }
    Ok(())
}

/// Reports from the UI, each checked (limits, sanitised snapshots).
pub(crate) fn parse_reports(values: Vec<Value>) -> CmdResult<Vec<Report>> {
    values.into_iter().map(parse_report).collect()
}

fn parse_report(value: Value) -> CmdResult<Report> {
    if value.to_string().len() > MAX_REPORT_JSON {
        return Err(crate::CmdError::from(format!(
            "a report is limited to {}",
            debrief_plugin_api::units::bytes(MAX_REPORT_JSON as u64)
        )));
    }
    crate::error::lift(Report::parse(value).map_err(err))
}

/// Switches the window's redacted view on or off; returns the new summary. While it is on, every reply that shows
/// event text (pages, facets, source context, query tables, dashboard tiles) is redacted with the profile's rules
/// (in the engine, [`debrief_core::redact::view`]); a profile without rules refuses it with what to add.
#[tauri::command]
pub(crate) async fn set_redacted_view(state: CurrentWindow, op: OpId, enabled: bool) -> CmdResult<debrief_core::api::WorkspaceSummary> {
    state.host.set_redacted_view(enabled).map_err(|e| {
        CmdError::invalid(e.to_string()).hint("Edit the profile: add detectors or [[redact.rule]] entries to its [redact] section.")
    })?;
    log::info!(Enabled = enabled; "Redacted view switched");
    domain_event(
        "redaction.toggled",
        op.as_deref(),
        &[("Enabled", if enabled { "true" } else { "false" })],
    );
    crate::workspace_commands::summary_of(&state).await
}

/// A sample redacted with the active profile's `[redact]` rules, or an unsaved profile's.
#[tauri::command]
pub(crate) async fn preview_redaction(state: CurrentWindow, request: RedactionPreviewRequest) -> CmdResult<RedactionPreview> {
    let cfg = match &request.toml {
        None => state.host.compiled().profile.redact.clone(),
        Some(t) => match debrief_core::Profile::from_toml(t) {
            Ok(p) => p.redact,
            Err(e) => {
                return Ok(RedactionPreview {
                    before: request.sample.clone(),
                    after: request.sample.clone(),
                    hits: Vec::new(),
                    error: Some(e.to_string()),
                })
            }
        },
    };
    Ok(debrief_core::redact::preview(&cfg, &request.sample))
}

/// What redaction would change in the events of a query (shown before exporting): hits per rule over at most
/// 200,000 of them, with a few before/after samples (in the store, with the profile's rules).
#[tauri::command]
pub(crate) async fn redaction_summary(state: CurrentWindow, request: RedactionSummaryRequest) -> CmdResult<RedactionSummary> {
    crate::engine::with_store(&state, move |s| s.redaction_summary(&request)).await
}

/// One dashboard tile evaluated over the window's query (in the store; annotation tiles from the plugins).
#[tauri::command]
pub(crate) async fn dashboard_tile(state: CurrentWindow, request: TileRequest) -> CmdResult<TileData> {
    let registry = state.host.registry.clone();
    let view = state.host.redacted_view();
    crate::engine::with_store(&state, move |s| {
        let mut tile = debrief_core::tiles::evaluate(s, &|r| registry.annotations(r), &request)?;
        if let Some(r) = &view {
            r.view_tile(&mut tile);
        }
        Ok(tile)
    })
    .await
}

#[derive(Debug, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReportExportRequest {
    pub report: Value,
    /// `html` or `pdf`.
    pub format: String,
    pub path: String,
    #[serde(default)]
    pub redact: bool,
    #[serde(default)]
    pub theme: Theme,
    /// Replace an existing file (confirmed by the user).
    #[serde(default)]
    pub overwrite: bool,
}

fn renderer(format: &str) -> CmdResult<Box<dyn ReportRenderer>> {
    match format {
        "html" => Ok(Box::new(HtmlRenderer)),
        "pdf" => Ok(Box::new(debrief_pdf::PdfRenderer)),
        other => Err(crate::CmdError::from(format!(
            "unknown report format \"{other}\" (use html or pdf)"
        ))),
    }
}

/// Logs the `export.written` domain event (the path as the privacy settings allow, never content).
fn written(op: Option<&str>, kind: &str, target: &Path, extra: &[(&str, &str)]) {
    let path = privacy::safe_path(target);
    let mut props = vec![("Export", kind), ("Path", path.as_str())];
    props.extend_from_slice(extra);
    domain_event("export.written", op, &props);
}

/// Writes a report as self-contained HTML or PDF, redacted when asked.
#[tauri::command]
pub(crate) async fn export_report<R: Runtime>(
    app: AppHandle<R>,
    state: CurrentWindow,
    op: OpId,
    request: ReportExportRequest,
) -> CmdResult<u64> {
    let renderer = renderer(&request.format)?;
    let target = WindowGrants::of(&app, state.label())
        .write(&request.path, &[renderer.extension()])?
        .path()
        .to_path_buf();
    // The same report export already running serves this ask (before the overwrite question), another export of the file is refused.
    let spec = crate::jobs::export_spec_for(&state, "Export report", &target, &request, request.redact);
    if let Some(id) = crate::jobs::preflight(&app, &spec)? {
        return Ok(id);
    }
    check_overwrite(&target, request.overwrite)?;
    let report = parse_report(request.report)?;
    let (redact, theme) = (request.redact, request.theme);
    let shown = target.clone();
    let redact_cfg = state.host.compiled().profile.redact.clone();
    crate::jobs::export(&app, &state, spec, &shown, move |store| {
        let redactor = if redact {
            Some(debrief_core::redact::Redactor::from_config(&redact_cfg, debrief_core::redact::Salt::random()).map_err(err)?)
        } else {
            None
        };
        let resolved = debrief_core::report::resolve::resolve_in(store, &report, redactor.as_ref()).map_err(err)?;
        let mut out = std::io::BufWriter::new(std::fs::File::create(&target).map_err(err)?);
        renderer.render(&resolved, theme, &mut out).map_err(err)?;
        drop(out);
        let bytes = std::fs::metadata(&target).map_err(err)?.len();
        log::info!(Format = renderer.id(), Bytes = bytes, Redacted = redact; "Report exported");
        written(
            op.as_deref(),
            "report",
            &target,
            &[("Format", renderer.id()), ("Bytes", &bytes.to_string())],
        );
        Ok(report_line(&resolved.redaction, redact))
    })
}

/// "Report written (3 values redacted)": the line the export's message shows.
fn report_line(redaction: &[debrief_core::redact::RuleHits], redacted: bool) -> String {
    let masked: usize = redaction.iter().map(|h| h.count).sum();
    match (redacted, masked) {
        (true, 1) => "Report written (1 value redacted).".into(),
        (true, n) => format!("Report written ({n} values redacted)."),
        (false, _) => "Report written.".into(),
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VisualRequest {
    pub path: String,
    /// `png` (a `data:image/png;base64,` URL) or `svg` (markup).
    pub kind: String,
    pub data: String,
    /// Replace an existing file (confirmed by the user).
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, Serialize)]
pub(crate) struct VisualSaved {
    pub path: String,
    pub bytes: usize,
}

/// The bytes to write for a visual export, checked.
fn visual_bytes(kind: &str, data: &str) -> anyhow::Result<Vec<u8>> {
    match kind {
        "png" => {
            let b64 = data
                .strip_prefix("data:image/png;base64,")
                .ok_or_else(|| anyhow::anyhow!("not a PNG image"))?;
            if b64.len() > MAX_VISUAL_BYTES / 3 * 4 + 4 {
                anyhow::bail!(
                    "images are limited to {}",
                    debrief_plugin_api::units::bytes(MAX_VISUAL_BYTES as u64)
                );
            }
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(b64)
                .map_err(|_| anyhow::anyhow!("the PNG image is not valid base64"))?;
            if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                anyhow::bail!("not a PNG image");
            }
            Ok(bytes)
        }
        "svg" => {
            if data.len() > MAX_VISUAL_BYTES {
                anyhow::bail!(
                    "images are limited to {}",
                    debrief_plugin_api::units::bytes(MAX_VISUAL_BYTES as u64)
                );
            }
            let clean = debrief_core::svg::sanitize(data, &debrief_core::svg::FIGURE)?;
            Ok(format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{clean}\n").into_bytes())
        }
        other => anyhow::bail!("unknown image kind \"{other}\" (use png or svg)"),
    }
}

/// Saves a chart or timeline image (PNG or sanitised SVG) where the user chose.
#[tauri::command]
pub(crate) async fn save_visual(grants: WindowGrants, op: OpId, request: VisualRequest) -> CmdResult<VisualSaved> {
    tauri::async_runtime::spawn_blocking(move || {
        let target = grants.write(&request.path, &[request.kind.as_str()])?.path().to_path_buf();
        check_overwrite(Path::new(&request.path), request.overwrite)?;
        let bytes = visual_bytes(&request.kind, &request.data).map_err(err)?;
        std::fs::write(&target, &bytes).map_err(|e| format!("cannot write {}: {e}", target.display()))?;
        log::info!(Kind = request.kind.as_str(), Bytes = bytes.len() as u64; "Image exported");
        written(
            op.as_deref(),
            "visual",
            &target,
            &[("Format", &request.kind), ("Bytes", &bytes.len().to_string())],
        );
        Ok(VisualSaved {
            path: target.to_string_lossy().into_owned(),
            bytes: bytes.len(),
        })
    })
    .await
    .map_err(err)?
}

/// Share bundles of the log files are replaced by projects (`.debriefz` of the store, ADR 0014 §6): saving the
/// project is how a workspace is shared now.
fn bundles_replaced() -> CmdError {
    CmdError::new(ErrorCode::Unsupported, "share bundles of the log files are replaced by projects")
        .hint("Save the project (File ▸ Save Project): the .debriefz opens anywhere, without the original files.")
}

/// What a bundle with `options` would contain (sizes before compression).
#[tauri::command]
pub(crate) async fn estimate_bundle(state: CurrentWindow, options: BundleOptions) -> CmdResult<BundleEstimate> {
    let _ = (state, options);
    Err(bundles_replaced())
}

/// Writes a shareable `.debriefz` bundle of the window's workspace (replaced by projects).
#[tauri::command]
pub(crate) async fn create_bundle<R: Runtime>(
    app: AppHandle<R>,
    state: CurrentWindow,
    op: OpId,
    options: BundleOptions,
    path: String,
    overwrite: Option<bool>,
) -> CmdResult<u64> {
    let _ = (app, state, op, options, path, overwrite);
    Err(bundles_replaced())
}

/// Opens a `.debriefz`: extracts it into its own temporary folder (archive
/// limits, no path may leave it), checks it against its manifest and opens
/// its project read-only. A bundle without a project (rare) opens its files.
/// One import job does it all and the command returns its id at once; the job's value is the `OpenedProject`.
#[tauri::command]
pub(crate) async fn open_bundle<R: Runtime>(
    app: AppHandle<R>,
    state: CurrentWindow,
    grants: WindowGrants,
    op: OpId,
    path: String,
) -> CmdResult<u64> {
    let source = grants.read_file(&path, &["debriefz"])?.path().to_path_buf();
    // Unpacking is part of the import: the job unpacks, then opens what the bundle holds.
    let spec = crate::jobs::JobSpec::new(crate::jobs::JobKind::Import, "Open the bundle")
        .window(state.label())
        .link(crate::jobs::JobLink::Path { path: path.clone() })
        .keyed(
            crate::jobs::key::JobKey::new("open-bundle", Some(state.label()))
                .path(&source)
                .finish(),
        );
    let (controls, flag) = crate::engine::import::controls();
    let (handle, win) = (app.clone(), state.clone());
    crate::jobs::start_value(&app, spec, controls, move |ctx: &crate::jobs::JobCtx| {
        ctx.message("Unpacking and checking the bundle");
        let root = bundles_root().ok_or_else(bundles_unavailable)?;
        let extracted = debrief_core::bundle::extract(&source, &root).map_err(err)?;
        touch_bundle_folder(&extracted.dir);
        // Debrief's own folder: what the bundle holds may be opened from this window.
        grants.grant(&extracted.dir, crate::paths::Access::Read, crate::paths::GrantSource::Output)?;
        let mut opened = match &extracted.project {
            Some(project) => {
                let shown = project.to_string_lossy().into_owned();
                crate::workspace_commands::open_project_file_in_job(&handle, &win, ctx, &flag, op, project.clone(), shown)?
            }
            None => {
                let dir = extracted.dir.to_string_lossy().into_owned();
                let summary = crate::workspace_commands::open_in_job(&handle, &win, ctx, &flag, vec![dir], false)?;
                crate::services::project::OpenedProject {
                    path: String::new(),
                    name: String::new(),
                    summary,
                    profile: win.profile_doc(),
                    ui: Value::Null,
                    reports: Vec::new(),
                    missing: Vec::new(),
                    read_only: true,
                    bundle: None,
                    folder: None,
                }
            }
        };
        // Read-only: no project file to save over; Save asks for a new place.
        win.set_project(None);
        opened.path = path;
        opened.read_only = true;
        opened.bundle = Some(serde_json::to_value(&extracted.manifest).map_err(err)?);
        opened.folder = Some(extracted.dir.to_string_lossy().into_owned());
        log::info!(Manifest = extracted.manifest.is_some(); "Bundle opened");
        crate::store_pane::order_events_after_open(&handle, &win);
        Ok(crate::jobs::Done::new(opened).with_result(crate::jobs::JobResult::workspace()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Json as _;

    /// An opened or restored bundle counts as used now: the sweep goes by the last use, not by the extraction.
    #[test]
    fn touching_a_bundle_folder_protects_it_from_the_sweep() {
        let root = tempfile::tempdir().unwrap();
        let now = std::time::SystemTime::now();
        let old = now - std::time::Duration::from_secs(10 * 24 * 3600);
        for name in ["used", "idle"] {
            let p = root.path().join(name);
            std::fs::create_dir_all(p.join("logs")).unwrap();
            std::fs::write(p.join("logs").join("a.log"), b"x").unwrap();
            crate::app_dirs::set_folder_mtime(&p, old).unwrap();
        }
        assert!(touch_folder_under(root.path(), &root.path().join("used").join("logs").join("a.log"), now).unwrap());
        assert!(
            !touch_folder_under(root.path(), &paddock_testkit::path::abs(["somewhere", "else"]), now).unwrap(),
            "outside: ignored"
        );
        crate::app_dirs::sweep_old_at(
            root.path(),
            None,
            STALE_BUNDLE_AGE,
            now,
            "extracted bundles",
            &crate::app_dirs::keep_never,
        );
        assert!(root.path().join("used").exists(), "used lately: kept");
        assert!(!root.path().join("idle").exists(), "idle for 10 days: removed");
    }

    /// A saved session that names a source in an old extraction keeps that folder from the start-up sweep.
    #[test]
    fn a_folder_a_saved_session_names_survives_the_sweep() {
        let root = tempfile::tempdir().unwrap();
        let now = std::time::SystemTime::now();
        let old = now - std::time::Duration::from_secs(10 * 24 * 3600);
        for name in ["named", "unnamed"] {
            std::fs::create_dir_all(root.path().join(name).join("logs")).unwrap();
            crate::app_dirs::set_folder_mtime(&root.path().join(name), old).unwrap();
        }
        let elsewhere = tempfile::tempdir().unwrap();
        let sources = vec![root.path().join("named").join("logs"), elsewhere.path().join("file.log")].into();
        assert_eq!(touch_session_sources(root.path(), &sources, now).unwrap(), 1);
        let handle = start_bundle_sweep(root.path(), &sources, true).unwrap();
        assert_eq!(handle.join().unwrap(), 1);
        assert!(root.path().join("named").exists(), "named by a session: kept");
        assert!(!root.path().join("unnamed").exists());
    }

    /// A source of a saved session is named as it was opened. It may be gone, or a file in an archive, which has no path of its own.
    #[test]
    fn a_bundle_is_found_by_either_of_its_names() {
        let t = crate::test_support::TempDir::new("bundle-names");
        let root = t.0.join("bundles");
        std::fs::create_dir_all(root.join("b")).unwrap();
        std::fs::write(root.join("b").join("there.log"), "x").unwrap();
        std::fs::write(root.join("b").join("logs.zip"), "x").unwrap();
        let names = crate::test_support::both_names(&t, &root);
        let real = std::fs::canonicalize(root.join("b")).unwrap();
        for (root, named) in names.iter().flat_map(|a| names.iter().map(move |b| (a, b))) {
            for source in ["there.log", "gone.log", "gone/x.log", "logs.zip!/x.log"] {
                let found = bundle_folder_of(root, &named.join("b").join(source));
                let found = found.map(|folder| std::fs::canonicalize(folder).unwrap());
                assert_eq!(found, Some(real.clone()), "{root:?} {named:?} {source}");
            }
            assert_eq!(bundle_folder_of(root, &t.0.join("elsewhere").join("x.log")), None);
            assert_eq!(bundle_folder_of(root, named), None, "the folder of all bundles is none");
        }
    }

    fn life_with_a_session_naming(data: &Path, source: &Path) -> crate::lifecycle::Lifecycle {
        let project = debrief_core::project::ProjectFile {
            version: 1,
            name: "saved".into(),
            sources: vec![source.to_string_lossy().into_owned()],
            profile: "name = 'x'".into(),
            ..Default::default()
        };
        crate::lifecycle::SessionStore::new(data.to_path_buf())
            .save("main", &project)
            .unwrap();
        crate::lifecycle::Lifecycle::begin(Some(data.to_path_buf()), false)
    }

    /// End to end: a saved session on disk names a source in an old extraction; the start-up work keeps that folder and
    /// removes the old one nobody names.
    #[test]
    fn start_up_keeps_the_extraction_a_saved_session_names_and_sweeps_the_rest() {
        let data = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(10 * 24 * 3600);
        for name in ["named", "unnamed"] {
            std::fs::create_dir_all(root.path().join(name).join("logs")).unwrap();
            crate::app_dirs::set_folder_mtime(&root.path().join(name), old).unwrap();
        }
        let life = life_with_a_session_naming(data.path(), &root.path().join("named").join("logs"));
        let handle = prepare_bundles(root.path(), Some(&life), true).expect("main instance sweeps");
        assert_eq!(handle.join().unwrap(), 1);
        assert!(root.path().join("named").exists(), "named by a saved session: kept");
        assert!(!root.path().join("unnamed").exists(), "named by nobody: removed");
    }

    #[test]
    fn nothing_is_swept_while_a_saved_session_cannot_be_read() {
        use crate::lifecycle::{Lifecycle, SessionStore};
        let data = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let project = debrief_core::project::ProjectFile::default();
        let saved = SessionStore::new(data.path().to_path_buf()).save("main", &project).unwrap();
        std::fs::write(saved, "{ not json").unwrap();
        let life = Lifecycle::begin(Some(data.path().to_path_buf()), false);
        assert!(prepare_bundles(root.path(), Some(&life), true).is_none());
    }

    #[test]
    fn nothing_is_swept_without_a_lifecycle() {
        let root = tempfile::tempdir().unwrap();
        assert!(prepare_bundles(root.path(), None, true).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn nothing_is_swept_when_a_named_bundle_cannot_be_marked_as_in_use() {
        let root = tempfile::tempdir().unwrap();
        let named = root.path().join("named");
        std::fs::create_dir(&named).unwrap();
        let _rights = paddock_testkit::shut_folder(&named, 0o000);
        if std::fs::read_dir(&named).is_ok() {
            paddock_testkit::not_measured!("this user (root) reads what nobody may read");
        }
        let data = tempfile::tempdir().unwrap();
        let life = life_with_a_session_naming(data.path(), &named.join("a.log"));
        assert!(prepare_bundles(root.path(), Some(&life), true).is_none());
    }

    /// An entry of an archive in the bundle: no file has that name.
    #[test]
    fn a_source_inside_an_archive_keeps_its_bundle_folder() {
        let root = tempfile::tempdir().unwrap();
        let bundle = root.path().join("named");
        std::fs::create_dir(&bundle).unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        assert!(touch_folder_under(root.path(), &bundle.join("logs.zip!").join("a.log"), later).unwrap());
        // A folder that went meanwhile holds nothing back.
        assert!(!touch_folder_under(root.path(), &root.path().join("gone").join("a.log"), later).unwrap());
    }

    #[test]
    fn a_second_instance_starts_no_bundle_sweep() {
        let root = tempfile::tempdir().unwrap();
        let needed = Vec::new().into();
        assert!(start_bundle_sweep(root.path(), &needed, false).is_none());
        assert!(start_bundle_sweep(root.path(), &needed, true).unwrap().join().is_ok());
    }

    /// No data folder: no bundle folder (opening a bundle is refused with the next step), and a data folder gives
    /// `<data>/bundles`, never a folder in the shared temp folder.
    #[test]
    fn without_a_data_folder_bundles_cannot_be_opened() {
        assert_eq!(
            resolve_bundles_root(Err(tauri::Error::WindowNotFound)),
            None,
            "start-up: no folder, no bundles"
        );
        let m = bundles_under(Err(tauri::Error::WindowNotFound)).unwrap_err();
        assert!(m.starts_with("Opening bundles is unavailable"), "{m}");
        assert!(m.contains("user profile folder could not be found"), "{m}");
        assert_eq!(
            bundles_under(Ok(PathBuf::from("/data"))),
            Ok(PathBuf::from("/data").join("bundles"))
        );
        let e = bundles_unavailable();
        assert_eq!(e.code, crate::error::ErrorCode::Unavailable);
        assert!(e.message.contains("user profile folder could not be found"), "{}", e.message);
    }

    use crate::test_support::Now as _;
    use crate::test_support::{block, job_done, main_window, samples, test_app, TempDir};
    use serde_json::json;
    use tauri::Manager;

    fn tiny_png() -> String {
        let bytes = b"\x89PNG\r\n\x1a\nrest-of-image";
        format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
    }

    #[test]
    fn visuals_are_validated_sanitised_and_written() {
        let _log = crate::activity::test_capture();
        let d = TempDir::new("share-visuals");
        let app = crate::test_support::test_app(None);
        crate::paths::allow_under(app.handle(), "main", &d.0);
        let png = d.0.join("a.png").to_string_lossy().into_owned();
        let saved = block(save_visual(
            WindowGrants::of(app.handle(), "main"),
            OpId(Some("op-visual".into())),
            VisualRequest {
                path: png.clone(),
                kind: "png".into(),
                data: tiny_png(),
                overwrite: false,
            },
        ))
        .unwrap();
        assert_eq!(saved.bytes, 21);
        let e = crate::tools::tests::domain_event("export.written", "op-visual");
        assert_eq!(
            (e.props["Export"].as_str(), e.props["Format"].as_str(), e.props["Bytes"].as_str()),
            ("visual", "png", "21")
        );
        assert!(e.props["Path"].ends_with("/a.png") && !e.props["Path"].contains("share-visuals"));
        let again = |overwrite| {
            block(save_visual(
                WindowGrants::of(app.handle(), "main"),
                OpId::default(),
                VisualRequest {
                    path: png.clone(),
                    kind: "png".into(),
                    data: tiny_png(),
                    overwrite,
                },
            ))
        };
        assert_eq!(
            again(false).unwrap_err(),
            crate::error::file_exists(format!("{png} already exists; confirm to replace it"))
        );
        assert_eq!(again(true).unwrap().bytes, 21);
        assert!(std::fs::read(&png).unwrap().starts_with(b"\x89PNG"));

        let svg = d.0.join("a.svg").to_string_lossy().into_owned();
        block(save_visual(
            WindowGrants::of(app.handle(), "main"),
            OpId::default(),
            VisualRequest {
                path: svg.clone(),
                kind: "svg".into(),
                data: "<svg><script>alert(1)</script><text>ok</text></svg>".into(),
                overwrite: false,
            },
        ))
        .unwrap();
        let text = std::fs::read_to_string(&svg).unwrap();
        assert!(text.starts_with("<?xml") && text.contains("<text>ok</text>") && !text.contains("script"));

        let bad = |kind: &str, data: &str, path: &str| {
            block(save_visual(
                WindowGrants::of(app.handle(), "main"),
                OpId::default(),
                VisualRequest {
                    path: path.into(),
                    kind: kind.into(),
                    data: data.into(),
                    overwrite: true,
                },
            ))
            .unwrap_err()
        };
        assert!(bad("png", "data:image/gif;base64,AAAA", &png).contains("not a PNG"));
        assert!(bad("png", "data:image/png;base64,!!!", &png).contains("base64"));
        let gif = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(b"GIF89a")
        );
        assert!(bad("png", &gif, &png).contains("not a PNG"));
        assert!(bad("png", &format!("data:image/png;base64,{}", "A".repeat(MAX_VISUAL_BYTES * 2)), &png).contains("limited"));
        assert!(bad("svg", &"a".repeat(MAX_VISUAL_BYTES + 1), &svg).contains("limited"));
        assert!(bad("svg", "<p/>", &svg).contains("<svg> root"));
        assert!(bad("gif", "x", &d.0.join("a.gif").to_string_lossy()).contains("unknown image kind"));
        assert!(bad("png", &tiny_png(), &svg).contains(".png"));
    }

    fn opened(tag: &str) -> (tauri::App<tauri::test::MockRuntime>, TempDir) {
        let d = TempDir::new(tag);
        let app = test_app(Some(d.0.join("profiles")));
        crate::paths::allow_under(app.handle(), "main", &d.0);
        let paths = vec![samples().join("serilog-clef").to_string_lossy().into_owned()];
        crate::test_support::finished(
            &app,
            block(crate::workspace_commands::open_paths(
                app.handle().clone(),
                main_window(&app),
                paths,
            )),
        )
        .unwrap()
        .json();
        let toml = "name = 'Shared'\n[redact]\ndetectors = ['email', 'ipv4']\n";
        crate::test_support::job_done(
            &app,
            crate::profile::save_profile(app.handle().clone(), app.state(), main_window(&app), OpId::default(), toml.into())
                .now()
                .unwrap(),
        );
        (app, d)
    }

    fn report_json() -> Value {
        json!({"id": "r1", "title": "Outage <b>", "sections": [{"id": "s", "title": "S", "blocks": [
            {"id": "b", "type": "events", "ids": [0, 1]},
            {"id": "c", "type": "text", "markdown": "**bold** <script>x</script>"}
        ]}]})
    }

    #[test]
    fn redacted_view_previews_and_tiles() {
        let (app, _d) = opened("share-view");
        let st = || main_window(&app);
        let _log = crate::activity::test_capture();
        // The profile has detectors, so the view switches on (a profile without rules is refused in the engine's tests).
        let on = block(set_redacted_view(st(), OpId(Some("op-redact".into())), true)).unwrap().json();
        assert_eq!(on["redactedView"], true);
        assert_eq!(
            crate::tools::tests::domain_event("redaction.toggled", "op-redact").props["Enabled"],
            "true"
        );
        let summary = block(set_redacted_view(st(), OpId(Some("op-off".into())), false)).unwrap().json();
        assert_eq!(summary["redactedView"], false);
        assert_eq!(
            crate::tools::tests::domain_event("redaction.toggled", "op-off").props["Enabled"],
            "false"
        );
        let p = block(preview_redaction(
            st(),
            RedactionPreviewRequest {
                sample: "a@b.io".into(),
                toml: None,
            },
        ))
        .unwrap();
        assert_eq!(p.after, "<email>");
        let s: RedactionSummaryRequest = serde_json::from_value(json!({})).unwrap();
        let sum = block(redaction_summary(st(), s)).unwrap();
        assert!(sum.scanned > 0, "the summary reads the store's events");
        let t: TileRequest = serde_json::from_value(json!({"tile": {"id": "t", "type": "stat", "query": "| stats count()"}})).unwrap();
        let data = serde_json::to_value(block(dashboard_tile(st(), t)).unwrap()).unwrap();
        assert_eq!(data["kind"], "stat");
        assert!(data["value"].as_f64().unwrap() > 0.0);
        let bad: TileRequest = serde_json::from_value(json!({"tile": {"id": "t", "type": "stat"}})).unwrap();
        assert!(block(dashboard_tile(st(), bad)).unwrap_err().contains("needs a query"));
    }

    #[test]
    fn message_lines_say_what_was_written_and_redacted() {
        let hit = |count| debrief_core::redact::RuleHits {
            rule: "email".into(),
            count,
        };
        assert_eq!(report_line(&[], false), "Report written.");
        assert_eq!(report_line(&[hit(1)], true), "Report written (1 value redacted).");
        assert_eq!(report_line(&[hit(2), hit(3)], true), "Report written (5 values redacted).");
    }

    #[test]
    fn reports_export_as_html_and_pdf() {
        let (app, d) = opened("share-report");
        let st = || main_window(&app);
        let req = |format: &str, name: &str, redact: bool| ReportExportRequest {
            report: report_json(),
            format: format.into(),
            path: d.0.join(name).to_string_lossy().into_owned(),
            redact,
            theme: Theme::Dark,
            overwrite: false,
        };
        let _log = crate::activity::test_capture();
        // The export runs as a background job: the command returns it at once.
        let html = block(export_report(
            app.handle().clone(),
            st(),
            OpId(Some("op-report".into())),
            req("html", "r.html", true),
        ))
        .unwrap();
        let line = job_done(&app, html);
        assert!(line.starts_with("Report written (") && line.ends_with("redacted)."), "{line}");
        assert_eq!(
            crate::tools::tests::domain_event("export.written", "op-report").props["Export"],
            "report"
        );
        let text = std::fs::read_to_string(d.0.join("r.html")).unwrap();
        assert!(text.contains("Outage &lt;b&gt;") && !text.contains("<script"));
        let pdf = block(export_report(
            app.handle().clone(),
            st(),
            OpId::default(),
            req("pdf", "r.pdf", false),
        ))
        .unwrap();
        // Nobody waits for this one: its message says what was written, with "Show in folder".
        let notice = || {
            let all = serde_json::to_value(app.state::<crate::notification_centre::NotificationCentre>().snapshot("main")).unwrap();
            all["notices"]
                .as_array()
                .unwrap()
                .iter()
                .find(|n| n["primary"] == json!({"type": "showInFolder", "jobId": pdf}))
                .cloned()
        };
        crate::jobs::wait_until("the message", || notice().is_some());
        assert_eq!(notice().unwrap()["body"], "Report written.");
        assert!(std::fs::read(d.0.join("r.pdf")).unwrap().starts_with(b"%PDF-"));
        let again = block(export_report(
            app.handle().clone(),
            st(),
            OpId::default(),
            req("pdf", "r.pdf", false),
        ))
        .unwrap_err();
        assert!(again.message.ends_with("r.pdf already exists; confirm to replace it"), "{again}");
        let mut confirmed = req("pdf", "r.pdf", false);
        confirmed.overwrite = true;
        let replaced = block(export_report(app.handle().clone(), st(), OpId::default(), confirmed)).unwrap();
        job_done(&app, replaced);
        assert!(block(export_report(
            app.handle().clone(),
            st(),
            OpId::default(),
            req("docx", "r.docx", false)
        ))
        .unwrap_err()
        .contains("unknown report format"));
        assert!(block(export_report(
            app.handle().clone(),
            st(),
            OpId::default(),
            req("pdf", "r.html", false)
        ))
        .unwrap_err()
        .contains(".pdf"));
        let mut bad = req("html", "x.html", false);
        bad.report = json!({"title": "no id"});
        assert!(block(export_report(app.handle().clone(), st(), OpId::default(), bad))
            .unwrap_err()
            .contains("not a valid report"));
        assert!(parse_report(json!({"id": "x", "title": "a".repeat(MAX_REPORT_JSON)}))
            .unwrap_err()
            .contains("limited"));
    }

    #[test]
    fn share_bundles_are_replaced_by_projects_and_old_bundles_open_read_only() {
        let (app, d) = opened("share-bundle");
        let st = || main_window(&app);
        let options = || -> BundleOptions {
            serde_json::from_value(
                json!({"name": "Case", "content": "events", "redact": false, "ui": {"x": 1}, "reports": [report_json()]}),
            )
            .unwrap()
        };
        assert_eq!(
            block(estimate_bundle(st(), options())).unwrap_err().code,
            crate::ErrorCode::Unsupported
        );
        let path = d.0.join("case.debriefz").to_string_lossy().into_owned();
        let e = block(create_bundle(
            app.handle().clone(),
            st(),
            OpId::default(),
            options(),
            path.clone(),
            None,
        ))
        .unwrap_err();
        assert!(e.hint.unwrap().contains("Save the project"));
        // A bundle written by an earlier Debrief (the engine's writer) still opens, read-only.
        let mut ws = debrief_core::Workspace::new(debrief_core::Profile::default_profile()).unwrap();
        ws.open(&[samples().join("log4net")]).unwrap();
        ws.write_bundle(&options(), debrief_core::DEFAULT_PROFILE_TOML, std::path::Path::new(&path))
            .unwrap();
        let total = block(crate::workspace_commands::workspace_summary(st())).unwrap().json()["total"].clone();
        let opened = crate::test_support::finished(
            &app,
            crate::test_support::returns_fast(
                app.handle(),
                "open_bundle",
                open_bundle(
                    app.handle().clone(),
                    st(),
                    crate::paths::WindowGrants::of(app.handle(), "main"),
                    OpId::default(),
                    path.clone(),
                ),
            ),
        )
        .unwrap()
        .json();
        assert_eq!(opened["readOnly"], true);
        assert_eq!(opened["name"], "Case");
        assert_eq!(opened["ui"]["x"], 1);
        assert_eq!(opened["reports"][0]["id"], "r1");
        assert_eq!(opened["bundle"]["format"], "debrief-share");
        assert!(opened["summary"]["total"].as_u64().unwrap() > 0);
        let _ = total;
        assert!(st().project().is_none());
        // Saving into the bundle's folder is refused.
        let inside = PathBuf::from(opened["folder"].as_str().unwrap()).join("p.debriefz");
        assert!(block(crate::workspace_commands::save_project(
            app.handle().clone(),
            st(),
            crate::paths::WindowGrants::of(app.handle(), "main"),
            OpId::default(),
            inside.to_string_lossy().into_owned(),
            "x".into(),
            Value::Null,
            None,
            None
        ))
        .unwrap_err()
        .contains("read-only"));

        // A plain zip of logs opens its files.
        let plain = d.0.join("plain.debriefz");
        {
            use std::io::Write;
            let mut z = zip::ZipWriter::new(std::fs::File::create(&plain).unwrap());
            z.start_file("a.clef", zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b"{\"@t\":\"2026-10-14T10:00:00Z\",\"@m\":\"x\"}\n").unwrap();
            z.finish().unwrap();
        }
        let opened = crate::test_support::finished(
            &app,
            block(open_bundle(
                app.handle().clone(),
                st(),
                crate::paths::WindowGrants::of(app.handle(), "main"),
                OpId::default(),
                plain.to_string_lossy().into_owned(),
            )),
        )
        .unwrap()
        .json();
        assert_eq!(opened["bundle"], Value::Null);
        assert!(crate::test_support::finished(
            &app,
            block(open_bundle(
                app.handle().clone(),
                st(),
                crate::paths::WindowGrants::of(app.handle(), "main"),
                OpId::default(),
                d.0.join("missing.debriefz").to_string_lossy().into_owned()
            ))
        )
        .is_err());
        assert!(refuse_bundle_folder(&d.0.join("ok.debriefproj").to_string_lossy()).is_ok());
    }
}
