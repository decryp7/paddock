//! "Report a problem": one zip the user reviews and saves, to attach to a bug report. Nothing is sent
//! anywhere. It holds the activity log and a bounded window of Debrief's own logs, the logs of the child
//! processes Debrief supervises (the store worker, plugin processes) with a `processes.json` summary,
//! the error snapshots (their details with breadcrumbs; the screenshots only when the user ticks the box), the steps to reproduce, system information (no secrets),
//! the last crash marker and recoverable sessions, the user's description, and a versioned `manifest.json`
//! listing every file with its kind (Debrief opens such a zip as a diagnostics workspace: [`open`]).
//! Also Help ▸ Show activity log, which opens Debrief's own logs filtered to the activity entries.
//!
//! The same report is written without the UI by `debrief-app --export-diagnostics` ([`cli`]).
//!
//! Commands: `problem_report_preview`, `save_problem_report`, `open_activity_log`, and [`open`]'s.

use crate::app::App;
pub mod children;
pub mod cli;
pub mod manifest;
pub mod open;
pub mod recovery;
pub mod redaction;
#[cfg(test)]
pub(crate) mod sample;
pub mod unread;

use super::breadcrumbs::Breadcrumb;
use super::privacy::is_secret_key;
use crate::snapshots::{tail_of, SnapshotStore};
use crate::{err, CmdResult};
use debrief_ipc::child_log::ProcessSummary;
use jiff::tz::TimeZone;
use jiff::Timestamp;
use manifest::{FileKind, Manifest, ManifestFile};
use paddock_diag::RedactionCounts;
use paddock_env::PartNotes;
use serde::Serialize;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use unread::{files_in, Unread};

/// Debrief log bytes in a report, over the current and the newest rotated file.
pub const LOG_WINDOW: u64 = 2 * 1024 * 1024;
/// Longest description kept (bytes, cut at a character boundary).
pub const MAX_DESCRIPTION: usize = 10 * 1024;
/// Breadcrumbs the steps to reproduce are made from.
const REPORT_BREADCRUMBS: usize = 200;
/// Most error snapshots included (the newest).
const MAX_SNAPSHOTS: usize = 10;
/// Largest settings file read for the system information.
const MAX_CONFIG_FILE: u64 = 1 << 20;

/// One file of the report as previewed.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReportEntry {
    pub name: String,
    pub bytes: u64,
    pub summary: String,
}

/// What `problem_report_preview` returns: the files the zip would hold, the steps and the system info.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProblemReportPreview {
    pub entries: Vec<ReportEntry>,
    pub steps: Vec<String>,
    pub system_info: Value,
}

/// A plugin as listed in the system info.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PluginLine {
    pub id: String,
    pub version: String,
    pub status: String,
}

/// Everything a report is made from (gathered from the app, by the command line, or built by tests).
pub struct ReportInputs {
    pub log_dir: Option<PathBuf>,
    pub config_dir: Option<PathBuf>,
    /// Debrief's data folder: the running marker and the sessions a crash restore offers.
    pub data_dir: Option<PathBuf>,
    pub snapshots: Option<SnapshotStore>,
    pub plugins: Vec<PluginLine>,
    pub breadcrumbs: Vec<Breadcrumb>,
    pub safe_mode: bool,
    /// The children as this session supervises them now (empty when none run, e.g. on the command line).
    pub live_children: Vec<ProcessSummary>,
    /// Whether this run found that the previous one did not close properly (`None`: not known here).
    pub previous_crash: Option<bool>,
    /// When the report is made (also the time of every zip entry).
    pub created_at: Timestamp,
    /// Replaces the gathered system information (reproducible samples).
    pub system_override: Option<Value>,
    /// Whether the window screenshots of the error snapshots go in. Off unless the user ticks the box in the
    /// report dialog: a screenshot can show imported log content the text redaction cannot reach.
    pub include_screenshots: bool,
    /// Removes secrets and personal data from every file of the report that is not the user's own description: the logs, the
    /// child logs and every JSON file, the steps and the preview.
    pub redactor: paddock_diag::Redactor,
}

impl ReportInputs {
    /// Inputs with nothing in them, made now.
    pub fn empty() -> ReportInputs {
        ReportInputs {
            log_dir: None,
            config_dir: None,
            data_dir: None,
            snapshots: None,
            plugins: Vec::new(),
            breadcrumbs: Vec::new(),
            safe_mode: false,
            live_children: Vec::new(),
            previous_crash: None,
            created_at: Timestamp::now(),
            system_override: None,
            include_screenshots: false,
            redactor: redaction::machine_redactor(),
        }
    }

    /// The children's log folder (`<logs>/children`).
    pub fn children_dir(&self) -> Option<PathBuf> {
        self.log_dir.as_deref().map(children_dir)
    }
}

/// The children's log folder under Debrief's log folder.
pub fn children_dir(log_dir: &Path) -> PathBuf {
    log_dir.join("children")
}

/// One file of the zip.
pub(crate) struct ReportFile {
    pub name: String,
    pub kind: FileKind,
    pub data: Vec<u8>,
    pub summary: String,
    /// What the redaction removed from this file.
    pub redacted: RedactionCounts,
}

/// The description, cut to [`MAX_DESCRIPTION`] bytes at a character boundary.
pub fn cap_description(text: &str) -> String {
    if text.len() <= MAX_DESCRIPTION {
        return text.to_string();
    }
    let mut end = MAX_DESCRIPTION;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// Removes every value whose key names a secret, at any depth.
pub fn without_secrets(v: &Value) -> Value {
    match v {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(k, _)| !is_secret_key(k))
                .map(|(k, v)| (k.clone(), without_secrets(v)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(without_secrets).collect()),
        other => other.clone(),
    }
}

/// Debrief's own log files, newest first: today's daily file, then older daily files (and earlier versions'
/// `debrief.log`, `debrief_*.log`) by modification time. With it, what of the folder can't be read.
pub fn log_files(log_dir: &Path) -> (Vec<PathBuf>, Vec<Unread>) {
    let name = crate::diagnostics::LOG_NAME;
    let active = crate::logging::active_log_file(log_dir);
    let (mut rotated, unread) = files_in(log_dir, "the log folder", |n| n.starts_with(name) && n.ends_with(".log"));
    let now = rotated.iter().position(|f| f.path == active).map(|i| rotated.remove(i).path);
    // A file whose time the system doesn't say comes last.
    rotated.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| b.path.cmp(&a.path)));
    (now.into_iter().chain(rotated.into_iter().map(|f| f.path)).collect(), unread)
}

