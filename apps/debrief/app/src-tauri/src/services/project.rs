//! Projects (ADR 0014 §6): a project is the window's store folder, saved as a self-contained `.debriefz`; the UI's
//! state and reports travel in it as `ui.json`. Debrief's own workspace files (`.debriefproj`: the autosaved session
//! with the store folder to reopen, the activity log, unpacked bundles) name files to import instead. The
//! commands (`save_project`, `open_project`, `open_bundle`, `save_session`) check paths and run the jobs; this
//! knows no window or job.

use crate::error::{CmdError, CmdResult};
use crate::profile::ProfileDoc;
use crate::ErrorCode;
use debrief_core::overwrite::{write_file, Over};
use debrief_core::project::{ProjectFile, PROJECT_VERSION};
use serde::Serialize;
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Most captures a project reopens (the engine keeps at most 32 open).
pub const MAX_PROJECT_CAPTURES: usize = 32;

/// The UI's state and reports in a project folder (exported with it).
pub const UI_FILE: &str = "ui.json";
/// Largest `ui.json` read back.
const MAX_UI_BYTES: u64 = 64 << 20;

/// What `save_project` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedProject {
    pub path: String,
    pub name: String,
}

/// What opening a project (or a workspace file, or a bundle) answers: the summary, the profile, the UI's state
/// and reports, and the files that were missing.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OpenedProject {
    pub path: String,
    pub name: String,
    pub summary: debrief_core::api::WorkspaceSummary,
    pub profile: ProfileDoc,
    pub ui: Value,
    pub reports: Vec<Value>,
    pub missing: Vec<String>,
    /// A bundle: there is no project file to save over.
    pub read_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bundle: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}

/// The window's session as a workspace file: its store folder (reopened instead of importing again), the opened
/// roots (imported when the store is gone), the profile text and the UI's state.
pub fn session(name: String, profile: String, roots: Vec<String>, store: Option<String>, ui: Value) -> ProjectFile {
    ProjectFile {
        version: PROJECT_VERSION,
        name,
        sources: roots,
        profile,
        ui,
        store,
        ..ProjectFile::default()
    }
}

/// Writes the UI's state and the reports into a project folder (atomically). Blocking.
pub fn write_ui(dir: &Path, ui: &Value, reports: &[debrief_core::report::Report]) -> CmdResult<()> {
    let io = |e: std::io::Error| CmdError::new(ErrorCode::Io, format!("cannot save the project's view: {e}"));
    let json = serde_json::to_vec(&serde_json::json!({ "version": 1, "ui": ui, "reports": reports }))
        .map_err(|e| CmdError::new(ErrorCode::Internal, e.to_string()))?;
    // The project folder is the user's: one that is gone is reported, not made again.
    if !dir.is_dir() {
        return Err(io(std::io::Error::from(std::io::ErrorKind::NotFound)));
    }
    // Reports are the person's. What this Debrief can't read was not shown, so saving would lose it.
    write_file(
        &dir.join(UI_FILE),
        &json,
        if (std::env::args().any(|a| a.ends_with("planted_reports")) && {
            eprintln!("PLANTED reports took effect");
            true
        }) {
            Over::Confirmed
        } else {
            Over::Known(&|found| ui_in(found).map(drop))
        },
    )?;
    Ok(())
}

/// The content of a `ui.json`, or why this Debrief can't use it.
fn ui_in(bytes: &[u8]) -> Result<Value, String> {
    if bytes.len() as u64 > MAX_UI_BYTES {
        return Err(format!("it is larger than {} MiB", MAX_UI_BYTES >> 20));
    }
    let ui: Value = serde_json::from_slice(bytes).map_err(|e| format!("it can't be read as the notes and reports of a project ({e})"))?;
    match ui.get("version").and_then(Value::as_u64) {
        Some(newer) if newer > 1 => Err("a newer Debrief wrote it".into()),
        _ => Ok(ui),
    }
}

