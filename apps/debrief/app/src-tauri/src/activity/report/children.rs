//! The child processes' part of a report: the tails of their logs (`<logs>/children/*.log`, bounded each
//! and in total) and the `processes.json` summary (live state for the children this session runs, else
//! what their logs say).

use super::unread::{files_in, Unread};
use crate::snapshots::tail_of;
use debrief_ipc::child_log::{self, ProcessSummary};
use std::path::{Path, PathBuf};

/// Bytes of one child log in a report (its newest part, from a line start).
pub const CHILD_LOG_TAIL: u64 = 256 * 1024;
/// Bytes of all child logs in a report.
pub const CHILD_LOGS_TOTAL: u64 = 2 * 1024 * 1024;
/// Most child log files considered.
pub const MAX_CHILD_FILES: usize = 64;

/// One child log as it goes in the zip.
pub struct ChildFile {
    pub file: String,
    pub data: Vec<u8>,
    pub summary: String,
}

/// The children's logs and their summary.
pub struct Children {
    pub logs: Vec<ChildFile>,
    pub processes: Vec<ProcessSummary>,
    /// The logs that can't be read.
    pub unread: Vec<Unread>,
}

/// `<name>.log` → (name, 0); `<name>.<n>.log` → (name, n): which session a file is (0 = this one).
fn session_of(file: &str) -> Option<(String, u32)> {
    let stem = file.strip_suffix(".log")?;
    match stem.rsplit_once('.') {
        Some((name, n)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => Some((name.to_string(), n.parse().ok()?)),
        _ => Some((stem.to_string(), 0)),
    }
}

/// A log of a child process, by its file name.
struct LogFile {
    path: PathBuf,
    file: String,
    name: String,
    session: u32,
}

/// The child log files in `dir`: this session's first (by name), then older sessions'.
fn files(dir: &Path) -> (Vec<LogFile>, Vec<Unread>) {
    let ours = |file: &str| session_of(file).filter(|(name, _)| child_log::log_name(name) == *name);
    let (found, unread) = files_in(dir, "the folder of the child logs", |file| ours(file).is_some());
    let mut out: Vec<LogFile> = found
        .into_iter()
        .filter_map(|f| {
            let (name, session) = ours(&f.name)?;
            Some(LogFile {
                path: f.path,
                file: f.name,
                name,
                session,
            })
        })
        .collect();
    out.sort_by(|a, b| a.session.cmp(&b.session).then_with(|| a.name.cmp(&b.name)));
    out.truncate(MAX_CHILD_FILES);
    (out, unread)
}

/// Collects the logs in `dir` (none without one) and the processes: `live` (this session's children as
/// supervised now) wins over what a log says.
pub fn collect(dir: Option<&Path>, live: &[ProcessSummary]) -> Children {
    let mut logs = Vec::new();
    let mut processes: Vec<ProcessSummary> = Vec::new();
    let mut left = CHILD_LOGS_TOTAL;
    let (found, mut unread) = dir.map(files).unwrap_or_default();
    for LogFile { path, file, name, session } in found {
        if left == 0 {
            break;
        }
        let data = match tail_of(&path, CHILD_LOG_TAIL.min(left)) {
            Ok(data) => data,
            Err(e) => {
                unread.push(Unread::new(file, &e));
                continue;
            }
        };
        left = left.saturating_sub(data.len() as u64);
        let summary = if session == 0 {
            let p = live
                .iter()
                .find(|p| p.name == name)
                .cloned()
                // The whole session's file (bounded by the child log's cap), not just the tail: the start lines.
                .or_else(|| match tail_of(&path, 2 * child_log::MAX_FILE_BYTES) {
                    Ok(all) => child_log::summarize(&name, &String::from_utf8_lossy(&all)),
                    Err(e) => {
                        unread.push(Unread::new(file.clone(), &e));
                        None
                    }
                });
            let text = p
                .as_ref()
                .map(ProcessSummary::describe)
                .unwrap_or_else(|| "Child process log".into());
            processes.extend(p);
            text
        } else {
            format!("{name}: previous session ({session} before this one)")
        };
        logs.push(ChildFile { file, data, summary });
    }
    // Children running now without a log file (no folder yet): their state still counts.
    for p in live {
        if !processes.iter().any(|q| q.name == p.name) {
            processes.push(p.clone());
        }
    }
    processes.sort_by(|a, b| a.name.cmp(&b.name));
    Children { logs, processes, unread }
}

/// "3 child processes, 2 restarts, 1 quarantined".
pub fn processes_summary(processes: &[ProcessSummary]) -> String {
    let restarts: u32 = processes.iter().map(|p| p.restarts).sum();
    let quarantined = processes.iter().filter(|p| p.quarantined).count();
    let n = processes.len();
    format!(
        "{n} child process{}, {restarts} restart{}, {quarantined} quarantined",
        if n == 1 { "" } else { "es" },
        if restarts == 1 { "" } else { "s" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_are_read_from_file_names() {
        assert_eq!(session_of("store-worker.log"), Some(("store-worker".into(), 0)));
        assert_eq!(session_of("store-worker.2.log"), Some(("store-worker".into(), 2)));
        assert_eq!(
            session_of("plugin-host-net.decryptology.web.log"),
            Some(("plugin-host-net.decryptology.web".into(), 0))
        );
        assert_eq!(
            session_of("plugin-host-net.decryptology.web.1.log"),
            Some(("plugin-host-net.decryptology.web".into(), 1))
        );
        assert_eq!(session_of("x.txt"), None);
    }

    #[test]
    fn summaries_count_restarts_and_quarantines() {
        assert_eq!(processes_summary(&[]), "0 child processes, 0 restarts, 0 quarantined");
        let mut p = child_log::summarize("a", "{\"Event\":\"start\",\"ChildKind\":\"plugin\"}\n{\"Event\":\"start\"}\n").unwrap();
        p.quarantined = true;
        assert_eq!(processes_summary(&[p]), "1 child process, 1 restart, 1 quarantined");
        assert!(collect(None, &[]).logs.is_empty());
    }
}
