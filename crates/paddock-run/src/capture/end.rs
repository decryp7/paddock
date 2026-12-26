//! The last line of a run log, which says how the command ended: a contract that others read.

use std::fs::File;
use std::path::Path;

/// The value of the final record's key.
const END_KIND: &str = "run-end";

/// The record's schema version.
const END_VERSION: u64 = 1;

/// The first line of every run log from this version on: it says the log ends with a [`RunEnd`] record, so a reader can tell such a log
/// from one an older tree wrote (which never gets one) at once, instead of waiting for a record that will not come.
pub const LOG_HEADER: &str = "throttle: run-log v1; the last line is the run's end record";

/// Whether the log whose first bytes are `head` was written by a `run` that writes the end record: `None` while the log is empty (it
/// cannot be told yet), `Some(true)` with the header as its first line, `Some(false)` with anything else first.
pub fn writes_end_record(head: &str) -> Option<bool> {
    let first = head.lines().next()?;
    Some(first.trim_end() == LOG_HEADER)
}

/// How much of a log's end [`read_end`] needs: the record is one short line, the last of the file.
pub const END_TAIL_BYTES: u64 = 4096;

/// How a command ended: the final record of its run log (user decision 422). One JSON line, written once, last, so a waiter
/// reads it through [`read_end`] and never matches a line of the output above it.
#[derive(Debug, Clone, PartialEq)]
pub struct RunEnd {
    /// The command's exit code.
    pub exit: i32,
    /// Seconds the command ran (not the time queued).
    pub seconds: f64,
    /// Whether the hang detector ended it.
    pub hung: bool,
    /// The command's class ([`crate::quiet::Class::name`]); `None` in a record written before the measure.
    pub class: Option<String>,
    /// The longest stretch, in seconds, with no output and no CPU change (decision 411); `None` when it was not measured.
    pub quiet_max_secs: Option<f64>,
    /// For how many of the seconds the log's disk held the command; `None` in a record written before the measure.
    pub held_secs: Option<f64>,
}

impl RunEnd {
    /// The record line for the log at `log`: it names that log, so a record copied into another log (a nested run's output) is never
    /// taken for that log's own end.
    pub fn record(&self, log: &Path) -> String {
        serde_json::json!({
            // Both names of the tool: a reader of an older tree looks for the first.
            "throttle": END_KIND,
            "run": END_KIND,
            "v": END_VERSION,
            "exit": self.exit,
            "seconds": self.seconds,
            "state": if self.hung { "hung" } else { "ran" },
            "class": self.class,
            "quiet_max_secs": self.quiet_max_secs,
            "held_secs": self.held_secs,
            "log": log.to_string_lossy(),
        })
        .to_string()
    }
}

/// The end of the run whose log is `log`, read from `tail` (the last [`END_TAIL_BYTES`] of its text, or all of it). Only the last
/// non-empty line counts, and only when it is a version-1 `run-end` record that names this very log; anything else (queue lines, a
/// line that merely looks like an ending, another run's record) is `None`: the run has not ended as far as the log says.
pub fn read_end(tail: &str, log: &Path) -> Option<RunEnd> {
    let last = tail.lines().rev().find(|l| !l.trim().is_empty())?;
    // conformance: dropped-error — a last line that is no record is a line of the command's own output
    let v: serde_json::Value = serde_json::from_str(last.trim()).ok()?;
    if (v["run"] != END_KIND && v["throttle"] != END_KIND)
        || v["v"] != END_VERSION
        || v["log"].as_str() != Some(&log.to_string_lossy())
    {
        return None;
    }
    let state = v["state"].as_str()?;
    Some(RunEnd {
        exit: i32::try_from(v["exit"].as_i64()?).ok()?,
        seconds: v["seconds"].as_f64()?,
        hung: match state {
            "hung" => true,
            "ran" => false,
            _ => return None,
        },
        class: v["class"].as_str().map(String::from),
        quiet_max_secs: v["quiet_max_secs"].as_f64(),
        held_secs: v["held_secs"].as_f64(),
    })
}

/// The end record of the run log at `path`, read from its last [`END_TAIL_BYTES`]; `None` when it holds none.
///
/// # Errors
///
/// When the log cannot be read: whether its run has ended is not known then.
pub fn read_end_of(path: &Path) -> std::io::Result<Option<RunEnd>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(END_TAIL_BYTES)))?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(read_end(&text, path).or_else(|| by_another_name(&text, path)))
}