/// The newest [`LOG_WINDOW`] bytes of Debrief's logs: the current file's tail, then the newest rotated file
/// with what is left. Returns (file name, bytes), newest first, and what can't be read.
fn log_window(log_dir: &Path) -> (Vec<(String, Vec<u8>)>, Vec<Unread>) {
    let mut left = LOG_WINDOW;
    let mut out = Vec::new();
    let (files, mut unread) = log_files(log_dir);
    for path in files.into_iter().take(2) {
        if left == 0 {
            break;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match tail_of(&path, left) {
            Ok(tail) => {
                left = left.saturating_sub(tail.len() as u64);
                out.push((name, tail));
            }
            Err(e) => unread.push(Unread::new(name, &e)),
        }
    }
    (out, unread)
}

/// Every log that belongs in a report and can't be read: Debrief's own and its child processes'.
pub(crate) fn unread_logs(inputs: &ReportInputs) -> Vec<Unread> {
    let mut all = inputs.log_dir.as_deref().map(log_window).unwrap_or_default().1;
    all.extend(children::collect(inputs.children_dir().as_deref(), &[]).unread);
    all
}

/// Whether a CLEF line is an activity entry (`SourceContext = Debrief.Activity`).
fn activity_entry(line: &str) -> Option<Value> {
    let v = serde_json::from_str::<Value>(line).ok()?;
    (v.get("SourceContext").and_then(Value::as_str) == Some(super::SOURCE_CONTEXT)).then_some(v)
}

/// The activity entries (`SourceContext = Debrief.Activity`) among CLEF lines, oldest first.
fn activity_lines(logs: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    // Oldest file first, so the result reads in time order.
    for (_, bytes) in logs.iter().rev() {
        for line in String::from_utf8_lossy(bytes).lines() {
            if activity_entry(line).is_some() {
                out.extend_from_slice(line.as_bytes());
                out.push(b'\n');
            }
        }
    }
    out
}

/// Breadcrumbs rebuilt from the activity entries of a log (the newest `max`), for a report made when the
/// session that logged them is gone (the command line).
pub fn breadcrumbs_from_log(activity: &[u8], max: usize) -> Vec<Breadcrumb> {
    let mut out: Vec<Breadcrumb> = String::from_utf8_lossy(activity)
        .lines()
        .filter_map(activity_entry)
        .filter_map(|v| {
            let time = v.get("@t").and_then(Value::as_str)?.to_string();
            let props = v
                .as_object()?
                .iter()
                .filter(|(k, _)| !k.starts_with('@'))
                .map(|(k, v)| {
                    let s = match v {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    (k.clone(), s)
                })
                .collect();
            Breadcrumb::from_props(time, &props)
        })
        .collect();
    let skip = out.len().saturating_sub(max);
    out.split_off(skip)
}

/// A settings file: missing is fine (`None`); too large or not JSON is a reason (never its content).
fn read_config(path: &Path) -> Result<Option<Value>, String> {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot be read ({})", e.kind())),
    };
    if meta.len() > MAX_CONFIG_FILE {
        return Err(format!("is larger than {} KB", MAX_CONFIG_FILE / 1024));
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot be read ({})", e.kind()))?;
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|e| format!("is not valid JSON (line {}, column {})", e.line(), e.column()))
}

/// OS, build, memory, plugins and settings (secrets removed), and the settings files that could not be read.
pub fn system_info(inputs: &ReportInputs) -> Value {
    if let Some(fixed) = &inputs.system_override {
        return fixed.clone();
    }
    let memory = sysinfo::System::new()
        .inspect_err(|why| log::warn!("memory figures unavailable (sysinfo): {why}; the report says null"))
        .ok()
        .map(|mut sys| {
            sys.refresh_memory();
            (sys.total_memory() / (1024 * 1024), sys.available_memory() / (1024 * 1024))
        });
    let mut unreadable = Vec::new();
    let settings = inputs.config_dir.as_deref().map(|d| {
        let mut section = serde_json::Map::new();
        for (key, file) in [
            ("settings", "settings.json"),
            ("diagnostics", "diagnostics.json"),
            ("plugins", "plugins.json"),
        ] {
            let value = match read_config(&d.join(file)) {
                Ok(v) => v.map(|v| without_secrets(&v)),
                Err(why) => {
                    unreadable.push(json!({ "file": file, "reason": why }));
                    None
                }
            };
            section.insert(key.into(), value.unwrap_or(Value::Null));
        }
        Value::Object(section)
    });
    json!({
        "appVersion": env!("CARGO_PKG_VERSION"),
        "commit": super::build_commit(),
        "sessionId": super::session_id(),
        "os": std::env::consts::OS,
        "osVersion": sysinfo::System::long_os_version().ok(),
        "arch": std::env::consts::ARCH,
        "cpuCores": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0),
        "totalMemoryMb": memory.map(|m| m.0),
        "availableMemoryMb": memory.map(|m| m.1),
        "safeMode": inputs.safe_mode,
        "activityDetail": format!("{:?}", super::config().detail).to_lowercase(),
        "plugins": inputs.plugins,
        "configuration": settings,
        "unreadable": unreadable,
    })
}

/// The settings files the system information could not read, as "file: reason".
pub fn unreadable_settings(info: &Value) -> Vec<String> {
    info.get("unreadable")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|u| Some(format!("{} {}", u.get("file")?.as_str()?, u.get("reason")?.as_str()?)))
                .collect()
        })
        .unwrap_or_default()
}

/// The zip's files, in order, without the manifest.
fn report_files(inputs: &ReportInputs, description: &str) -> Vec<ReportFile> {
    let mut files = Vec::new();
    let description = cap_description(description.trim());
    files.push(ReportFile {
        name: "description.txt".into(),
        kind: FileKind::Description,
        summary: if description.is_empty() {
            "No description".into()
        } else {
            format!("Your description ({} characters)", description.chars().count())
        },
        data: description.into_bytes(),
        redacted: RedactionCounts::default(),
    });
    let (steps, steps_counts) = redaction::redact_steps(&inputs.redactor, &super::steps(&inputs.breadcrumbs, None));
    files.push(ReportFile {
        name: "steps-to-reproduce.txt".into(),
        kind: FileKind::Steps,
        summary: format!(
            "{} steps from your recent activity{}",
            steps.len(),
            redaction::removed_note(&steps_counts)
        ),
        data: steps.join("\n").into_bytes(),
        redacted: steps_counts,
    });
    let (data, counts) = redaction::redacted_json(&inputs.redactor, &inputs.breadcrumbs);
    files.push(ReportFile {
        name: "breadcrumbs.json".into(),
        kind: FileKind::Breadcrumbs,
        summary: format!(
            "{} recent operations (no file contents){}",
            inputs.breadcrumbs.len(),
            redaction::removed_note(&counts)
        ),
        data,
        redacted: counts,
    });
    let info = system_info(inputs);
    let unreadable = unreadable_settings(&info);
    let (data, counts) = redaction::redacted_json(&inputs.redactor, &info);
    files.push(ReportFile {
        name: "system-info.json".into(),
        kind: FileKind::SystemInfo,
        summary: format!(
            "OS, Debrief version and build, memory, plugins, settings without secrets{}{}",
            if unreadable.is_empty() {
                String::new()
            } else {
                format!(" ({} unreadable)", unreadable.len())
            },
            redaction::removed_note(&counts)
        ),
        data,
        redacted: counts,
    });
    let kids = children::collect(inputs.children_dir().as_deref(), &inputs.live_children);
    let (data, counts) = redaction::redacted_json(&inputs.redactor, &kids.processes);
    files.push(ReportFile {
        name: "processes.json".into(),
        kind: FileKind::Processes,
        summary: format!(
            "{}{}",
            children::processes_summary(&kids.processes),
            redaction::removed_note(&counts)
        ),
        data,
        redacted: counts,
    });
    let recovery = recovery::session_recovery(inputs.data_dir.as_deref(), inputs.previous_crash);
    let (data, counts) = redaction::redacted_json(&inputs.redactor, &recovery);
    files.push(ReportFile {
        name: "session-recovery.json".into(),
        kind: FileKind::SessionRecovery,
        summary: format!("{}{}", recovery::summary(&recovery), redaction::removed_note(&counts)),
        data,
        redacted: counts,
    });
    // Redacted first: the activity file below is cut from the redacted lines.
    let mut logs: Vec<(String, Vec<u8>)> = Vec::new();
    let mut log_counts: Vec<RedactionCounts> = Vec::new();
    let (own_logs, mut unread) = inputs.log_dir.as_deref().map(log_window).unwrap_or_default();
    for (name, bytes) in own_logs {
        let (data, counts) = redaction::redact_log(&inputs.redactor, &bytes);
        logs.push((name, data));
        log_counts.push(counts);
    }
    let activity = activity_lines(&logs);
    files.push(ReportFile {
        name: "logs/activity.log".into(),
        kind: FileKind::Activity,
        summary: match activity.iter().filter(|b| **b == b'\n').count() {
            0 if !unread.is_empty() => "Not known: a log of Debrief can't be read".into(),
            n => format!("{n} activity entries"),
        },
        data: activity,
        redacted: RedactionCounts::default(),
    });
    for ((name, data), counts) in logs.into_iter().zip(log_counts) {
        files.push(ReportFile {
            name: format!("logs/{name}"),
            kind: FileKind::Log,
            summary: format!("Debrief's own log (recent part){}", redaction::removed_note(&counts)),
            data,
            redacted: counts,
        });
    }
    unread.extend(kids.unread);
    if !unread.is_empty() {
        let (data, counts) = redaction::redacted_json(&inputs.redactor, &unread);
        files.push(ReportFile {
            name: "logs/not-readable.json".into(),
            kind: FileKind::Other,
            summary: unread::summary(&unread),
            data,
            redacted: counts,
        });
    }
    for log in kids.logs {
        let (data, counts) = redaction::redact_log(&inputs.redactor, &log.data);
        files.push(ReportFile {
            name: format!("logs/children/{}", log.file),
            kind: FileKind::ChildLog,
            summary: format!("{}{}", log.summary, redaction::removed_note(&counts)),
            data,
            redacted: counts,
        });
    }
    if let Some(store) = &inputs.snapshots {
        let all = store.list().unwrap_or_else(|why| {
            let why = format!("the error snapshots can't be listed: {why}");
            let (data, counts) = redaction::redacted_json(&inputs.redactor, &json!({ "reason": why }));
            files.push(ReportFile {
                name: "snapshots/not-readable.json".into(),
                kind: FileKind::Other,
                summary: format!("Not in this report: {why}"),
                data,
                redacted: counts,
            });
            Vec::new()
        });
        let newest = &all[all.len().saturating_sub(MAX_SNAPSHOTS)..];
        for info in newest {
            // Screenshots are opt-in: they show what was on screen, which the text redaction cannot reach.
            if inputs.include_screenshots {
                if let Ok((format, image)) = store.read_image(&info.id) {
                    files.push(ReportFile {
                        name: format!("snapshots/{}.{}", info.id, format.extension()),
                        kind: FileKind::Snapshot,
                        summary: format!("Screenshot: {}", info.reason),
                        data: image,
                        redacted: RedactionCounts::default(),
                    });
                }
            }
            // The error text can name a file the user had open: redacted as a value, string by string.
            let (sidecar, counts) = redaction::redacted_json(&inputs.redactor, info);
            files.push(ReportFile {
                name: format!("snapshots/{}.json", info.id),
                kind: FileKind::SnapshotDetails,
                summary: format!(
                    "Error details and {} breadcrumbs{}",
                    info.breadcrumbs.len(),
                    redaction::removed_note(&counts)
                ),
                data: sidecar,
                redacted: counts,
            });
        }
    }
    files
}