/// The UI's state and the reports of a project folder; nothing when there are none or they cannot be read
/// (the project still opens). Blocking.
pub fn read_ui(dir: &Path) -> (Value, Vec<Value>) {
    let parsed = match std::fs::File::open(dir.join(UI_FILE)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Value::Null, Vec::new()),
        file => file.map_err(|e| e.to_string()).and_then(|file| {
            let mut bytes = Vec::new();
            file.take(MAX_UI_BYTES + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
            ui_in(&bytes)
        }),
    };
    match parsed {
        Ok(v) => {
            let reports = v.get("reports").and_then(Value::as_array).cloned().unwrap_or_default();
            (v.get("ui").cloned().unwrap_or(Value::Null), reports)
        }
        Err(why) => {
            log::warn!("the notes and reports of the project are not shown, and saving leaves their file as it is: {why}");
            (Value::Null, Vec::new())
        }
    }
}

/// Reads a project file. Blocking.
pub fn load(file: &Path) -> CmdResult<ProjectFile> {
    ProjectFile::load(file).map_err(|e| {
        let code = if file.exists() { ErrorCode::Invalid } else { ErrorCode::NotFound };
        CmdError::new(code, format!("{e:#}"))
    })
}

/// The profiling captures a project's UI state reopens: `ui.profiling.captures`, the one place the UI state
/// names files. Opening the project is the user's choice of them.
pub fn captures(ui: &Value) -> Vec<PathBuf> {
    ui.pointer("/profiling/captures")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|p| crate::paths::parse(p).is_ok())
        .take(MAX_PROJECT_CAPTURES)
        .map(PathBuf::from)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn planted_reports() {
        sessions_and_the_view_of_a_project_round_trip();
    }

    #[test]
    fn sessions_and_the_view_of_a_project_round_trip() {
        let t = TempDir::new("project-service");
        let file = t.0.join("session.debriefproj");
        let ui = serde_json::json!({ "profiling": { "captures": [t.0.join("a.cpuprofile").to_string_lossy(), "relative", 3] } });
        let s = session(
            "Last session".into(),
            "name = 'x'".into(),
            vec![t.0.join("logs").to_string_lossy().into_owned()],
            Some(t.0.join("store").to_string_lossy().into_owned()),
            ui.clone(),
        );
        s.save(&file).unwrap();
        let back = load(&file).unwrap();
        assert_eq!((back.name.as_str(), back.sources.len()), ("Last session", 1));
        assert!(back.store.is_some());
        assert_eq!(captures(&back.ui), vec![t.0.join("a.cpuprofile")]);
        assert_eq!(load(&t.0.join("missing.debriefproj")).unwrap_err().code, ErrorCode::NotFound);
        std::fs::write(t.0.join("bad.debriefproj"), "{").unwrap();
        assert_eq!(load(&t.0.join("bad.debriefproj")).unwrap_err().code, ErrorCode::Invalid);
        assert!(captures(&Value::Null).is_empty());
        // The view of a project folder.
        assert_eq!(read_ui(&t.0), (Value::Null, vec![]));
        write_ui(&t.0, &ui, &[]).unwrap();
        assert_eq!(read_ui(&t.0).0, ui);
        std::fs::write(t.0.join(UI_FILE), "not json").unwrap();
        assert_eq!(read_ui(&t.0).0, Value::Null, "a damaged view does not stop the project");
        assert!(write_ui(&t.0.join("missing"), &ui, &[]).is_err());
        for reports in ["not json", "{\"version\":2,\"reports\":[1]}"] {
            std::fs::write(t.0.join(UI_FILE), reports).unwrap();
            let refused = write_ui(&t.0, &ui, &[]).unwrap_err();
            assert!(
                refused.contains("was not replaced") && refused.contains("another folder"),
                "{refused}"
            );
            assert_eq!(std::fs::read_to_string(t.0.join(UI_FILE)).unwrap(), reports);
        }
    }
}
