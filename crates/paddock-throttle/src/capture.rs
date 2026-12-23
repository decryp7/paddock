//! The run log of `throttle run`: the command's stdout and stderr, as they arrive, in `<runs>/<agent>/<start>-<short-name>.log`
//! (ADR 0090's captured tool output, its minimal part). `<runs>` is `<dev-targets>/runs` (docs/dev-setup.md, "Where things live").
//!
//! A shared cache (ER-51): **owner** throttle (only it writes or removes these files, and only names of its own shape:
//! `<8 digits>T<6 digits>.<3 digits>Z-<name>.log`); **size limit** [`MAX_LOG_BYTES`] per log and [`KEEP_PER_AGENT`] logs per agent;
//! **eviction** at the start of every run: the agent's own logs beyond the newest [`KEEP_PER_AGENT`], and any agent's logs older than
//! [`MAX_AGE`].

use std::fs::File;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

/// The newest logs kept per agent folder (the one being written is one of them).
pub const KEEP_PER_AGENT: usize = 20;
/// Logs of any agent older than this are removed.
pub const MAX_AGE: Duration = Duration::from_secs(14 * 86_400);
/// The most bytes one log keeps; the rest of the output still reaches the terminal, and the log says where it was cut.
pub const MAX_LOG_BYTES: u64 = 128 * 1024 * 1024;
/// The most entries one eviction looks at (a folder filled by something else cannot keep a run busy).
const MAX_SCAN: usize = 4096;
/// The variable that names a file for the run's end record (the caller owns the file): a caller that must know how a run ended
/// reads it through [`read_end_of`], never a line of the log text (ER-42).
pub const END_FILE_VAR: &str = "THROTTLE_END_FILE";
/// The environment variable that names the dev-targets folder (docs/dev-setup.md).
pub const DEV_TARGETS_ENV: &str = "PADDOCK_DEV_TARGETS";

/// The dev-targets folder by the rule of `tools/paddock-dev/src/places.rs` (`dev_targets_of`, the canonical one; docs/known-copies.toml
/// `dev-places`): the named folder, else the parent of the worktree root; it must be absolute, below the root and without `..`.
/// `None` when neither gives such a folder.
pub fn dev_targets_of(set: Option<&str>, worktree_root: Option<&str>) -> Option<PathBuf> {
    let set = set.map(str::trim).filter(|v| !v.is_empty());
    let path = match (set, worktree_root.map(str::trim).filter(|v| !v.is_empty())) {
        (Some(v), _) => PathBuf::from(v.trim_end_matches('/')),
        (None, Some(root)) => Path::new(root.trim_end_matches('/'))
            .parent()
            .filter(|p| p.parent().is_some())?
            .to_path_buf(),
        (None, None) => return None,
    };
    let ok = path.is_absolute()
        && path.parent().is_some()
        && !path.components().any(|c| matches!(c, Component::ParentDir));
    ok.then_some(path)
}

/// A file or folder name made of `[A-Za-z0-9._-]` only (anything else becomes `-`), at most `max` characters, never empty or a dot name.
pub fn clean_name(s: &str, max: usize) -> String {
    let t: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .take(max)
        .collect();
    let t = t.trim_matches(|c| c == '-' || c == '.').to_string();
    if t.is_empty() { "run".into() } else { t }
}

