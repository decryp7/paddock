//! Saved messages: a window's project messages (saved by the app with its project, through
//! [`NotificationCentre::record`](super::NotificationCentre::record)) and the app's (a file in the app's data folder).
//! Versioned; a missing, damaged or newer record is an empty list (with a warning), a damaged message is skipped. The file is
//! never lost by it: [`AppFile`].

use super::centre::Notice;
use paddock_env::{EnvError, VersionedFile};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

/// The record version written now.
pub const VERSION: u32 = 1;
/// The app file is never read past this size (it holds at most about a hundred short messages).
pub const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// Saved messages with their version.
#[cfg_attr(test, derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoticesRecord {
    pub version: u32,
    pub notices: Vec<Notice>,
}

impl NoticesRecord {
    /// The current version's record of `notices`.
    pub fn new(notices: Vec<Notice>) -> NoticesRecord {
        NoticesRecord {
            version: VERSION,
            notices,
        }
    }

    /// The messages of a saved record and why not all of them loaded. Nothing saved (`None` or `null`) is an empty list
    /// without a warning.
    pub fn from_value(value: Option<&Value>) -> (Vec<Notice>, Option<String>) {
        let Some(v) = value.filter(|v| !v.is_null()) else {
            return (Vec::new(), None);
        };
        let damaged = || {
            (
                Vec::new(),
                Some("the saved notifications are damaged and were not loaded".to_string()),
            )
        };
        match v.get("version").and_then(Value::as_u64) {
            Some(n) if n == u64::from(VERSION) => {}
            Some(n) if n > u64::from(VERSION) => {
                return (
                    Vec::new(),
                    Some(format!(
                        "the notifications were saved by a newer version of the app (version {n})"
                    )),
                );
            }
            _ => return damaged(),
        }
        let Some(list) = v.get("notices").and_then(Value::as_array) else {
            return damaged();
        };
        read_each(list)
    }
}

/// The messages in `list`, and how many damaged ones were left out.
fn read_each(list: &[Value]) -> (Vec<Notice>, Option<String>) {
    let notices: Vec<Notice> = list
        .iter()
        // conformance: dropped-error — the ones left out are counted, and the warning says how many
        .filter_map(|n| serde_json::from_value(n.clone()).ok())
        .collect();
    let warning = (notices.len() < list.len()).then(|| {
        format!(
            "{} damaged notifications were skipped",
            list.len() - notices.len()
        )
    });
    (notices, warning)
}

/// What the app file keeps. The version stands beside it, see [`VersionedFile`].
#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    notices: Vec<Value>,
}

/// The file of the app's messages. One value for one path, from the load to the last save: it knows whether the file may
/// be written.
pub struct AppFile(VersionedFile<Saved>);

impl AppFile {
    /// The file at `path` (nothing is read yet).
    pub fn new(path: &Path) -> AppFile {
        AppFile(VersionedFile::new(path, VERSION).max_bytes(MAX_FILE_BYTES))
    }

    /// The saved messages. A file that can't be used gives the last good copy, or none (logged): a damaged or oversized one
    /// is kept beside the new one, a newer or unreadable one stays as it is.
    pub fn load(&self) -> Vec<Notice> {
        let loaded = self.0.load();
        if let Some(problem) = &loaded.problem {
            log::warn!(target: "paddock_health", "Notifications file: {problem}");
        }
        let (notices, warning) = read_each(&loaded.value.notices);
        if let Some(w) = warning {
            log::warn!(target: "paddock_health", "Notifications file: {w}");
        }
        notices
    }

    /// Writes the messages, whole or not at all. Refused, with the reason, for a file that is newer or could not be read.
    pub fn save(&self, notices: &[Notice]) -> paddock_env::Result<()> {
        let notices = notices
            .iter()
            .map(serde_json::to_value)
            .collect::<Result<_, _>>()
            .map_err(|e| EnvError::Serialize(e.to_string()))?;
        self.0.save(&Saved { notices })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::centre::{Centre, NewNotice, NoticeId, NoticeScope, NoticeSeverity};
    use serde_json::json;

    fn notices() -> Vec<Notice> {
        let mut c = Centre::new(10);
        c.post(
            NewNotice::new(
                "update:1.2",
                "update",
                NoticeSeverity::Info,
                "Version 1.2 is available",
                NoticeScope::App,
            ),
            NoticeId(1),
            5,
        );
        c.post(
            NewNotice::new(
                "session:crash",
                "session",
                NoticeSeverity::Warning,
                "The app did not close properly",
                NoticeScope::App,
            ),
            NoticeId(2),
            6,
        );
        c.notices().to_vec()
    }

    #[test]
    fn records_round_trip_and_damage_falls_back_to_empty() {
        let v = serde_json::to_value(NoticesRecord::new(notices())).unwrap();
        assert_eq!(NoticesRecord::from_value(Some(&v)), (notices(), None));
        assert_eq!(NoticesRecord::from_value(None), (vec![], None));
        assert_eq!(
            NoticesRecord::from_value(Some(&Value::Null)),
            (vec![], None)
        );
        for bad in [
            json!(1),
            json!({"version": 1}),
            json!({"notices": []}),
            json!({"version": 0, "notices": []}),
        ] {
            assert!(
                NoticesRecord::from_value(Some(&bad))
                    .1
                    .unwrap()
                    .contains("damaged"),
                "{bad}"
            );
        }
        assert!(
            NoticesRecord::from_value(Some(&json!({"version": 3, "notices": []})))
                .1
                .unwrap()
                .contains("newer")
        );
        let mut partly = v.clone();
        partly["notices"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id": 1}));
        let (list, w) = NoticesRecord::from_value(Some(&partly));
        assert_eq!(
            (list.len(), w.as_deref()),
            (2, Some("1 damaged notifications were skipped"))
        );
        let back: NoticesRecord = serde_json::from_value(v).unwrap();
        assert_eq!(back, NoticesRecord::new(notices()));
    }

    #[test]
    fn the_app_file_round_trips_and_a_file_that_cannot_be_used_is_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("data/notifications.json");
        let load = |path: &Path| AppFile::new(path).load();
        assert!(load(&path).is_empty(), "missing");
        AppFile::new(&path).save(&notices()).unwrap();
        assert_eq!(load(&path), notices());
        let left: Vec<_> = std::fs::read_dir(tmp.path().join("data"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, ["notifications.json"], "no temporary file left");
        let bad = |name: &str, bytes: &[u8]| {
            let path = tmp.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            load(&path)
        };
        assert!(bad("corrupt.json", b"{ not json").is_empty());
        assert!(bad("no-list.json", br#"{"version": 1}"#).is_empty());
        assert!(bad("newer.json", br#"{"version": 99, "notices": []}"#).is_empty());
        assert!(bad("large.json", &vec![b' '; (MAX_FILE_BYTES + 1) as usize]).is_empty());
        assert!(load(tmp.path()).is_empty(), "a folder cannot be read");
        // A name that no system takes: whether the file is there is not known, so its loss is said.
        crate::tests::capture_logs();
        let said = || crate::tests::logged(log::Level::Warn, "The file could not be opened (");
        assert!(load(&tmp.path().join("none.json")).is_empty() && !said());
        assert!(load(&tmp.path().join("no\0name.json")).is_empty() && said());
        // Writing into a file where the folder should be fails cleanly.
        let blocked = path.join("x.json");
        assert!(AppFile::new(&blocked).save(&notices()).is_err());
    }
}
