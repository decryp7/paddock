//! The report's `session-recovery.json`: whether the previous run closed properly, the running marker it
//! left (pid and start time only) and which windows' sessions a crash restore offers (labels only, never
//! the sessions' paths or queries).

use crate::lifecycle::{os_probe, Look, MarkerFile, SessionStore};
use serde_json::{json, Value};
use std::path::Path;

/// Largest marker file read.
const MAX_MARKER: u64 = 4096;

/// Whether the marker's process runs, as the report says it: `false` only when the OS said it is gone or another process has
/// the pid; `null` when the look could not tell (an unreadable process table or start time).
fn process_alive(look: Look, started_at: Option<u64>) -> Value {
    match look {
        Look::Gone => json!(false),
        Look::Unknown | Look::Started(0) => Value::Null,
        Look::Started(now) => json!(started_at.is_none_or(|then| now.abs_diff(then) <= 1)),
    }
}

fn marker(data: &Path) -> Value {
    let path = data.join("running.marker");
    let file = match std::fs::metadata(&path) {
        Err(_) => MarkerFile::Missing,
        Ok(m) if m.len() > MAX_MARKER => MarkerFile::Unreadable,
        Ok(_) => std::fs::read(&path)
            .map(|b| MarkerFile::parse(&String::from_utf8_lossy(&b)))
            .unwrap_or(MarkerFile::Unreadable),
    };
    match file {
        MarkerFile::Missing => json!({ "state": "missing" }),
        MarkerFile::Unreadable => json!({ "state": "unreadable" }),
        MarkerFile::Found(m) => {
            let alive = process_alive(os_probe(m.pid), m.started_at);
            json!({ "state": "found", "pid": m.pid, "startedAt": m.started_at, "processAlive": alive })
        }
    }
}

/// The recovery information from Debrief's data folder (none without one). `previous_crash` is what this run
/// decided at start, when known.
pub fn session_recovery(data: Option<&Path>, previous_crash: Option<bool>) -> Value {
    let Some(data) = data else {
        return json!({ "previousCrash": previous_crash, "runningMarker": null, "savedSessions": [] });
    };
    let sessions = match SessionStore::new(data.to_path_buf()).numbers() {
        Ok(found) => json!(found),
        Err(unread) => {
            log::warn!("The report cannot say which sessions are saved: {unread}");
            Value::Null
        }
    };
    json!({
        "previousCrash": previous_crash,
        "runningMarker": marker(data),
        "savedSessions": sessions,
    })
}

/// One line for the report's file list.
pub fn summary(v: &Value) -> String {
    let sessions = match v["savedSessions"].as_array().map(Vec::len) {
        Some(1) => "1 saved session".to_string(),
        Some(n) => format!("{n} saved sessions"),
        None => "the saved sessions could not be listed".to_string(),
    };
    let crash = match v["previousCrash"].as_bool() {
        Some(true) => "The previous run did not close properly",
        Some(false) => "The previous run closed properly",
        None => match v["runningMarker"]["state"].as_str() {
            Some("found") if v["runningMarker"]["processAlive"] == json!(false) => "Debrief did not close properly last time",
            Some("found") => "Debrief is running",
            Some("unreadable") => "The running marker is damaged",
            _ => "No crash marker",
        },
    };
    format!("{crash}; {sessions}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_that_could_not_tell_is_reported_as_unknown_not_as_not_running() {
        assert_eq!(process_alive(Look::Gone, Some(5)), json!(false));
        assert_eq!(process_alive(Look::Unknown, Some(5)), Value::Null);
        assert_eq!(process_alive(Look::Started(0), Some(5)), Value::Null, "start 0 is no start time");
        assert_eq!(process_alive(Look::Started(5), Some(5)), json!(true));
        assert_eq!(
            process_alive(Look::Started(9), Some(5)),
            json!(false),
            "another process has the pid"
        );
        assert_eq!(process_alive(Look::Started(9), None), json!(true));
    }

    #[test]
    fn markers_and_sessions_are_reported_without_paths() {
        let d = crate::activity::report::tests::temp("recovery");
        let v = session_recovery(Some(&d), None);
        assert_eq!(v["runningMarker"]["state"], "missing");
        assert_eq!(summary(&v), "No crash marker; 0 saved sessions");
        // A dead process's marker (pid 0 never runs Debrief) and one saved session.
        std::fs::write(d.join("running.marker"), r#"{"version":1,"pid":4000000000,"startedAt":1}"#).unwrap();
        let s = d.join("sessions").join("7");
        std::fs::create_dir_all(&s).unwrap();
        std::fs::write(s.join("last-session.debriefproj"), "{}").unwrap();
        let v = session_recovery(Some(&d), None);
        assert_eq!(
            (v["runningMarker"]["pid"].as_u64(), v["runningMarker"]["processAlive"].as_bool()),
            (Some(4_000_000_000), Some(false))
        );
        assert_eq!(v["savedSessions"], json!([7]));
        assert!(!v.to_string().contains("debriefproj"));
        assert_eq!(summary(&v), "Debrief did not close properly last time; 1 saved session");
        std::fs::write(d.join("running.marker"), "garbage").unwrap();
        assert_eq!(session_recovery(Some(&d), None)["runningMarker"]["state"], "unreadable");
        assert_eq!(
            summary(&session_recovery(Some(&d), Some(true))),
            "The previous run did not close properly; 1 saved session"
        );
        assert_eq!(
            summary(&session_recovery(None, Some(false))),
            "The previous run closed properly; 0 saved sessions"
        );
        // The folder cannot be listed: that is not "none".
        std::fs::remove_dir_all(d.join("sessions")).unwrap();
        std::fs::write(d.join("sessions"), "").unwrap();
        let v = session_recovery(Some(&d), Some(false));
        assert_eq!(v["savedSessions"], Value::Null);
        assert!(summary(&v).ends_with("the saved sessions could not be listed"));
        std::fs::remove_dir_all(d).unwrap();
    }
}
