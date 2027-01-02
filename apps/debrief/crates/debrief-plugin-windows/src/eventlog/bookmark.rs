//! Where each channel was last read, persisted so a restarted follower
//! resumes after the last event it wrote: no gaps.
//!
//! A position is the channel's `EventRecordID`, which only grows. The
//! Windows API takes it as bookmark XML ([`bookmark_xml`]), so the follower
//! needs no opaque handles to persist. The file is versioned. A damaged one
//! is kept beside, and the copy of the save before it is used: a few events
//! may come twice then. One that can't be read or that a newer Debrief wrote
//! stays as it is: the follower starts afresh, and [`BookmarkStore::problem`]
//! says why.

use super::query::{Backfill, Channel};
use paddock_env::{EnvError, Problem, VersionedFile};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Version of the bookmark file this build writes and reads.
pub const VERSION: u32 = 1;
/// Largest bookmark file read (anything bigger is not ours).
const MAX_FILE_BYTES: u64 = 1 << 20;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Positions {
    /// Channel name to the last written `EventRecordID`.
    channels: BTreeMap<String, u64>,
}

/// The last written record per channel, backed by a JSON file.
#[derive(Clone)]
pub struct BookmarkStore {
    /// The one that was read: it doesn't write over what it could not use.
    file: Arc<VersionedFile<Positions>>,
    data: Positions,
    problem: Option<Problem>,
}

impl BookmarkStore {
    /// Loads `path`. Empty when it is missing, and when it can't be used: [`problem`](Self::problem) says so then.
    pub fn load(path: impl Into<PathBuf>) -> BookmarkStore {
        let file = Arc::new(VersionedFile::<Positions>::new(path, VERSION).max_bytes(MAX_FILE_BYTES));
        let loaded = file.load();
        BookmarkStore {
            file,
            data: loaded.value,
            problem: loaded.problem,
        }
    }

    /// Why the positions are not those that the file holds.
    pub fn problem(&self) -> Option<&Problem> {
        self.problem.as_ref()
    }

    /// What the user has to know when the last position could not be read: the events written meanwhile are missing, or come only as far back
    /// as `backfill` reads.
    pub fn note(&self, backfill: Backfill) -> Option<String> {
        let starts = match backfill {
            Backfill::None => "This run starts with new events.",
            _ => "This run starts with the stored events of the time you chose.",
        };
        Some(match self.problem.as_ref()? {
            Problem::Damaged {
                recovered_from_backup: true,
                ..
            } => "The last position was damaged, so the one before it is used. A few events may come twice.".into(),
            Problem::Damaged { reason, .. } | Problem::Unreadable { reason } => {
                format!("The last position can't be read: {reason}. {starts}")
            }
            Problem::Newer { .. } | Problem::MissingMigration { .. } => {
                format!("The last position can't be read: another version of Debrief wrote it. {starts}")
            }
        })
    }

    pub fn path(&self) -> &Path {
        self.file.path()
    }

    /// The last written record of `channel`.
    pub fn get(&self, channel: &Channel) -> Option<u64> {
        self.data.channels.get(channel.as_str()).copied()
    }

    /// Records progress: the last record written for `channel`. (Record ids
    /// only grow, except after a log was cleared, so the latest write wins.)
    pub fn set(&mut self, channel: &Channel, record_id: u64) {
        self.data.channels.insert(channel.as_str().to_string(), record_id);
    }

    /// Forgets `channel` (e.g. after its log was cleared).
    pub fn forget(&mut self, channel: &Channel) {
        self.data.channels.remove(channel.as_str());
    }

    /// Writes the file whole. Refused, with the reason, when it holds something that could not be read.
    pub fn save(&self) -> Result<(), EnvError> {
        self.file.save(&self.data)
    }
}