/// Every file of the zip: `manifest.json` (listing the others) first.
pub(crate) fn all_files(inputs: &ReportInputs, description: &str) -> Vec<ReportFile> {
    let files = report_files(inputs, description);
    let info = system_info(inputs);
    let text = |k: &str| info.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let manifest = Manifest::new(
        text("appVersion"),
        text("commit"),
        debrief_core::time::rfc3339_utc(inputs.created_at, debrief_core::time::Fraction::Millis),
        files
            .iter()
            .map(|f| ManifestFile {
                name: f.name.clone(),
                kind: f.kind,
                bytes: f.data.len() as u64,
            })
            .collect(),
    );
    let mut all = Vec::with_capacity(files.len() + 1);
    all.push(ReportFile {
        name: manifest::MANIFEST_NAME.into(),
        kind: FileKind::Other,
        summary: format!(
            "Index of the {} files (Debrief opens this zip as a diagnostics report)",
            files.len()
        ),
        data: serde_json::to_vec_pretty(&manifest).unwrap_or_default(),
        redacted: RedactionCounts::default(),
    });
    all.extend(files);
    all
}

/// The preview the user reviews before saving.
pub fn preview(inputs: &ReportInputs, description: &str) -> ProblemReportPreview {
    ProblemReportPreview {
        entries: all_files(inputs, description)
            .into_iter()
            .map(|f| ReportEntry {
                name: f.name,
                bytes: f.data.len() as u64,
                summary: f.summary,
            })
            .collect(),
        // What the dialog shows is what the zip holds: the same redaction.
        steps: redaction::redact_steps(&inputs.redactor, &super::steps(&inputs.breadcrumbs, None)).0,
        system_info: inputs.redactor.text_in_json(&system_info(inputs)).0,
    }
}

/// A zip entry time (zip times are local wall clock without a zone; Debrief writes UTC). Clamped to the
/// format's range (1980..2107).
fn zip_time(t: &Timestamp) -> zip::DateTime {
    let t = t.to_zoned(TimeZone::UTC);
    let year = t.year().clamp(1980, 2107) as u16;
    zip::DateTime::from_date_and_time(
        year,
        t.month() as u8,
        t.day() as u8,
        t.hour() as u8,
        t.minute() as u8,
        t.second() as u8,
    )
    .unwrap_or_default()
}

/// What a written report holds, for the log line and the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Written {
    /// Files in the zip, the manifest included.
    pub files: usize,
    /// Window screenshots among them (only when the user asked for them).
    pub screenshots: usize,
    /// Secrets and personal details removed, over all files.
    pub redacted: u32,
}

/// Writes the report to `dest` (a `.zip` in an existing folder). Returns what it holds.
/// A file of that name is replaced only with `overwrite`, and a failed write leaves it as it is. Entries are written in a fixed order with the report's time, so
/// the same inputs give the same bytes.
pub fn write(notes: &PartNotes, inputs: &ReportInputs, description: &str, dest: &Path, overwrite: bool) -> anyhow::Result<Written> {
    let dest = crate::snapshots::checked_destination(dest).map_err(|e| anyhow::anyhow!("{e}"))?;
    debrief_core::overwrite::write_asking(notes, &dest, overwrite, |new| {
        let files = all_files(inputs, description);
        let mut zip = zip::ZipWriter::new(new);
        // The zip crate records the writing platform (DOS on Windows, Unix elsewhere) unless told; fixing it keeps
        // a report byte-identical wherever it is built (the committed sample is checked on every CI platform).
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .last_modified_time(zip_time(&inputs.created_at))
            .system(zip::System::Unix)
            .unix_permissions(0o644);
        for f in &files {
            zip.start_file(f.name.as_str(), opts)?;
            zip.write_all(&f.data)?;
        }
        zip.finish()?;
        let mut redacted = RedactionCounts::default();
        files.iter().for_each(|f| redacted.add(&f.redacted));
        Ok(Written {
            files: files.len(),
            screenshots: files.iter().filter(|f| f.kind == FileKind::Snapshot).count(),
            redacted: redacted.total(),
        })
    })
}