/// The short name of a command: the program's file name without its extension, and its first argument when that is a word
/// (`cargo-test`, `npm-run`, `sh`).
pub fn short_name(command: &[String]) -> String {
    let prog = command
        .first()
        .map(|p| {
            Path::new(p)
                .file_stem()
                .map_or_else(|| p.clone(), |s| s.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    let sub = command.get(1).filter(|a| {
        !a.starts_with('-')
            && a.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    });
    clean_name(&sub.map_or(prog.clone(), |s| format!("{prog}-{s}")), 40)
}

/// Whether `name` has the shape of a run log throttle wrote (`20261125T072833.123Z-<name>.log`, maybe with `-<n>` before `.log`).
pub fn is_run_log(name: &str) -> bool {
    let b = name.as_bytes();
    name.len() > 25
        && name.ends_with(".log")
        && b[..8].iter().all(u8::is_ascii_digit)
        && b[8] == b'T'
        && b[9..15].iter().all(u8::is_ascii_digit)
        && b[15] == b'.'
        && b[16..19].iter().all(u8::is_ascii_digit)
        && b[19] == b'Z'
        && b[20] == b'-'
}

/// What one eviction removed and what it could not.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Pruned {
    /// The files removed.
    pub removed: Vec<PathBuf>,
    /// The files that could not be removed, with the reason.
    pub failed: Vec<(PathBuf, String)>,
}

fn run_logs(dir: &Path) -> Vec<(String, PathBuf)> {
    std::fs::read_dir(dir)
        .map(|r| {
            r.filter_map(Result::ok)
                .take(MAX_SCAN)
                .filter_map(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    (is_run_log(&n) && e.file_type().is_ok_and(|t| t.is_file()))
                        .then(|| (n, e.path()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Removes `agent`'s run logs beyond the newest `keep` (by the time in their names) and every agent's run logs last written before
/// `now - max_age`. Only files of a run log's shape are touched; `keep` counts the one about to be written, so `keep - 1` stay.
pub fn prune(runs: &Path, agent: &str, keep: usize, max_age: Duration, now: SystemTime) -> Pruned {
    let mut out = Pruned::default();
    let gone = |p: PathBuf, out: &mut Pruned| match std::fs::remove_file(&p) {
        Ok(()) => out.removed.push(p),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => out.failed.push((p, e.to_string())),
    };
    let mut mine = run_logs(&runs.join(agent));
    mine.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, p) in mine.into_iter().skip(keep.saturating_sub(1)) {
        gone(p, &mut out);
    }
    let Some(cutoff) = now.checked_sub(max_age) else {
        return out;
    };
    let agents = std::fs::read_dir(runs)
        .map(|r| {
            r.filter_map(Result::ok)
                .take(MAX_SCAN)
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_else(|_| Vec::new());
    for dir in agents {
        for (_, p) in run_logs(&dir) {
            if std::fs::metadata(&p)
                .and_then(|m| m.modified())
                .is_ok_and(|t| t < cutoff)
            {
                gone(p, &mut out);
            }
        }
    }
    out
}

/// The `throttle` key and value of the final record.
const END_KIND: &str = "run-end";
/// The record's schema version.
const END_VERSION: u64 = 1;
/// The first line of every run log from this version on: it says the log ends with a [`RunEnd`] record, so a reader can tell such a log
/// from one an older throttle wrote (which never gets one) at once, instead of waiting for a record that will not come.
pub const LOG_HEADER: &str = "throttle: run-log v1; the last line is the run's end record";

/// What stands before the run's id in a log's second line.
const RUN_LINE: &str = "throttle: run ";

/// The run ([`crate::programs::RUN_ID_VAR`]) a log belongs to, from its first bytes. `None` for a log without the line (an older one).
pub fn run_of(head: &str) -> Option<&str> {
    let mut lines = head.lines();
    lines.next().filter(|l| *l == LOG_HEADER)?;
    lines.next()?.strip_prefix(RUN_LINE)
}

/// One run log, as [`logs_of`] finds it.
#[derive(Debug, PartialEq)]
pub struct Found {
    /// The folder it is in: who started the command.
    pub agent: String,
    /// The log.
    pub path: PathBuf,
    /// When it was opened, as its name says ([`crate::timefmt::stamp_text`]).
    pub stamp: String,
    /// How it ended; `None` when no end is written (it still runs, or was killed).
    pub end: Option<RunEnd>,
}

/// The logs under `runs` that belong to the run `id` and were opened from `from` to `to` (stamps), by time. `Err` when the folder cannot be
/// read.
pub fn logs_of(runs: &Path, id: &str, from: &str, to: &str) -> std::io::Result<Vec<Found>> {
    use std::io::Read;
    let mut out = Vec::new();
    // No limit on the folders: a push makes one per row, so there are thousands, and a cut list would leave logs out without a word.
    for folder in std::fs::read_dir(runs)? {
        let folder = folder?;
        for (name, path) in run_logs(&folder.path()) {
            let stamp = &name[..STAMP];
            if stamp < from || stamp > to {
                continue;
            }
            let mut head = Vec::new();
            // One that is gone or cannot be read now is a log without the line.
            let _ = File::open(&path).and_then(|f| f.take(HEAD_BYTES).read_to_end(&mut head));
            if run_of(&String::from_utf8_lossy(&head)) == Some(id) {
                out.push(Found {
                    agent: folder.file_name().to_string_lossy().into_owned(),
                    stamp: stamp.into(),
                    end: read_end_of(&path),
                    path,
                });
            }
        }
    }
    out.sort_by(|a, b| (&a.stamp, &a.path).cmp(&(&b.stamp, &b.path)));
    Ok(out)
}

/// The length of the time in a log's name.
const STAMP: usize = 20;
/// More than a log's own two lines.
const HEAD_BYTES: u64 = 1024;

/// Whether the log whose first bytes are `head` was written by a throttle that writes the end record: `None` while the log is empty (it
/// cannot be told yet), `Some(true)` with the header as its first line, `Some(false)` with anything else first.
pub fn writes_end_record(head: &str) -> Option<bool> {
    let first = head.lines().next()?;
    Some(first.trim_end() == LOG_HEADER)
}

/// How much of a log's end [`read_end`] needs: the record is one short line, the last of the file.
pub const END_TAIL_BYTES: u64 = 4096;

/// How a throttled command ended: the final record of its run log (user decision 422). One JSON line, written once, last, so a waiter
/// reads it through [`read_end`] and never matches the queue lines above it (ER-42).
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
}

impl RunEnd {
    /// The record line for the log at `log`: it names that log, so a record copied into another log (a nested run's output) is never
    /// taken for that log's own end.
    pub fn record(&self, log: &Path) -> String {
        serde_json::json!({
            "throttle": END_KIND,
            "v": END_VERSION,
            "exit": self.exit,
            "seconds": self.seconds,
            "state": if self.hung { "hung" } else { "ran" },
            "class": self.class,
            "quiet_max_secs": self.quiet_max_secs,
            "log": log.to_string_lossy(),
        })
        .to_string()
    }
}

/// Writes the end record to the caller's own file `path` (it names that file as its log, so [`read_end_of`] reads it back). Best
/// effort: a file that cannot be written leaves the caller with "not measured", never a failed run.
pub fn write_end_file(path: &Path, end: &RunEnd) {
    let _ = std::fs::write(path, format!("{}\n", end.record(path)));
}

/// The end of the run whose log is `log`, read from `tail` (the last [`END_TAIL_BYTES`] of its text, or all of it). Only the last
/// non-empty line counts, and only when it is a version-1 `run-end` record that names this very log; anything else (queue lines, a
/// line that merely looks like an ending, another run's record) is `None`: the run has not ended as far as the log says.
pub fn read_end(tail: &str, log: &Path) -> Option<RunEnd> {
    let last = tail.lines().rev().find(|l| !l.trim().is_empty())?;
    let v: serde_json::Value = serde_json::from_str(last.trim()).ok()?;
    if v["throttle"] != END_KIND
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
    })
}

/// The end record of the run log at `path`, read from its last [`END_TAIL_BYTES`].
pub fn read_end_of(path: &Path) -> Option<RunEnd> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(END_TAIL_BYTES)))
        .ok()?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    if let Some(end) = read_end(&text, path) {
        return Some(end);
    }
    // The record names the log by the path it was written under; the same folder reached by another spelling (a link) is the same log.
    let recorded = text.lines().rev().find(|l| !l.trim().is_empty())?;
    let recorded: serde_json::Value = serde_json::from_str(recorded.trim()).ok()?;
    let recorded = Path::new(recorded["log"].as_str()?);
    (recorded.file_name() == path.file_name())
        .then(|| read_end(&text, recorded))
        .flatten()
}

/// An open run log. Shared by the output pumps; writes past [`MAX_LOG_BYTES`] are dropped after one note.
#[derive(Debug)]
pub struct RunLog {
    path: PathBuf,
    file: Mutex<File>,
    written: AtomicU64,
    max: u64,
}

impl RunLog {
    /// Creates `<runs>/<agent>/<stamp>-<short>.log` (a new file; `-2` ... `-9` when the name is taken) of the run `id`.
    pub fn create(
        id: &str,
        runs: &Path,
        agent: &str,
        stamp: &str,
        short: &str,
        max: u64,
    ) -> std::io::Result<RunLog> {
        let dir = runs.join(agent);
        std::fs::create_dir_all(&dir)?;
        let mut last = None;
        for n in 1..10 {
            let name = if n == 1 {
                format!("{stamp}-{short}.log")
            } else {
                format!("{stamp}-{short}-{n}.log")
            };
            let path = dir.join(name);
            match File::options().write(true).create_new(true).open(&path) {
                Ok(mut file) => {
                    // The log's own first two lines (not counted against `max`: a log is never empty of them). An id is one line.
                    let id = id.lines().next().unwrap_or("");
                    let _ = writeln!(file, "{LOG_HEADER}\n{RUN_LINE}{id}");
                    return Ok(RunLog {
                        path,
                        file: Mutex::new(file),
                        written: AtomicU64::new(0),
                        max,
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(e),
                Err(e) => return Err(e),
            }
        }
        Err(last.unwrap_or_else(|| std::io::Error::other("no free run log name")))
    }

    /// The file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Appends output, up to the size limit; a write error is ignored (the terminal still has the output).
    pub fn write(&self, bytes: &[u8]) {
        let Ok(mut f) = self.file.lock() else { return };
        let before = self.written.load(Ordering::SeqCst);
        if before >= self.max {
            return;
        }
        let room = usize::try_from(self.max - before).unwrap_or(usize::MAX);
        let part = &bytes[..bytes.len().min(room)];
        let _ = f.write_all(part);
        self.written.fetch_add(part.len() as u64, Ordering::SeqCst);
        if part.len() < bytes.len() {
            let _ = writeln!(
                f,
                "\n[throttle: this log stops at {} bytes; the rest went to the terminal only]",
                self.max
            );
        }
    }

    /// Appends the run's one final record ([`RunEnd`], user decision 422): the last line of the log, written once when the command ends.
    pub fn finish(&self, end: &RunEnd) {
        self.note(&end.record(&self.path));
    }

    /// Appends throttle's own closing line.
    pub fn note(&self, line: &str) {
        if let Ok(mut f) = self.file.lock() {
            let _ = writeln!(f, "{line}");
            let _ = f.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let log =
            RunLog::create("r-1", d.path(), "A", "20261125T072833.123Z", "cargo", 1000).unwrap();
        log.write(b"output\n");
        log.finish(&RunEnd {
            exit: 0,
            seconds: 4.0,
            hung: false,
            class: Some("cargo-test".into()),
            quiet_max_secs: Some(2.5),
        });
        let end = read_end_of(log.path()).expect("the record");
        assert_eq!(
            (end.class.as_deref(), end.quiet_max_secs),
            (Some("cargo-test"), Some(2.5))
        );
        // A log with no record (an older throttle, or a run still going) has no end.
        std::fs::write(d.path().join("20261125T072833.123Z-x.log"), "just output\n").unwrap();
        assert_eq!(
            read_end_of(&d.path().join("20261125T072833.123Z-x.log")),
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
        };
        let line = end.record(&log_path());
        assert_eq!(
            read_end(&format!("{CHATTER}{line}\n"), &log_path()),
            Some(end.clone())
        );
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
            "agent",
            "20261215T000000.000Z",
            "h",
            1 << 20,
        )
        .unwrap();
        assert_eq!(
            writes_end_record(&std::fs::read_to_string(log.path()).unwrap()),
            Some(true),
            "a new log has the header from its creation"
        );
    }

    #[test]
    fn a_run_log_ends_with_its_record_after_throttles_own_notes() {
        let dir = tempfile::tempdir().unwrap();
        let log = RunLog::create(
            "r-1",
            dir.path(),
            "agent",
            "20261215T000000.000Z",
            "t",
            1 << 20,
        )
        .unwrap();
        log.write(b"output\n");
        log.note("throttle: agent summary: exit 0, 1.0 s, ran");
        let end = RunEnd {
            exit: 0,
            seconds: 1.0,
            hung: false,
            class: None,
            quiet_max_secs: None,
        };
        assert_eq!(
            read_end(&std::fs::read_to_string(log.path()).unwrap(), log.path()),
            None,
            "not ended yet"
        );
        log.finish(&end);
        assert_eq!(
            read_end(&std::fs::read_to_string(log.path()).unwrap(), log.path()),
            Some(end)
        );
    }

    /// An invented absolute folder of this OS as the text the function reads (`/srv/dt` is not absolute on Windows, so no literal).
    fn abs_text(parts: &[&str]) -> String {
        paddock_testkit::path::text(paddock_testkit::path::abs(parts))
    }

    #[test]
    fn dev_targets_follow_the_places_rule() {
        use paddock_testkit::assert_same_path;
        let dt = paddock_testkit::path::abs(["srv", "dt"]);
        let targets = paddock_testkit::path::abs(["srv", "dev-targets"]);
        let slashed = |parts: &[&str]| format!("{}/", abs_text(parts));
        assert_same_path!(
            dev_targets_of(
                Some(&slashed(&["srv", "dt"])),
                Some(&abs_text(&["x", "wt"]))
            )
            .unwrap(),
            dt
        );
        assert_same_path!(
            dev_targets_of(None, Some(&abs_text(&["srv", "dev-targets", "wt"]))).unwrap(),
            targets
        );
        assert_same_path!(
            dev_targets_of(Some("  "), Some(&slashed(&["srv", "dev-targets", "wt"]))).unwrap(),
            targets
        );
        let dotdot = format!("{}/../b", abs_text(&["a"]));
        for bad in [
            Some("rel/dt"),
            Some(abs_text(&[]).as_str()),
            Some(dotdot.as_str()),
        ] {
            assert_eq!(dev_targets_of(bad, None), None, "{bad:?}");
        }
        assert_eq!(
            dev_targets_of(None, Some(&abs_text(&["wt"]))),
            None,
            "the parent would be the root"
        );
        assert_eq!(dev_targets_of(None, None), None);
    }

    #[test]
    fn the_logs_of_a_run_are_found_by_its_id_and_time_in_every_folder() {
        let d = tempfile::tempdir().unwrap();
        let log = |id: &str, agent: &str, second: u32| {
            let stamp = format!("20261125T0728{second:02}.000Z");
            RunLog::create(id, d.path(), agent, &stamp, "sh", 1000).unwrap()
        };
        let (late, early) = (log("land-1", "A", 30), log("land-1", "B", 10));
        log("land-11", "A", 20);
        log("land-1", "A", 50);
        let end = RunEnd {
            exit: 3,
            seconds: 1.0,
            hung: false,
            class: None,
            quiet_max_secs: None,
        };
        early.finish(&end);
        // An older log, whose command printed the line itself.
        let old = d.path().join("A/20261125T072821.000Z-sh.log");
        std::fs::write(&old, format!("make\n{RUN_LINE}land-1\n")).unwrap();
        let of = |from, to| logs_of(d.path(), "land-1", from, to).unwrap();
        let found = of("20261125T072810.000Z", "20261125T072830.000Z");
        let seen: Vec<_> = found
            .iter()
            .map(|f| (f.agent.as_str(), f.path.as_path(), f.end.clone()))
            .collect();
        assert_eq!(
            seen,
            [("B", early.path(), Some(end)), ("A", late.path(), None)]
        );
        assert!(logs_of(&d.path().join("none"), "land-1", "", "9").is_err());
    }

    #[test]
    fn names() {
        let c = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert_eq!(short_name(&c("cargo test -p x")), "cargo-test");
        assert_eq!(short_name(&c("/usr/bin/sh -c x")), "sh");
        assert_eq!(short_name(&c("node.exe ./a.mjs")), "node");
        assert_eq!(
            clean_name("implementer:RT 3/../x", 64),
            "implementer-RT-3-..-x"
        );
        assert_eq!(clean_name("../..", 64), "run");
        assert!(is_run_log("20261125T072833.123Z-cargo-test.log"));
        assert!(is_run_log("20261125T072833.123Z-cargo-test-2.log"));
        assert!(!is_run_log("notes.log") && !is_run_log("20261125T072833.123Z-cargo-test.txt"));
    }

    #[test]
    fn the_log_takes_output_up_to_its_limit_and_says_where_it_stopped() {
        let d = tempfile::tempdir().unwrap();
        let log = RunLog::create("r-1", d.path(), "A", "20261125T072833.123Z", "sh", 10).unwrap();
        let second =
            RunLog::create("r-1", d.path(), "A", "20261125T072833.123Z", "sh", 10).unwrap();
        assert!(second.path().to_string_lossy().ends_with("-sh-2.log"));
        log.write(b"0123456");
        log.write(b"789abc");
        log.write(b"more");
        let text = std::fs::read_to_string(log.path()).unwrap();
        assert!(
            text.starts_with(&format!(
                "{LOG_HEADER}\n{RUN_LINE}r-1\n0123456789\n[throttle: this log stops at 10 bytes"
            )),
            "{text}"
        );
        assert!(!text.contains("abc") && !text.contains("more"));
    }

    #[test]
    fn prune_keeps_the_newest_per_agent_and_drops_old_ones_of_every_agent_only_of_its_own_shape() {
        let d = tempfile::tempdir().unwrap();
        let runs = d.path();
        std::fs::create_dir_all(runs.join("A")).unwrap();
        std::fs::create_dir_all(runs.join("B")).unwrap();
        for i in 0..5 {
            std::fs::write(runs.join(format!("A/2026112{i}T000000.000Z-x.log")), "").unwrap();
        }
        std::fs::write(runs.join("A/keep-me.log"), "").unwrap();
        std::fs::write(runs.join("B/20261101T000000.000Z-y.log"), "").unwrap();
        // Positive control first: with no age limit reached, B's log stays.
        let p = prune(runs, "A", 3, MAX_AGE, SystemTime::now());
        assert_eq!(p.removed.len(), 3, "{p:?}");
        let left: Vec<_> = run_logs(&runs.join("A"))
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        let mut left = left;
        left.sort();
        assert_eq!(
            left,
            ["20261123T000000.000Z-x.log", "20261124T000000.000Z-x.log"]
        );
        assert!(
            runs.join("A/keep-me.log").exists()
                && runs.join("B/20261101T000000.000Z-y.log").exists()
        );
        // Now everything is older than the limit (the clock is a day past it): every run log goes, the foreign file stays.
        let later = SystemTime::now() + MAX_AGE + Duration::from_secs(86_400);
        let p = prune(runs, "A", 3, MAX_AGE, later);
        assert_eq!(p.removed.len(), 3, "{p:?}");
        assert!(runs.join("A/keep-me.log").exists());
    }
}