/// The Event Log bookmark XML for "after record `record_id` of `channel`".
pub fn bookmark_xml(channel: &Channel, record_id: u64) -> String {
    format!(
        "<BookmarkList><Bookmark Channel='{}' RecordId='{record_id}' IsCurrent='true'/></BookmarkList>",
        escape_attr(channel.as_str())
    )
}

fn escape_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\'' => out.push_str("&apos;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let d = debrief_ipc::testing::scratch_dir(&format!("evtbm-{tag}"));
        d
    }

    #[test]
    fn saves_loads_and_keeps_the_latest_position() {
        let dir = temp("round");
        let path = dir.join("nested").join("bookmarks.json");
        let system = Channel::parse("System").unwrap();
        let app = Channel::parse("Application").unwrap();
        let mut s = BookmarkStore::load(&path);
        assert_eq!(s.path(), path);
        assert_eq!(s.get(&system), None);
        s.set(&system, 7);
        s.set(&system, 10);
        s.set(&app, 3);
        assert_eq!(s.get(&system), Some(10));
        s.save().unwrap();
        let back = BookmarkStore::load(&path);
        assert_eq!((back.get(&system), back.get(&app)), (Some(10), Some(3)));
        let mut back = back;
        back.forget(&app);
        assert_eq!(back.get(&app), None);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"version\": 1"), "{text}");
    }

    #[test]
    fn a_damaged_file_gives_the_positions_of_the_save_before_it() {
        let dir = temp("bad");
        let system = Channel::parse("System").unwrap();
        for (n, text) in [
            "not json".to_string(),
            r#"{"version": 1, "channels": {"System": -5}}"#.to_string(),
            format!("{{\"version\": 1, \"pad\": \"{}\"}}", "x".repeat(MAX_FILE_BYTES as usize)),
        ]
        .into_iter()
        .enumerate()
        {
            let path = dir.join(format!("{n}.json"));
            let mut s = BookmarkStore::load(&path);
            for id in [5, 6] {
                s.set(&system, id);
                s.save().unwrap();
            }
            std::fs::write(&path, text).unwrap();
            let back = BookmarkStore::load(&path);
            assert_eq!(back.get(&system), Some(5), "the copy is one save older");
            assert!(matches!(back.problem(), Some(Problem::Damaged { .. })));
        }
    }

    #[test]
    fn what_cannot_be_read_or_is_newer_is_told_and_stays() {
        let dir = temp("stays");
        let system = Channel::parse("System").unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("b.json");
        let newer = r#"{"version": 2, "channels": {"System": 5}}"#;
        std::fs::write(&path, newer).unwrap();
        let mut s = BookmarkStore::load(&path);
        assert_eq!(s.get(&system), None);
        assert!(matches!(s.problem(), Some(Problem::Newer { .. })));
        s.set(&system, 9);
        assert!(s.save().is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), newer);
        // A folder in the place of the file can't be read on any system.
        let path = dir.join("folder.json");
        std::fs::create_dir(&path).unwrap();
        let mut s = BookmarkStore::load(&path);
        assert!(matches!(s.problem(), Some(Problem::Unreadable { .. })));
        // Readable again, and it holds what this run never read.
        std::fs::remove_dir(&path).unwrap();
        let good = r#"{"version": 1, "channels": {"System": 5}}"#;
        std::fs::write(&path, good).unwrap();
        s.set(&system, 9);
        assert!(s.save().is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), good);
        let back = BookmarkStore::load(&path);
        assert_eq!((back.get(&system), back.problem()), (Some(5), None));
    }

    #[test]
    fn bookmark_xml_names_channel_and_record() {
        let c = Channel::parse("Microsoft-Windows-TaskScheduler/Operational").unwrap();
        assert_eq!(
            bookmark_xml(&c, 42),
            "<BookmarkList><Bookmark Channel='Microsoft-Windows-TaskScheduler/Operational' RecordId='42' IsCurrent='true'/></BookmarkList>"
        );
        assert_eq!(escape_attr("a&b<c>'\""), "a&amp;b&lt;c&gt;&apos;&quot;");
    }
}
