//! Saved messages: the project's (UI state key `notifications`) and the app's (`notifications.json` in
//! the app data folder). Versioned; a missing, damaged or newer record is an empty list (with a warning),
//! a damaged message is skipped. The file is never lost by it: [`AppFile`].

use super::centre::Notice;
use paddock_env::{EnvError, VersionedFile};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

pub const VERSION: u32 = 1;
/// The app file is never read past this size (it holds at most about a hundred short messages).
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NoticesRecord {
    pub version: u32,
    pub notices: Vec<Notice>,
}

impl NoticesRecord {
    pub fn new(notices: Vec<Notice>) -> NoticesRecord {
        NoticesRecord { version: VERSION, notices }
    }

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
                    Some(format!("the notifications were saved by a newer Debrief (version {n})")),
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
    // conformance: dropped-error — the ones left out are counted, and the warning says how many
    let notices: Vec<Notice> = list.iter().filter_map(|n| serde_json::from_value(n.clone()).ok()).collect();
    let warning = (notices.len() < list.len()).then(|| format!("{} damaged notifications were skipped", list.len() - notices.len()));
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
            log::warn!("Notifications file: {problem}");
        }
        let (notices, warning) = read_each(&loaded.value.notices);
        if let Some(w) = warning {
            log::warn!("Notifications file: {w}");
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
    use crate::notification_centre::centre::{Centre, NewNotice, NoticeId, NoticeScope, NoticeSeverity, NoticeSource};
    use serde_json::json;

    fn notices() -> Vec<Notice> {
        let mut c = Centre::new(10);
        c.post(
            NewNotice::new(
                "update:1.2",
                NoticeSource::Update,
                NoticeSeverity::Info,
                "Debrief 1.2 is available",
                NoticeScope::App,
            ),
            NoticeId(1),
            5,
        );
        c.post(
            NewNotice::new(
                "session:crash",
                NoticeSource::Session,
                NoticeSeverity::Warning,
                "Debrief did not close properly",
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
        for bad in [json!(1), json!({"version": 1}), json!({"notices": []})] {
            assert!(NoticesRecord::from_value(Some(&bad)).1.unwrap().contains("damaged"));
        }
        assert!(NoticesRecord::from_value(Some(&json!({"version": 3, "notices": []})))
            .1
            .unwrap()
            .contains("newer"));
        let mut partly = v.clone();
        partly["notices"].as_array_mut().unwrap().push(json!({"id": 1}));
        let (list, w) = NoticesRecord::from_value(Some(&partly));
        assert_eq!((list.len(), w.as_deref()), (2, Some("1 damaged notifications were skipped")));
    }

    #[test]
    fn the_app_file_round_trips_and_a_file_that_cannot_be_used_is_empty() {
        let tmp = crate::test_support::TempDir::new("notices-file");
        let path = tmp.0.join("data/notifications.json");
        let load = |path: &Path| AppFile::new(path).load();
        assert!(load(&path).is_empty(), "missing");
        AppFile::new(&path).save(&notices()).unwrap();
        assert_eq!(load(&path), notices());
        let bad = |name: &str, text: &str| {
            let path = tmp.0.join(name);
            std::fs::write(&path, text).unwrap();
            load(&path)
        };
        assert!(bad("corrupt.json", "{ not json").is_empty());
        assert!(bad("no-list.json", r#"{"version": 1}"#).is_empty());
        assert!(bad("newer.json", r#"{"version": 99, "notices": []}"#).is_empty());
        // Writing into a file where the folder should be fails cleanly.
        let blocked = path.join("x.json");
        assert!(AppFile::new(&blocked).save(&notices()).is_err());
    }
}