fn inputs(app: &App, include_screenshots: bool) -> ReportInputs {
    let plugins = app
        .state::<crate::windows::Windows>()
        .all()
        .into_iter()
        .next()
        .map(|w| {
            w.host
                .registry
                .plugins()
                .into_iter()
                .map(|p| PluginLine {
                    id: p.id,
                    version: p.version,
                    status: serde_json::to_value(p.status)
                        .ok()
                        .and_then(|v| v.as_str().map(String::from))
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default();
    let life = app.state::<crate::lifecycle::Lifecycle>();
    ReportInputs {
        log_dir: crate::app_dirs::log(app).ok(),
        config_dir: crate::snapshots::config_dir(app),
        data_dir: crate::app_dirs::data(app).ok(),
        snapshots: crate::snapshots::store(app).ok(),
        plugins,
        breadcrumbs: super::breadcrumbs(None, REPORT_BREADCRUMBS),
        safe_mode: life.safe_mode,
        live_children: debrief_ipc::child_log::statuses(),
        previous_crash: Some(life.previous_crash),
        created_at: Timestamp::now(),
        system_override: None,
        include_screenshots,
        redactor: redaction::machine_redactor(),
    }
}

/// What a problem report would contain, for the user to review.
pub async fn problem_report_preview(
    app: App,
    description: Option<String>,
    include_screenshots: Option<bool>,
) -> CmdResult<ProblemReportPreview> {
    let inputs = inputs(&app, include_screenshots.unwrap_or(false));
    crate::error::lift(
        crate::runtime::spawn_blocking(move || preview(&inputs, description.as_deref().unwrap_or("")))
            .await
            .map_err(err),
    )
}

/// Writes the problem report to `path` (chosen in the save dialog) as a background export job and returns
/// the job at once ("Show in folder" when the zip is there). Refuses to replace a file unless `overwrite`.
pub async fn save_problem_report(
    app: App,
    grants: crate::paths::WindowGrants,
    path: String,
    description: Option<String>,
    overwrite: Option<bool>,
    include_screenshots: Option<bool>,
) -> CmdResult<u64> {
    let target = grants.write(&path, &["zip"])?.path().to_path_buf();
    let overwrite = overwrite.unwrap_or(false);
    debrief_core::overwrite::check_overwrite(Path::new(&path), overwrite)?;
    // What the report shows is gathered now (the steps up to the click), the zip is written in the job.
    let inputs = inputs(&app, include_screenshots.unwrap_or(false));
    let h = app.clone();
    let spec = crate::jobs::export_spec("Save problem report", None, &target);
    let file = target.clone();
    crate::jobs::start_file(&app, spec, &target, move |_| {
        let written = write(h.state(), &inputs, description.as_deref().unwrap_or(""), &file, overwrite).map_err(err)?;
        log::info!(
            Files = written.files as u64,
            Screenshots = written.screenshots as u64,
            Redacted = u64::from(written.redacted);
            "Problem report saved"
        );
        Ok(format!("{} files zipped.", written.files))
    })
}

/// File name of the project Help ▸ Show activity log opens (rewritten each time).
pub const ACTIVITY_PROJECT: &str = "activity-log.debriefproj";

/// A project over Debrief's own log files whose saved query keeps only the activity entries
/// (`SourceContext = Debrief.Activity`): the UI restores it like any project, so the new window opens filtered.
pub fn activity_project(logs: &[PathBuf]) -> debrief_core::project::ProjectFile {
    let activity = json!({ "field": "SourceContext", "op": "eq", "value": super::SOURCE_CONTEXT });
    debrief_core::project::ProjectFile {
        version: debrief_core::project::PROJECT_VERSION,
        name: "Debrief activity log".into(),
        sources: logs.iter().map(|p| p.to_string_lossy().into_owned()).collect(),
        profile: debrief_core::profile::DEFAULT_PROFILE_TOML.into(),
        ui: json!({
            "query": { "query": { "filters": [activity] } },
            // Presets in the saved-queries list of that window: the activity, its errors, everything.
            "savedQueries": [
                { "id": "debrief-activity", "name": "Activity", "query": { "filters": [activity] } },
                { "id": "debrief-activity-errors", "name": "Activity errors", "query": { "filters": [activity], "levels": ["Warning", "Error", "Fatal"] } },
                { "id": "debrief-all", "name": "All of Debrief's log", "query": {} },
            ],
        }),
        ..Default::default()
    }
}

/// Writes the activity project into `data_dir` and returns its path.
pub fn write_activity_project(data_dir: &Path, log_dir: &Path) -> anyhow::Result<PathBuf> {
    let (logs, unread) = log_files(log_dir);
    anyhow::ensure!(!logs.is_empty() || unread.is_empty(), "{}", unread::summary(&unread));
    anyhow::ensure!(!logs.is_empty(), "Debrief has not written a log yet ({})", log_dir.display());
    std::fs::create_dir_all(data_dir)?;
    let path = data_dir.join(ACTIVITY_PROJECT);
    activity_project(&logs).save(&path)?;
    Ok(path)
}

/// Help ▸ Show activity log: opens Debrief's own logs (they are CLEF, so Debrief reads them) in a new window,
/// filtered to the activity entries. Returns the new window's label.
pub async fn open_activity_log(app: App) -> CmdResult<String> {
    let log_dir = crate::app_dirs::log(&app).map_err(err)?;
    let data_dir = crate::app_dirs::data(&app).map_err(err)?;
    let project = write_activity_project(&data_dir, &log_dir).map_err(err)?;
    crate::error::lift(crate::window_manager::open_new(&app, vec![project.to_string_lossy().into_owned()]).map_err(err))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::snapshots::{Environment, ImageFormat, Limits, SnapshotContext};
    use crate::test_support::{part_notes, Now as _};
    use std::collections::BTreeMap;

    pub(crate) fn temp(_tag: &str) -> PathBuf {
        let d = crate::test_support::scratch_dir("report");
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn crumb(op: &str) -> Breadcrumb {
        Breadcrumb {
            time: "2026-10-17T08:00:00Z".into(),
            operation: op.into(),
            trigger: "menu".into(),
            operation_id: None,
            outcome: None,
            error_code: None,
            duration_ms: None,
            view: None,
            window: "main".into(),
            params: BTreeMap::new(),
        }
    }

    pub(crate) fn inputs_in(d: &Path) -> ReportInputs {
        let logs = d.join("logs");
        let config = d.join("config");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(
            logs.join("debrief.log"),
            "{\"@t\":\"2026-10-17T08:00:00Z\",\"@m\":\"started\",\"SourceContext\":\"debrief_app\"}\n{\"@t\":\"2026-10-17T08:00:01Z\",\"@m\":\"User export.csv via menu\",\"SourceContext\":\"Debrief.Activity\",\"Operation\":\"export.csv\",\"Trigger\":\"menu\",\"Window\":\"main\",\"DurationMs\":12}\n",
        )
        .unwrap();
        std::fs::write(
            config.join("settings.json"),
            r#"{"version":1,"sections":{"ai":{"serviceApiKey":"sk-secret","model":"small"},"web":{"token":"t0k"}}}"#,
        )
        .unwrap();
        let store = SnapshotStore::new(logs.join("snapshots"), Some(logs.join("debrief.log")), Limits::default());
        let ctx = SnapshotContext {
            reason: "panel-failed".into(),
            message: "boom".into(),
            breadcrumbs: vec![crumb("file.open")],
            ..Default::default()
        };
        let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1];
        store
            .save(
                ImageFormat::Png,
                &png,
                &ctx,
                &Environment {
                    app_version: "1".into(),
                    os: "x".into(),
                    arch: "y".into(),
                },
            )
            .unwrap();
        ReportInputs {
            log_dir: Some(logs),
            config_dir: Some(config),
            snapshots: Some(store),
            plugins: vec![PluginLine {
                id: "net.decryptology.web".into(),
                version: "1.0.0".into(),
                status: "active".into(),
            }],
            breadcrumbs: vec![crumb("file.open"), crumb("query.change")],
            ..ReportInputs::empty()
        }
    }

    pub(crate) fn zip_text(zip: &mut zip::ZipArchive<std::fs::File>, name: &str) -> String {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut zip.by_name(name).unwrap(), &mut s).unwrap();
        s
    }

    #[test]
    fn report_zip_contents_and_redaction() {
        let d = temp("zip");
        let mut inputs = inputs_in(&d);
        inputs.include_screenshots = true;
        let p = preview(&inputs, "It crashed when I exported");
        let names: Vec<&str> = p.entries.iter().map(|e| e.name.as_str()).collect();
        for want in [
            "manifest.json",
            "description.txt",
            "steps-to-reproduce.txt",
            "breadcrumbs.json",
            "system-info.json",
            "processes.json",
            "session-recovery.json",
            "logs/activity.log",
            "logs/debrief.log",
        ] {
            assert!(names.contains(&want), "{want} missing from {names:?}");
        }
        assert_eq!(names[0], "manifest.json");
        assert!(names.iter().any(|n| n.starts_with("snapshots/") && n.ends_with(".png")));
        assert_eq!(p.steps, vec!["1. Opened files from the menu", "2. Applied query from the menu"]);
        assert_eq!(p.system_info["plugins"][0]["id"], "net.decryptology.web");

        let out = d.join("report.zip");
        let written = write(&part_notes(), &inputs, "It crashed when I exported", &out, true).unwrap();
        let n = written.files;
        assert_eq!(n, p.entries.len());
        assert_eq!(written.screenshots, 1, "the box was ticked");
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
        assert_eq!(zip_text(&mut zip, "description.txt"), "It crashed when I exported");
        let info = zip_text(&mut zip, "system-info.json");
        assert!(
            !info.contains("sk-secret") && !info.contains("t0k") && !info.contains("serviceApiKey"),
            "{info}"
        );
        assert!(info.contains("\"model\": \"small\"") && info.contains("sessionId") && info.contains("commit"));
        let activity = zip_text(&mut zip, "logs/activity.log");
        assert!(activity.contains("User export.csv") && !activity.contains("started"));
        assert!(zip_text(&mut zip, "steps-to-reproduce.txt").starts_with("1. Opened files"));
        let sidecar = zip
            .file_names()
            .filter_map(Result::ok)
            .find(|n| n.starts_with("snapshots/") && n.ends_with(".json"))
            .unwrap()
            .into_owned();
        assert!(zip_text(&mut zip, &sidecar).contains("\"breadcrumbs\""));
        // The manifest lists every other file with its kind and size.
        let m = manifest::parse(zip_text(&mut zip, "manifest.json").as_bytes()).unwrap();
        assert_eq!(m.files.len(), n - 1);
        assert_eq!(m.debrief_version, env!("CARGO_PKG_VERSION"));
        let kind = |name: &str| m.files.iter().find(|f| f.name == name).map(|f| f.kind);
        assert_eq!(kind("logs/activity.log"), Some(FileKind::Activity));
        assert_eq!(kind("logs/debrief.log"), Some(FileKind::Log));
        assert_eq!(kind(&sidecar), Some(FileKind::SnapshotDetails));
        assert_eq!(
            m.files.iter().find(|f| f.name == "description.txt").unwrap().bytes,
            "It crashed when I exported".len() as u64
        );
        // Not a zip, or a missing folder: refused and nothing written.
        assert!(write(&part_notes(), &inputs, "", &d.join("report.txt"), true).is_err());
        assert!(write(&part_notes(), &inputs, "", &d.join("missing/r.zip"), true).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Fixed machine facts, so the table does not depend on who runs the test.
    fn alex() -> paddock_diag::Redactor {
        redaction::redactor_for(&["alex".into()], &["/Users/alex".into()], &["ALEX-MBP".into()])
    }

    #[test]
    fn screenshots_are_left_out_unless_the_user_asks() {
        let d = temp("shots");
        let mut inputs = inputs_in(&d);
        assert!(!inputs.include_screenshots, "off by default");
        let is_image = |n: &str| n.starts_with("snapshots/") && !n.ends_with(".json");
        let off = preview(&inputs, "");
        assert!(!off.entries.iter().any(|e| is_image(&e.name)), "{:?}", off.entries);
        // The error details (no pixels) stay.
        assert!(off
            .entries
            .iter()
            .any(|e| e.name.starts_with("snapshots/") && e.name.ends_with(".json")));
        inputs.include_screenshots = true;
        let on = preview(&inputs, "");
        assert!(on.entries.iter().any(|e| is_image(&e.name)));
        let out = d.join("r.zip");
        inputs.include_screenshots = false;
        std::fs::write(&out, "the report of last week").unwrap();
        let older = crate::test_support::Older::of(&out);
        write(&part_notes(), &inputs, "", &out, true).unwrap();
        older.assert_whole();
        let zip = zip::ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
        assert!(!zip.file_names().filter_map(Result::ok).any(|n| is_image(&n)));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Hostile table: what must never reach the zip, in Debrief's own log and in a child's log.
    const HOSTILE: &[(&str, &str)] = &[
        ("/Users/alex/Documents/incident-2026/app.evtx", "alex"),
        ("C:\\Users\\bob\\AppData\\Local\\x.log", "bob"),
        ("/home/carol/logs/a.log", "carol"),
        ("opened by alex on ALEX-MBP", "ALEX-MBP"),
        ("peer 203.0.113.77:8443", "203.0.113.77"),
        ("peer 2001:db8:85a3::8a2e:370:7334", "8a2e:370:7334"),
        ("peer [2001:db8:85a3::8a2e:370:7334]:443", "db8:85a3"),
        ("nic aa:bb:cc:dd:ee:ff", "aa:bb:cc:dd:ee:ff"),
        ("nic AA-BB-CC-DD-EE-01", "AA-BB-CC-DD-EE-01"),
        ("tailnet fd7a:115c:a1e0::1", "fd7a:115c:a1e0"),
        ("carrier-grade 100.64.1.2", "100.64.1.2"),
        ("mail dana.smith@example.org", "dana.smith"),
        ("Authorization: Bearer abcdef0123456789abcdef", "abcdef0123456789abcdef"),
        ("password=hunter2hunter2", "hunter2hunter2"),
        ("https://svc:s3cr3tpw@internal.example/x", "s3cr3tpw"),
        ("card 4111 1111 1111 1111", "4111 1111 1111 1111"),
    ];

    #[test]
    fn logs_and_child_logs_are_redacted_in_the_zip() {
        let d = temp("redact");
        let mut inputs = inputs_in(&d);
        inputs.redactor = alex();
        inputs.snapshots = None;
        let mut log = String::new();
        let mut child = String::new();
        for (i, (text, _)) in HOSTILE.iter().enumerate() {
            // A JSON line (Debrief's own log, in the activity window too) and a plain stderr line.
            log.push_str(&format!(
                "{{\"@t\":\"2026-10-17T08:00:0{}Z\",\"@m\":{},\"SourceContext\":\"Debrief.Activity\",\"Operation\":\"file.open\",\"Path\":{}}}\n",
                i % 10,
                serde_json::to_string(text).unwrap(),
                serde_json::to_string(text).unwrap()
            ));
            child.push_str(&format!("{text}\n"));
        }
        std::fs::write(inputs.log_dir.as_ref().unwrap().join("debrief.log"), log).unwrap();
        let dir = inputs.children_dir().unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("plugin-x.log"), child).unwrap();
        let out = d.join("r.zip");
        write(&part_notes(), &inputs, "", &out, true).unwrap();
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
        for name in ["logs/debrief.log", "logs/activity.log", "logs/children/plugin-x.log"] {
            let text = zip_text(&mut zip, name);
            assert!(!text.is_empty(), "{name} is empty");
            for (_, secret) in HOSTILE {
                assert!(!text.contains(secret), "{name} still has {secret}:\n{text}");
            }
        }
        // The redaction keeps the lines readable and the activity entries recognisable.
        let activity = zip_text(&mut zip, "logs/activity.log");
        assert_eq!(activity.lines().count(), HOSTILE.len(), "{activity}");
        assert!(
            activity.contains("<user>") && activity.contains("<ip>") && activity.contains("<mac>"),
            "{activity}"
        );
        let p = preview(&inputs, "");
        let log_entry = p.entries.iter().find(|e| e.name == "logs/debrief.log").unwrap();
        assert!(log_entry.summary.contains("removed"), "{}", log_entry.summary);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Inputs where every hostile row sits in every place the report takes text from: breadcrumbs (and so the steps), the
    /// settings and plugins of the system information, a child process, and an error snapshot.
    fn hostile_inputs(d: &Path) -> ReportInputs {
        let mut inputs = inputs_in(d);
        inputs.redactor = alex();
        inputs.include_screenshots = true;
        inputs.breadcrumbs = HOSTILE
            .iter()
            .enumerate()
            .map(|(i, (text, _))| {
                let mut b = crumb(&format!("ui.click{i}"));
                b.view = Some((*text).into());
                b.params.insert("Title".into(), (*text).into());
                b.params.insert("Path".into(), (*text).into());
                b
            })
            .collect();
        let texts: Vec<&str> = HOSTILE.iter().map(|h| h.0).collect();
        std::fs::write(
            inputs.config_dir.as_ref().unwrap().join("settings.json"),
            json!({ "version": 1, "sections": { "recent": { "files": texts, "nested": { "deep": [{ "path": texts[0] }] } } } }).to_string(),
        )
        .unwrap();
        inputs.plugins = vec![PluginLine {
            id: texts[0].into(),
            version: "1.0.0".into(),
            status: texts[1].into(),
        }];
        inputs.live_children = vec![ProcessSummary {
            name: "plugin-x".into(),
            kind: debrief_ipc::child_log::ChildKind::Plugin,
            version: Some(texts[2].into()),
            pid: Some(7),
            state: debrief_ipc::child_log::ChildRunState::Running,
            starts: 1,
            restarts: 0,
            last_exit: Some(texts[3].into()),
            last_exit_at: None,
            quarantined: true,
            quarantine_reason: Some(texts[4].into()),
        }];
        let store = inputs.snapshots.take().unwrap();
        for (i, (text, _)) in HOSTILE.iter().enumerate().take(3) {
            let ctx = SnapshotContext {
                reason: "panel-failed".into(),
                message: format!("failed to open {text}"),
                stack: Some(format!("at {text}")),
                view: Some((*text).into()),
                breadcrumbs: vec![{
                    let mut b = crumb("file.open");
                    b.params.insert("Path".into(), (*text).into());
                    b
                }],
                ..Default::default()
            };
            let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, i as u8];
            let env = Environment {
                app_version: "1".into(),
                os: "x".into(),
                arch: "y".into(),
            };
            store.save(ImageFormat::Png, &png, &ctx, &env).unwrap();
        }
        inputs.snapshots = Some(store);
        inputs
    }

    #[test]
    fn every_json_file_the_steps_and_the_sidecar_are_redacted_in_the_zip() {
        let d = temp("redact-json");
        let inputs = hostile_inputs(&d);
        let out = d.join("r.zip");
        write(&part_notes(), &inputs, "", &out, true).unwrap();
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
        let mut names: Vec<String> = ["breadcrumbs.json", "steps-to-reproduce.txt", "system-info.json", "processes.json"]
            .map(String::from)
            .into();
        let sidecars: Vec<String> = zip
            .file_names()
            .filter_map(Result::ok)
            .filter(|n| n.starts_with("snapshots/") && n.ends_with(".json"))
            .map(String::from)
            .collect();
        assert_eq!(sidecars.len(), 4, "{sidecars:?}");
        names.extend(sidecars);
        for name in &names {
            let text = zip_text(&mut zip, name);
            assert!(!text.is_empty(), "{name} is empty");
            if name.ends_with(".json") {
                // Still valid JSON, and the strings are searched unescaped (a path in JSON has doubled backslashes).
                let value: Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name} is not JSON: {e}"));
                let plain = value.to_string().replace("\\\\", "\\");
                for (_, secret) in HOSTILE {
                    assert!(
                        !text.contains(secret) && !plain.contains(secret),
                        "{name} still has {secret}:\n{text}"
                    );
                }
            } else {
                for (_, secret) in HOSTILE {
                    assert!(!text.contains(secret), "{name} still has {secret}:\n{text}");
                }
            }
        }
        // The replacements are in place, so the files stay useful.
        assert!(zip_text(&mut zip, "steps-to-reproduce.txt").contains("<user>"));
        assert!(zip_text(&mut zip, "system-info.json").contains("<ip>"));
        assert!(zip_text(&mut zip, "processes.json").contains("<ip>"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn quoted_and_multi_line_error_text_in_a_sidecar_is_redacted_inside_the_string() {
        // What a panel reports can hold quotes, line breaks and a Windows path with a space: in the pretty-printed sidecar they
        // are escapes (`\"`, `\n`, `\\`), so only the string itself reads right.
        const AWKWARD: &[(&str, &str)] = &[
            ("config {\"password\":\"hunter2hunter2\"} rejected", "hunter2hunter2"),
            ("password=\"hunter2hunter2\"", "hunter2hunter2"),
            (
                "first line\nAuthorization: Bearer abcdef0123456789abcdef\nlast",
                "abcdef0123456789abcdef",
            ),
            ("opened \"C:\\Users\\Dana Lee\\Documents\\a.evtx\" twice", "Dana Lee"),
            ("url \"https://svc:s3cr3tpw@internal.example/x\"", "s3cr3tpw"),
            ("failed to open C:\\Users\\Dana Lee", "Lee"),
            ("cannot open C:\\Users\\Dana Lee because it is locked", "Lee"),
            ("C:\\Users\\Ana de la Cruz Diaz\\Documents\\a.evtx", "Diaz"),
        ];
        let d = temp("sidecar-awkward");
        let mut inputs = inputs_in(&d);
        inputs.redactor = alex();
        let store = inputs.snapshots.take().unwrap();
        let env = Environment {
            app_version: "1".into(),
            os: "x".into(),
            arch: "y".into(),
        };
        for (i, (text, _)) in AWKWARD.iter().enumerate() {
            let ctx = SnapshotContext {
                reason: "panel-failed".into(),
                message: (*text).into(),
                stack: Some(format!("{text}\n  at frame")),
                ..Default::default()
            };
            store
                .save(
                    ImageFormat::Png,
                    &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, i as u8],
                    &ctx,
                    &env,
                )
                .unwrap();
        }
        inputs.snapshots = Some(store);
        let out = d.join("r.zip");
        write(&part_notes(), &inputs, "", &out, true).unwrap();
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
        let sidecars: Vec<String> = zip
            .file_names()
            .filter_map(Result::ok)
            .filter(|n| n.starts_with("snapshots/") && n.ends_with(".json"))
            .map(String::from)
            .collect();
        let mut checked = 0;
        for name in sidecars {
            let v: Value = serde_json::from_str(&zip_text(&mut zip, &name)).unwrap();
            let strings = format!(
                "{} {}",
                v["message"].as_str().unwrap_or_default(),
                v["stack"].as_str().unwrap_or_default()
            );
            for (text, secret) in AWKWARD {
                if v["message"].as_str().is_some_and(|m| m.starts_with(&text[..5.min(text.len())])) {
                    assert!(!strings.contains(secret), "{name} still has {secret}: {strings}");
                    checked += 1;
                }
            }
        }
        assert!(checked >= AWKWARD.len(), "checked {checked}");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_preview_shows_what_the_zip_holds() {
        let d = temp("redact-preview");
        let inputs = hostile_inputs(&d);
        let p = preview(&inputs, "");
        let shown = format!("{:?} {}", p.steps, p.system_info);
        for (_, secret) in HOSTILE {
            assert!(!shown.contains(secret), "the preview still has {secret}: {shown}");
        }
        assert!(p.steps.iter().any(|s| s.contains("<user>")));
        assert!(p
            .entries
            .iter()
            .any(|e| e.name == "steps-to-reproduce.txt" && e.summary.contains("removed")));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn loopback_and_private_network_addresses_stay_in_the_report() {
        let d = temp("local-addresses");
        let mut inputs = inputs_in(&d);
        inputs.redactor = alex();
        inputs.snapshots = None;
        let line = "{\"@t\":\"2026-10-17T08:00:00Z\",\"@m\":\"engine on 127.0.0.1:52731, lan 192.168.1.5, from 203.0.113.9\",\"SourceContext\":\"Debrief.Activity\",\"Operation\":\"file.open\"}\n";
        std::fs::write(inputs.log_dir.as_ref().unwrap().join("debrief.log"), line).unwrap();
        inputs.breadcrumbs = vec![{
            let mut b = crumb("file.open");
            b.params.insert("Path".into(), "10.0.0.7 and 203.0.113.9".into());
            b
        }];
        let out = d.join("r.zip");
        write(&part_notes(), &inputs, "", &out, true).unwrap();
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
        let log = zip_text(&mut zip, "logs/debrief.log");
        assert!(log.contains("127.0.0.1:52731") && log.contains("192.168.1.5"), "{log}");
        assert!(!log.contains("203.0.113.9"), "{log}");
        let crumbs = zip_text(&mut zip, "breadcrumbs.json");
        assert!(crumbs.contains("10.0.0.7 and <ip>"), "{crumbs}");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn session_recovery_json_is_redacted_too() {
        let d = temp("recovery-redact");
        let mut inputs = inputs_in(&d);
        inputs.redactor = alex();
        inputs.snapshots = None;
        let data = d.join("data");
        let session = data.join("recovered").join("alex");
        std::fs::create_dir_all(&session).unwrap();
        std::fs::write(session.join("last-session.debriefproj"), "{}").unwrap();
        std::fs::write(data.join("recovered").join("manifest.json"), r#"{"version":2,"windows":["alex"]}"#).unwrap();
        inputs.data_dir = Some(data);
        let out = d.join("r.zip");
        write(&part_notes(), &inputs, "", &out, true).unwrap();
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
        let text = zip_text(&mut zip, "session-recovery.json");
        assert!(text.contains("<user>") && !text.contains("alex"), "{text}");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn redacting_a_file_keeps_its_keys_so_two_keys_never_merge() {
        let (out, _) = redaction::redacted_json(&alex(), &json!({ "/Users/alex/a": "x", "/Users/alex/b": "y" }));
        let v: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v.as_object().map(|m| m.len()), Some(2), "{v}");
    }

    #[test]
    fn a_log_line_that_is_cut_or_not_json_is_still_redacted() {
        let (out, counts) = redaction::redact_log(
            &alex(),
            b"tail of a cut line /Users/alex/x token=abcd1234efgh\n\n{\"@m\":\"ok\",\"Ip\":\"203.0.113.5\"}",
        );
        let text = String::from_utf8(out).unwrap();
        assert!(
            !text.contains("alex") && !text.contains("abcd1234efgh") && !text.contains("203.0.113.5"),
            "{text}"
        );
        assert_eq!(
            text.lines().count(),
            3,
            "blank lines and the missing final newline are kept: {text:?}"
        );
        assert!(!text.ends_with('\n'));
        assert!(counts.total() >= 3);
    }

    #[test]
    fn child_logs_and_processes_are_in_the_report_and_capped() {
        use debrief_ipc::child_log::{ChildEvent, ChildKind, ChildLog, ChildLogSpec, Exit};
        let d = temp("children");
        let mut inputs = inputs_in(&d);
        inputs.snapshots = None;
        let dir = inputs.children_dir().unwrap();
        let worker = ChildLog::open(Some(&dir), &ChildLogSpec::new("store-worker", ChildKind::StoreWorker));
        worker.record(&ChildEvent::Start { pid: 10 });
        worker.record(&ChildEvent::Exit {
            pid: Some(10),
            exit: Exit::Code(3),
        });
        worker.record(&ChildEvent::Start { pid: 11 });
        // A big log of another child: only its tail goes in.
        let noisy = ChildLog::open(Some(&dir), &ChildLogSpec::new("plugin-noisy", ChildKind::Plugin));
        noisy.record(&ChildEvent::Start { pid: 12 });
        for i in 0..2000 {
            noisy.record(&ChildEvent::Output(format!("{i} {}", "y".repeat(300))));
        }
        // And a previous session's file.
        std::fs::write(dir.join("store-worker.1.log"), "{\"Event\":\"start\",\"Pid\":1}\n").unwrap();
        std::fs::write(dir.join("../children/not-a-log.txt"), "x").unwrap();
        // The worker runs now: its live state wins over its file.
        inputs.live_children = vec![worker.status()];
        let p = preview(&inputs, "");
        let entry = |n: &str| p.entries.iter().find(|e| e.name == n).cloned();
        let w = entry("logs/children/store-worker.log").unwrap();
        assert_eq!(w.summary, "Store worker: 2 runs, 1 restart, last exit code 3, running");
        let noisy_entry = entry("logs/children/plugin-noisy.log").unwrap();
        assert!(noisy_entry.bytes <= children::CHILD_LOG_TAIL, "{}", noisy_entry.bytes);
        assert!(entry("logs/children/store-worker.1.log")
            .unwrap()
            .summary
            .contains("previous session"));
        assert!(entry("logs/children/not-a-log.txt").is_none());
        let total: u64 = p
            .entries
            .iter()
            .filter(|e| e.name.starts_with("logs/children/"))
            .map(|e| e.bytes)
            .sum();
        assert!(total <= children::CHILD_LOGS_TOTAL);
        let processes = entry("processes.json").unwrap();
        assert_eq!(processes.summary, "2 child processes, 1 restart, 0 quarantined");

        let out = d.join("r.zip");
        write(&part_notes(), &inputs, "", &out, true).unwrap();
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
        let procs: Vec<ProcessSummary> = serde_json::from_str(&zip_text(&mut zip, "processes.json")).unwrap();
        let w = procs.iter().find(|p| p.name == "store-worker").unwrap();
        assert_eq!(
            (w.state, w.restarts, w.pid),
            (debrief_ipc::child_log::ChildRunState::Running, 1, Some(11))
        );
        // The noisy plugin is not running live: its file ends on a start, so its state is unknown.
        let n = procs.iter().find(|p| p.name == "plugin-noisy").unwrap();
        assert_eq!(n.state, debrief_ipc::child_log::ChildRunState::Unknown);
        // Its tail starts at a whole line.
        let tail = zip_text(&mut zip, "logs/children/plugin-noisy.log");
        assert!(tail.lines().all(|l| serde_json::from_str::<Value>(l).is_ok()));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn corrupt_settings_are_listed_not_fatal() {
        let d = temp("corrupt");
        let mut inputs = inputs_in(&d);
        inputs.snapshots = None;
        let config = inputs.config_dir.clone().unwrap();
        std::fs::write(config.join("settings.json"), "{ not json").unwrap();
        std::fs::write(config.join("plugins.json"), vec![b' '; (MAX_CONFIG_FILE + 1) as usize]).unwrap();
        let info = system_info(&inputs);
        let bad = unreadable_settings(&info);
        assert_eq!(bad.len(), 2, "{bad:?}");
        assert!(bad[0].starts_with("settings.json is not valid JSON"));
        assert!(bad[1].starts_with("plugins.json is larger than"));
        assert!(info["configuration"]["settings"].is_null());
        let out = d.join("r.zip");
        assert!(write(&part_notes(), &inputs, "", &out, true).is_ok());
        let p = preview(&inputs, "");
        assert!(p
            .entries
            .iter()
            .any(|e| e.name == "system-info.json" && e.summary.contains("2 unreadable")));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn breadcrumbs_are_rebuilt_from_the_activity_log() {
        let lines = b"{\"@t\":\"2026-10-14T09:00:00Z\",\"SourceContext\":\"Debrief.Activity\",\"Operation\":\"file.open\",\"Trigger\":\"menu\",\"Window\":\"main\",\"DurationMs\":5,\"Files\":3}\n\
            {\"@t\":\"2026-10-14T09:00:01Z\",\"SourceContext\":\"debrief_app\",\"Operation\":\"x\"}\n\
            not json\n\
            {\"@t\":\"2026-10-14T09:00:02Z\",\"SourceContext\":\"Debrief.Activity\",\"Operation\":\"query.change\",\"Trigger\":\"keyboard\"}\n";
        let b = breadcrumbs_from_log(lines, 10);
        assert_eq!(b.len(), 2);
        assert_eq!((b[0].operation.as_str(), b[0].duration_ms), ("file.open", Some(5)));
        assert_eq!(b[0].params.get("Files").map(String::as_str), Some("3"));
        assert_eq!(breadcrumbs_from_log(lines, 1)[0].operation, "query.change");
    }

    #[test]
    fn descriptions_are_capped_and_empty_ones_noted() {
        let long = "é".repeat(MAX_DESCRIPTION);
        let capped = cap_description(&long);
        assert!(capped.len() <= MAX_DESCRIPTION + '…'.len_utf8() && capped.ends_with('…'));
        assert_eq!(cap_description("short"), "short");
        let d = temp("desc");
        let mut inputs = inputs_in(&d);
        inputs.snapshots = None;
        inputs.log_dir = None;
        inputs.config_dir = None;
        let p = preview(&inputs, "   ");
        let desc = p.entries.iter().find(|e| e.name == "description.txt").unwrap();
        assert_eq!(desc.summary, "No description");
        assert_eq!(desc.bytes, 0);
        assert!(p.system_info["configuration"].is_null());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn zip_times_are_clamped_to_the_format() {
        let at = |s: &str| Timestamp::from_millisecond(debrief_core::strptime::parse_rfc3339_ms(s).unwrap()).unwrap();
        let t = at("1970-01-01T00:00:00Z");
        assert_eq!(zip_time(&t).year(), 1980);
        let t = at("2026-10-14T09:30:15Z");
        let z = zip_time(&t);
        assert_eq!(
            (z.year(), z.month(), z.day(), z.hour(), z.minute(), z.second()),
            (2026, 10, 14, 9, 30, 14)
        );
    }

    #[test]
    fn the_log_window_is_bounded_to_the_newest_two_files() {
        let d = temp("window");
        let line = format!("{{\"@m\":\"{}\"}}\n", "x".repeat(1000));
        let big = line.repeat((LOG_WINDOW as usize / line.len()) + 100);
        std::fs::write(d.join("debrief_old.log"), "old\n").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(d.join("debrief.2000-01-02.log"), "newer\n").unwrap();
        let today = crate::logging::active_log_file(&d);
        let today_name = today.file_name().unwrap().to_string_lossy().into_owned();
        std::fs::write(&today, &big).unwrap();
        std::fs::write(d.join("other.log"), "x").unwrap();
        let (files, unread) = log_files(&d);
        assert_eq!((files.len(), unread.len()), (3, 0));
        assert!(files[0] == today && files[1].ends_with("debrief.2000-01-02.log"), "{files:?}");
        let w = log_window(&d).0;
        let total: usize = w.iter().map(|(_, b)| b.len()).sum();
        assert!(total as u64 <= LOG_WINDOW, "{total}");
        assert_eq!(w[0].0, today_name);
        // A small current file leaves room for the newest older one, never the oldest.
        std::fs::write(&today, "now\n").unwrap();
        let names: Vec<String> = log_window(&d).0.into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, [today_name.as_str(), "debrief.2000-01-02.log"]);
        assert_eq!(log_files(&d.join("missing")), (vec![], vec![]), "no log was written yet");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// What the report says about logs that can't be read: the entry's text and its file in the zip.
    fn not_readable(inputs: &ReportInputs) -> (String, String) {
        let file = report_files(inputs, "")
            .into_iter()
            .find(|f| f.name == "logs/not-readable.json")
            .expect("the report says what can't be read");
        (file.summary, String::from_utf8(file.data).unwrap())
    }

    #[test]
    fn a_log_folder_that_cannot_be_listed_is_named_with_its_reason() {
        let d = temp("unlisted");
        let mut inputs = inputs_in(&d);
        inputs.snapshots = None;
        // Files where the folders should be: the system refuses to list them, for every user.
        for (own, children, named) in [(true, false, "the log folder"), (false, true, "the folder of the child logs")] {
            let logs = d.join(format!("logs-{own}"));
            if own {
                std::fs::write(&logs, "x").unwrap();
            } else {
                std::fs::create_dir_all(&logs).unwrap();
            }
            if children {
                std::fs::write(children_dir(&logs), "x").unwrap();
            }
            inputs.log_dir = Some(logs.clone());
            let (summary, data) = not_readable(&inputs);
            assert!(
                summary.contains(named) && data.contains(named) && data.contains("\"reason\""),
                "{summary}: {data}"
            );
            assert!(unread_logs(&inputs).iter().any(|u| u.file == named && !u.reason.is_empty()));
            if own {
                let said = write_activity_project(&d.join("data"), &logs).unwrap_err().to_string();
                assert!(said.contains(named) && !said.contains("not written"), "{said}");
                let activity = report_files(&inputs, "")
                    .into_iter()
                    .find(|f| f.name == "logs/activity.log")
                    .unwrap();
                assert!(activity.summary.starts_with("Not known"), "{}", activity.summary);
            }
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_log_without_the_right_to_read_is_named_with_its_reason() {
        use std::os::unix::fs::PermissionsExt;
        let d = temp("unread");
        let mut inputs = inputs_in(&d);
        inputs.snapshots = None;
        let logs = inputs.log_dir.clone().unwrap();
        let kids = children_dir(&logs);
        std::fs::create_dir_all(&kids).unwrap();
        let (own, kid) = (logs.join("debrief.log"), kids.join("plugin-x.log"));
        std::fs::write(&kid, "{}\n").unwrap();
        for p in [&own, &kid] {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        if std::fs::File::open(&own).is_ok() {
            paddock_testkit::not_measured!("this user reads every file", "run the test as a user who is not root");
        }
        let (summary, data) = not_readable(&inputs);
        for name in ["debrief.log", "plugin-x.log"] {
            assert!(summary.contains(name) && data.contains(name), "{summary}: {data}");
        }
        assert!(summary.contains("ermission denied"), "{summary}");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_activity_project_opens_the_logs_filtered() {
        let d = temp("project");
        let logs = d.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        assert!(write_activity_project(&d.join("data"), &logs).is_err(), "no log yet");
        std::fs::write(logs.join("debrief.log"), "{}\n").unwrap();
        let path = write_activity_project(&d.join("data"), &logs).unwrap();
        let p = debrief_core::project::ProjectFile::load(&path).unwrap();
        assert_eq!(p.sources.len(), 1);
        assert!(p.sources[0].ends_with("debrief.log"));
        assert_eq!(p.ui["query"]["query"]["filters"][0]["value"], "Debrief.Activity");
        assert_eq!(p.ui["query"]["query"]["filters"][0]["field"], "SourceContext");
        assert_eq!(p.ui["savedQueries"][0]["name"], "Activity");
        assert!(debrief_core::profile::Profile::from_toml(&p.profile).is_ok());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn secrets_are_removed_at_any_depth() {
        let v = json!({"a": {"apiKey": "x", "list": [{"password": "p", "ok": 1}]}, "Token": "t", "keep": true});
        assert_eq!(without_secrets(&v), json!({"a": {"list": [{"ok": 1}]}, "keep": true}));
    }

    #[test]
    fn commands_against_a_mock_app() {
        let _g = crate::activity::test_capture();
        // The app first: starting it (and its plugin processes) takes a while, and the breadcrumb ring is shared
        // with tests running at the same time, so the step is logged right before the preview reads it.
        let app = crate::test_support::test_app(None);
        let handle = app.handle().clone();
        log::info!(target: super::super::SOURCE_CONTEXT, SourceContext = super::super::SOURCE_CONTEXT, Operation = "report.test", Trigger = "menu", Window = "main"; "User report.test via menu");
        let p = crate::runtime::block_on(problem_report_preview(handle.clone(), Some("d".into()), None)).unwrap();
        assert!(p.steps.iter().any(|s| s.contains("report.test")), "{:?}", p.steps);
        assert!(!p.system_info["plugins"].as_array().unwrap().is_empty());
        let out_scratch = tempfile::tempdir().unwrap();
        let out = out_scratch.path().join(format!("debrief-report-cmd-{}.zip", std::process::id()));
        let _ = std::fs::remove_file(&out);
        let grants = || crate::paths::WindowGrants::of(&handle, "main");
        let refused = save_problem_report(handle.clone(), grants(), out.to_string_lossy().into(), None, None, None).now();
        assert!(refused.unwrap_err().contains("only writes where you choose"));
        assert!(!out.exists());
        crate::paths::grant(
            &handle,
            "main",
            &out,
            crate::paths::Access::Write,
            crate::paths::GrantSource::Dialog,
        )
        .unwrap();
        let job = save_problem_report(handle.clone(), grants(), out.to_string_lossy().into(), None, None, None)
            .now()
            .unwrap();
        let line = crate::test_support::job_done(&app, job);
        let n: usize = line.split(' ').next().unwrap().parse().unwrap();
        assert!(n >= 5, "{line}");
        let refused = save_problem_report(handle.clone(), grants(), out.to_string_lossy().into(), None, None, None).now();
        assert_eq!(
            refused.unwrap_err(),
            crate::error::file_exists(format!("{} already exists; confirm to replace it", out.display()))
        );
        let again = save_problem_report(handle.clone(), grants(), out.to_string_lossy().into(), None, Some(true), None)
            .now()
            .unwrap();
        crate::test_support::job_done(&app, again);
        let _ = std::fs::remove_file(out);
        // A mock app has no real window to open; the project it would open is checked below.
        let _ = crate::runtime::block_on(open_activity_log(handle));
    }

    #[test]
    fn snapshots_saved_through_the_command_carry_the_windows_breadcrumbs() {
        let _g = crate::activity::test_capture();
        log::info!(target: super::super::SOURCE_CONTEXT, SourceContext = super::super::SOURCE_CONTEXT, Operation = "export.csv", Trigger = "menu", Window = "w-snap-crumbs", Title = "Export CSV"; "User export.csv via menu");
        let app = crate::test_support::test_app(None);
        let png = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1],
        );
        let ctx = SnapshotContext {
            reason: "manual".into(),
            message: "boom".into(),
            manual: true,
            ..Default::default()
        };
        let saved = crate::snapshots::save_snapshot(app.handle(), "w-snap-crumbs", png, "image/png".into(), ctx).unwrap();
        let store = crate::snapshots::store(app.handle()).unwrap();
        let info = store.list().unwrap().into_iter().find(|i| i.id == saved.id).unwrap();
        assert_eq!(info.breadcrumbs.last().unwrap().operation, "export.csv");
        assert_eq!(info.steps, vec!["1. Clicked 'Export CSV' from the menu", "2. Error: boom"]);
        store.delete(&saved.id).unwrap();
    }
}