/// [`read_end`] of a log that was written under another path.
fn by_another_name(text: &str, path: &Path) -> Option<RunEnd> {
    // The record names the log by the path it was written under; the same folder reached by another spelling (a link) is the same log.
    let recorded = text.lines().rev().find(|l| !l.trim().is_empty())?;
    // conformance: dropped-error — a last line that is no record is a line of the command's own output
    let recorded: serde_json::Value = serde_json::from_str(recorded.trim()).ok()?;
    let recorded = Path::new(recorded["log"].as_str()?);
    (recorded.file_name() == path.file_name())
        .then(|| read_end(text, recorded))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::testing::kept;
    use crate::capture::*;
    use crate::mask::Secrets;
    use crate::safe::Safe;
    use std::path::PathBuf;
    use std::time::SystemTime;

    fn log_path() -> PathBuf {
        paddock_testkit::path::abs([
            "srv",
            "runs",
            "agent",
            "20261215T000000.000Z-cargo-test.log",
        ])
    }

    /// The lines a queued run prints that look like an ending (user decision 422): none of them is the record.
    const CHATTER: &str = "throttle: pre-push summary: exit 0, 20.9 s, ran; log /x.log\n\
        throttle: pre-push done rc=0 at 02:26:34Z, ran 21s (held 21s, waited 1515s), releasing\n\
        throttle: pre-push timing queued 1515.3 s, ran 20.9 s\n";

    #[test]
    fn the_class_and_the_quiet_gap_are_read_back_from_the_log_on_disk() {
        let d = tempfile::tempdir().unwrap();
        let log = RunLog::create(
            "r-1",
            d.path(),
            &"A".into(),
            "20261125T072833.123Z",
            &"cargo".into(),
            kept(),
        )
        .unwrap();
        log.write(Stream::Out, b"output\n");
        log.finish(
            &Safe::default(),
            &RunEnd {
                exit: 0,
                seconds: 4.0,
                hung: false,
                class: Some("cargo-test".into()),
                quiet_max_secs: Some(2.5),
                held_secs: None,
            },
        );
        let end = read_end_of(log.path()).unwrap().expect("the record");
        assert_eq!(
            (end.class.as_deref(), end.quiet_max_secs),
            (Some("cargo-test"), Some(2.5))
        );
        // A log with no record (of an older tree, or a run still going) has no end.
        std::fs::write(d.path().join("20261125T072833.123Z-x.log"), "just output\n").unwrap();
        assert_eq!(
            read_end_of(&d.path().join("20261125T072833.123Z-x.log")).unwrap(),
            None
        );
    }

    #[test]
    fn the_final_record_is_read_back_and_only_when_it_is_the_last_line_of_its_own_log() {
        let end = RunEnd {
            exit: 3,
            seconds: 12.5,
            hung: false,
            class: None,
            quiet_max_secs: None,
            held_secs: None,
        };
        let line = end.record(&log_path());
        assert_eq!(
            read_end(&format!("{CHATTER}{line}\n"), &log_path()),
            Some(end.clone())
        );
        // A reader of an older tree looks for the tool's former name, and an older log has only that.
        let mut old: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(old["throttle"], END_KIND);
        assert!(old.as_object_mut().unwrap().remove("run").is_some());
        assert_eq!(read_end(&old.to_string(), &log_path()), Some(end.clone()));
        // Positive control: the same record with the hung state.
        let hung = RunEnd {
            hung: true,
            ..end.clone()
        };
        assert_eq!(read_end(&hung.record(&log_path()), &log_path()), Some(hung));
        // Queue chatter that looks like an ending is never the end.
        assert_eq!(read_end(CHATTER, &log_path()), None);
        // The record above other output is not the last line: the run is still writing.
        assert_eq!(
            read_end(&format!("{line}\nmore output\n"), &log_path()),
            None
        );
        // A record naming another log (a nested run's, copied into this log) is not this log's end.
        let other = paddock_testkit::path::abs(["srv", "runs", "agent", "other.log"]);
        assert_eq!(read_end(&end.record(&other), &log_path()), None);
        // A broken or unknown record is not an end (ER-33).
        for bad in [
            r#"{"throttle":"run-end","v":2,"exit":0,"seconds":1.0,"state":"ran"}"#,
            "{not json",
            "",
        ] {
            assert_eq!(read_end(bad, &log_path()), None, "{bad}");
        }
    }

    #[test]
    fn the_header_tells_a_log_with_end_records_from_an_older_one() {
        assert_eq!(
            writes_end_record(""),
            None,
            "an empty log cannot be told yet"
        );
        assert_eq!(
            writes_end_record(&format!("{LOG_HEADER}\nmore\n")),
            Some(true)
        );
        assert_eq!(writes_end_record("cargo: compiling\n"), Some(false));
        assert_eq!(
            writes_end_record("throttle: pre-push waiting 62s\n"),
            Some(false)
        );
        let dir = tempfile::tempdir().unwrap();
        let log = RunLog::create(
            "r-1",
            dir.path(),
            &"agent".into(),
            "20261215T000000.000Z",
            &"h".into(),
            Keep::Masked(Secrets::default()),
        )
        .unwrap();
        assert_eq!(
            writes_end_record(&std::fs::read_to_string(log.path()).unwrap()),
            Some(true),
            "a new log has the header from its creation"
        );
    }

    #[test]
    fn a_run_log_ends_with_its_record_after_its_own_notes() {
        let dir = tempfile::tempdir().unwrap();
        let log = RunLog::create(
            "r-1",
            dir.path(),
            &"agent".into(),
            "20261215T000000.000Z",
            &"t".into(),
            Keep::Masked(Secrets::default()),
        )
        .unwrap();
        log.write(Stream::Out, b"output\n");
        log.note(&"throttle: agent summary: exit 0, 1.0 s, ran".into());
        let end = RunEnd {
            exit: 0,
            seconds: 1.0,
            hung: false,
            class: None,
            quiet_max_secs: None,
            held_secs: None,
        };
        assert_eq!(
            read_end(&std::fs::read_to_string(log.path()).unwrap(), log.path()),
            None,
            "not ended yet"
        );
        log.finish(&Safe::default(), &end);
        assert_eq!(
            read_end(&std::fs::read_to_string(log.path()).unwrap(), log.path()),
            Some(end)
        );
    }

    /// A folder of somebody else that only ends like a run's record stays, with everything in it.
    #[test]
    fn a_folder_of_another_name_is_never_taken_for_a_record() {
        let d = tempfile::tempdir().unwrap();
        let ours = d.path().join("agent/20261125T072821.000Z-sh.record");
        let theirs = d.path().join("agent/notes.record");
        for folder in [&ours, &theirs] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("a.txt"), "x").unwrap();
        }
        let cleaned = clean(d.path(), SystemTime::now());
        assert!(cleaned.failed.is_empty(), "{:?}", cleaned.failed);
        assert!(!ours.try_exists().unwrap() && theirs.join("a.txt").try_exists().unwrap());
    }
}
