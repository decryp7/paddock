//! The run log of `run`: the command's stdout and stderr, as they arrive, in `<runs>/<agent>/<start>-<short-name>.log`
//! (ADR 0090's captured tool output, its minimal part). `<runs>` is `<dev-targets>/runs` (docs/dev-setup.md, "Where things live").
//!
//! **Masked.** What the environment calls a secret and well-known token shapes are replaced before a byte is written
//! ([`crate::mask::Secrets`]); [`Keep::Off`] keeps no output at all. **Nothing lost while the disk
//! takes something:** a thread of its own writes the file, from a buffer of [`BUFFER`] bytes. When that is full, the copying of the output waits
//! for the disk, and the command with it, as with `tee`; the run's end says for how long. Only a disk that takes nothing for [`STUCK`], or a
//! run that is being stopped, leaves output out of the file, and the place and the number of bytes are written there.
//!
//! A shared cache (ER-51): **owner** `run` (only it writes or removes these files, and only names of its own shape); **size** no limit
//! (decision 1676 of 2026-12-23); **eviction** [`clean`], once a day: every log not written to for [`MAX_AGE`], whoever wrote it, and
//! the folders left empty. A log whose run still lives is never touched ([`RunLog`] holds it).

use crate::mask::{Secrets, StreamMask};
use crate::safe::{LogName, Safe};
use paddock_env::held_lock::{HeldLock, Mode};
use std::collections::{HashSet, VecDeque};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

/// Logs not written to for this long are removed.
pub const MAX_AGE: Duration = Duration::from_secs(14 * 86_400);
/// The most output that waits for the writer (memory, not a limit of the log): a command that writes 50 MB at once is not held up, however
/// slow the disk is. Measured: docs/benchmarks.md, "Masking and writing of the run log".
pub const BUFFER: usize = 64 << 20;
/// How long a command, and the end of a run, wait for a disk that takes nothing.
const STUCK: Duration = Duration::from_secs(10);
/// How long the end of a run that was stopped waits for the disk at all.
const AFTER_STOP: Duration = Duration::from_secs(2);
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

/// Whether `name` has the shape of a run log `run` wrote (`20261125T072833.123Z-<name>.log`, maybe with `-<n>` before `.log`).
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

fn run_logs(dir: &Path) -> Vec<(String, PathBuf)> {
    files(dir)
        .into_iter()
        .filter(|(n, _)| is_run_log(n))
        .collect()
}

/// The files of a folder, none when it cannot be read.
fn files(dir: &Path) -> Vec<(String, PathBuf)> {
    std::fs::read_dir(dir)
        .map(|r| {
            r.filter_map(Result::ok)
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
                .collect()
        })
        .unwrap_or_default()
}

/// The folder of the programs' record of the run whose log is `log` ([`crate::launch::Record`]): beside it, with the ending `record`.
pub fn record_of(log: &Path) -> PathBuf {
    log.with_extension("record")
}

/// Whether `name` is the log of one day (`2026-12-23.log`, [`crate::timefmt::day_text`]), as the shim writes them.
fn is_day_log(name: &str) -> bool {
    name.strip_suffix(".log").is_some_and(|day| {
        day.len() == 10
            && day.bytes().enumerate().all(|(i, b)| match i {
                4 | 7 => b == b'-',
                _ => b.is_ascii_digit(),
            })
    })
}

fn folders_in(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|r| {
            r.filter_map(Result::ok)
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default()
}

/// What one clean-up removed and what it could not.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Cleaned {
    /// How many logs were removed.
    pub logs: u64,
    /// How many folders were left empty and removed.
    pub folders: u64,
    /// What could not be removed, with the reason.
    pub failed: Vec<(PathBuf, String)>,
}

/// What stands before the day in the name of the troubleshooting log.
pub const OWN_LOG: &str = "run.";

/// The file whose time says when the last clean-up ended, and whose lock keeps a second one out.
const LAST_CLEAN: &str = ".last-clean";
/// How often the folder is cleaned.
const CLEAN_EVERY: Duration = Duration::from_secs(86_400);

/// [`clean`], when the last one ended a day ago or longer and none is under way. One that is cut short is done again by the next run.
pub fn clean_when_due(runs: &Path, now: SystemTime) -> Option<Cleaned> {
    let mark = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(runs.join(LAST_CLEAN));
    // Read only once it is held: until then another one may be cleaning up.
    let held = HeldLock::try_lock(mark.ok()?, Mode::Exclusive).ok()??;
    let mark = held.file().metadata().ok()?;
    let last = mark.modified().ok()?;
    if mark.len() > 0 && now.duration_since(last).is_ok_and(|d| d < CLEAN_EVERY) {
        return None;
    }
    let out = clean(runs, now);
    // Its content only tells a new file from one a clean-up has ended with; the time is what counts.
    let _ = (&mut held.file()).write_all(b"cleaned\n");
    let _ = held.file().set_modified(now);
    Some(out)
}

/// Removes every log last written before `now` minus [`MAX_AGE`], and each folder that holds nothing any more: one a log was
/// taken out of, or that nobody has changed for a day. Only names of a log's shape are
/// touched, and never the log of a run that still lives.
pub fn clean(runs: &Path, now: SystemTime) -> Cleaned {
    let mut out = Cleaned::default();
    let (Some(before), Some(yesterday)) = (now.checked_sub(MAX_AGE), now.checked_sub(CLEAN_EVERY))
    else {
        return out;
    };
    for folder in folders_in(runs) {
        // Somebody may have made it just now, to write into it. Read before anything is taken out of it.
        let mut ours = unchanged_since(&folder, yesterday);
        ours |= clean_folder(
            &folder,
            |name| is_run_log(name) || is_day_log(name),
            before,
            &mut out,
        );
        // The record of a run goes when its log is gone, also when an earlier clean-up was cut short between the two.
        for record in folders_in(&folder) {
            let log = record.with_extension("log");
            let name = log
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            if record.extension().is_some_and(|e| e == "record")
                && is_run_log(&name)
                && !log.exists()
                && let Err(e) = std::fs::remove_dir_all(&record)
            {
                out.failed.push((record, e.to_string()));
            }
        }
        // Refused while anything is in it. A run that is about to open its log there makes it again ([`RunLog::create`]).
        out.folders += u64::from(ours && std::fs::remove_dir(&folder).is_ok());
    }
    out
}

fn unchanged_since(path: &Path, then: SystemTime) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t < then)
}

/// Removes the logs of one folder last written before `before`, those whose name is `ours`; whether one went.
fn clean_folder(
    folder: &Path,
    ours: fn(&str) -> bool,
    before: SystemTime,
    out: &mut Cleaned,
) -> bool {
    let mut any = false;
    for (name, path) in files(folder) {
        if !ours(&name) || !unchanged_since(&path, before) {
            continue;
        }
        match remove_unless_open(&path) {
            Ok(gone) => {
                out.logs += u64::from(gone);
                any |= gone;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => out.failed.push((path, e.to_string())),
        }
    }
    any
}

/// Removes the troubleshooting log's days ([`crate::config::Config::log_path`]) that are older than [`MAX_AGE`] from their folder.
pub fn clean_own_logs(folder: &Path, now: SystemTime, out: &mut Cleaned) {
    let day = |name: &str| name.strip_prefix(OWN_LOG).is_some_and(is_day_log);
    if let Some(before) = now.checked_sub(MAX_AGE) {
        clean_folder(folder, day, before, out);
    }
}

/// Removes a log nobody writes; `false` for one whose run still lives.
#[cfg(unix)]
fn remove_unless_open(path: &Path) -> std::io::Result<bool> {
    let Some(_held) = HeldLock::try_lock(File::open(path)?, Mode::Exclusive)? else {
        return Ok(false);
    };
    std::fs::remove_file(path).map(|()| true)
}

/// ERROR_SHARING_VIOLATION
#[cfg(not(unix))]
const IN_USE: i32 = 32;

/// Removes a log nobody writes; `false` for one whose run still lives: its writer does not share the right to delete it. A lock would stop
/// readers here.
#[cfg(not(unix))]
fn remove_unless_open(path: &Path) -> std::io::Result<bool> {
    match std::fs::remove_file(path) {
        Err(e) if e.raw_os_error() == Some(IN_USE) => Ok(false),
        other => other.map(|()| true),
    }
}

/// The value of the final record's key.
const END_KIND: &str = "run-end";
/// The record's schema version.
const END_VERSION: u64 = 1;
/// The first line of every run log from this version on: it says the log ends with a [`RunEnd`] record, so a reader can tell such a log
/// from one an older tree wrote (which never gets one) at once, instead of waiting for a record that will not come.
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

/// The logs under `runs` whose run still lives, by the time they were opened. `over` holds the logs that were found to be over, so that a caller
/// who asks again and again does not look into each of them each time. `Err` when the folder cannot be read.
pub fn running(runs: &Path, over: &mut HashSet<PathBuf>) -> std::io::Result<Vec<Found>> {
    let mut out = Vec::new();
    for folder in std::fs::read_dir(runs)? {
        let folder = folder?;
        for (name, path) in run_logs(&folder.path()) {
            if over.contains(&path) {
                continue;
            }
            // One that is just being removed is over too.
            if !is_open(&path).unwrap_or(false) {
                over.insert(path);
                continue;
            }
            out.push(Found {
                agent: folder.file_name().to_string_lossy().into_owned(),
                stamp: name[..STAMP].into(),
                end: None,
                path,
            });
        }
    }
    out.sort_by(|a, b| (&a.stamp, &a.path).cmp(&(&b.stamp, &b.path)));
    Ok(out)
}

/// Whether a run still writes the log.
#[cfg(unix)]
fn is_open(path: &Path) -> std::io::Result<bool> {
    paddock_env::held_lock::is_held(File::open(path)?, Mode::Shared)
}

/// See the Unix version: here the right to delete is asked for, which its writer does not share.
#[cfg(not(unix))]
fn is_open(path: &Path) -> std::io::Result<bool> {
    use std::os::windows::fs::OpenOptionsExt;
    /// DELETE
    const TO_DELETE: u32 = 0x0001_0000;
    match File::options().access_mode(TO_DELETE).open(path) {
        Err(e) if e.raw_os_error() == Some(IN_USE) => Ok(true),
        other => other.map(|_| false),
    }
}

/// The length of the time in a log's name.
const STAMP: usize = 20;
/// More than a log's own two lines.
const HEAD_BYTES: u64 = 1024;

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

/// What a run log keeps of the command's output.
#[derive(Debug, Clone)]
pub enum Keep {
    /// All of it, with these values masked.
    Masked(Secrets),
    /// None of it (`--no-copy`): the log says so and holds the run's id, `run`'s own lines and the end.
    Off,
}

/// Which of the command's streams a piece came from: each is masked on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    /// Standard output.
    Out,
    /// Standard error.
    Err,
}

/// What the log could not take.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lost {
    /// Bytes of output that are not in the log.
    pub bytes: u64,
    /// The disk's first error, or that it took nothing for too long.
    pub why: Option<String>,
}

/// One piece on its way to the file.
#[derive(Debug)]
enum Piece {
    Output(Stream, Vec<u8>),
    /// That many bytes were left out here.
    Gap(Stream, u64),
    /// A line of `run`'s own.
    Line(String),
    /// The last piece, with `run`'s last lines.
    End(String),
}

/// What a piece costs in the buffer beside its bytes, so that many small ones do not fill the memory unseen.
const PIECE: usize = 64;

#[derive(Debug, Default)]
struct Queue {
    pieces: VecDeque<Piece>,
    /// Bytes that are not on the disk yet.
    waiting: usize,
    /// Goes up with every write, so that a waiter tells a slow disk from one that is stuck.
    written: u64,
    /// The last piece is in: nothing more is taken.
    ended: bool,
    /// The writer has left.
    done: bool,
    lost: Lost,
    /// How many of the command's streams wait for room now, since when, and for how long before that.
    holds: u32,
    /// How often a stream has begun to wait.
    #[cfg(test)]
    waits: u32,
    since: Option<Instant>,
    held: Duration,
    /// The value of `written` at which a stream gave up waiting: none waits again before the disk has taken something.
    gave_up: Option<u64>,
    /// When the run was stopped: nothing waits any more.
    let_go: Option<Instant>,
    /// How often the end of the log has waited for the writer.
    #[cfg(test)]
    ends: u32,
}

impl Queue {
    /// Whether a stream has to wait before it adds a piece of `bytes`.
    fn is_full_for(&self, bytes: usize) -> bool {
        self.waiting + bytes + PIECE > BUFFER
            && !(self.let_go.is_some() || self.ended || self.gave_up == Some(self.written))
    }

    fn held(&self) -> Duration {
        // clock: data — how long the streams were held: only ever read as a lower bound, which load lengthens
        self.held + self.since.map_or(Duration::ZERO, |s| s.elapsed())
    }
}

#[derive(Debug, Default)]
struct Shared {
    queue: Mutex<Queue>,
    moved: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add(&self, piece: Piece) {
        self.put(&mut self.lock(), piece);
    }

    /// Adds output, once there is room for it; gives up on a disk that takes nothing for `stuck`.
    fn add_output(&self, from: Stream, bytes: Vec<u8>, stuck: Duration) {
        let mut q = self.lock();
        if q.is_full_for(bytes.len()) {
            q.holds += 1;
            #[cfg(test)]
            {
                q.waits += 1;
            }
            q.since.get_or_insert_with(Instant::now);
            let (mut written, mut moved) = (q.written, Instant::now());
            while q.is_full_for(bytes.len()) {
                if q.written != written {
                    (written, moved) = (q.written, Instant::now());
                }
                let left = stuck.saturating_sub(moved.elapsed());
                if left.is_zero() {
                    q.gave_up = Some(written);
                    self.moved.notify_all();
                    break;
                }
                let (next, _) = self
                    .moved
                    .wait_timeout(q, left)
                    .unwrap_or_else(PoisonError::into_inner);
                q = next;
            }
            q.holds -= 1;
            if q.holds == 0 {
                q.held = q.held();
                q.since = None;
            }
        }
        self.put(&mut q, Piece::Output(from, bytes));
    }

    fn put(&self, q: &mut Queue, piece: Piece) {
        if q.ended {
            return;
        }
        match piece {
            Piece::Output(from, bytes) if q.waiting + bytes.len() + PIECE > BUFFER => {
                let n = bytes.len() as u64;
                q.lost.bytes += n;
                // At most one gap for each stream stands at the end, however long the disk takes.
                let same = q.pieces.iter_mut().rev().take(2).find_map(|p| match p {
                    Piece::Gap(of, lost) if *of == from => Some(lost),
                    _ => None,
                });
                match same {
                    Some(lost) => *lost += n,
                    None => q.pieces.push_back(Piece::Gap(from, n)),
                }
            }
            piece => {
                q.waiting += match &piece {
                    Piece::Output(_, b) => b.len() + PIECE,
                    _ => 0,
                };
                q.ended = matches!(piece, Piece::End(_));
                q.pieces.push_back(piece);
            }
        }
        self.moved.notify_all();
    }

    /// The writer: masks what comes and writes it until [`Piece::End`]. After an error it goes on counting, so nothing ever waits for it.
    /// The file is closed before `done` is said: who waits for that may ask at once whether somebody still writes the log.
    fn write_all(&self, to: impl Write, secrets: &Secrets) {
        let mut to = Some(to);
        let mut masks = [StreamMask::default(), StreamMask::default()];
        loop {
            let pieces = {
                let mut q = self.lock();
                while q.pieces.is_empty() {
                    q = self.moved.wait(q).unwrap_or_else(PoisonError::into_inner);
                }
                std::mem::take(&mut q.pieces)
            };
            for piece in pieces {
                let (mut out, mut free, mut last) = (Vec::new(), 0, false);
                match piece {
                    Piece::Output(from, bytes) => {
                        free = bytes.len() + PIECE;
                        masks[from as usize].feed(secrets, &bytes, &mut out);
                    }
                    Piece::Gap(from, lost) => masks[from as usize].gap(lost),
                    Piece::Line(line) => out = format!("{line}\n").into_bytes(),
                    Piece::End(lines) => {
                        masks.iter_mut().for_each(|m| m.rest(secrets, &mut out));
                        out.extend_from_slice(lines.as_bytes());
                        last = true;
                    }
                }
                let failed = self.lock().lost.why.is_some();
                let result = match &mut to {
                    Some(to) if !failed => to.write_all(&out),
                    _ => Ok(()),
                };
                if last {
                    to = None;
                }
                let mut q = self.lock();
                q.waiting -= free;
                q.written += 1;
                q.done = last;
                if failed || result.is_err() {
                    q.lost.bytes += out.len() as u64;
                }
                if let Err(e) = result {
                    q.lost.why = Some(e.to_string());
                }
                self.moved.notify_all();
                if last {
                    return;
                }
            }
        }
    }

    /// Waits until the writer has left; gives up on a disk that takes nothing for `stuck`, and after a stop on a slow one too.
    fn finished(&self, stuck: Duration) -> Lost {
        let begun = Instant::now();
        let mut q = self.lock();
        while !q.done {
            // The stop may come while this waits.
            let until = q.let_go.map(|stop| stop.max(begun) + AFTER_STOP);
            let before = q.written;
            #[cfg(test)]
            {
                q.ends += 1;
            }
            let left = until.map_or(stuck, |u| {
                stuck.min(u.saturating_duration_since(Instant::now()))
            });
            let (next, wait) = self
                .moved
                .wait_timeout(q, left)
                .unwrap_or_else(PoisonError::into_inner);
            q = next;
            let stopped = until.is_some_and(|u| Instant::now() >= u);
            if !q.done && (stopped || wait.timed_out() && q.written == before) {
                let why = if stopped {
                    "the run was stopped before the disk had taken it".to_string()
                } else {
                    format!("the disk took nothing for {} s", stuck.as_secs())
                };
                return Lost {
                    bytes: q.lost.bytes + q.waiting as u64,
                    why: Some(q.lost.why.clone().unwrap_or(why)),
                };
            }
        }
        q.lost.clone()
    }
}

/// An open run log. Shared by the output pumps, which wait here while the disk is behind ([`RunLog::write`]).
#[derive(Debug)]
pub struct RunLog {
    path: PathBuf,
    copy: bool,
    shared: Arc<Shared>,
}

impl RunLog {
    /// Creates `<runs>/<agent>/<stamp>-<short>.log` (a new file; `-2` ... `-9` when the name is taken) of the run `id`.
    pub fn create(
        id: &str,
        runs: &Path,
        agent: &LogName,
        stamp: &str,
        short: &LogName,
        keep: Keep,
    ) -> std::io::Result<RunLog> {
        let (mut file, path) = open_new(&runs.join(agent.as_str()), stamp, short.as_str())?;
        // The log's own first two lines, there before any output. An id is one line.
        let id = id.lines().next().unwrap_or("");
        writeln!(file, "{LOG_HEADER}\n{RUN_LINE}{id}")?;
        let (copy, secrets) = match keep {
            Keep::Masked(secrets) => (true, secrets),
            Keep::Off => {
                writeln!(file, "[run: the output is not kept (--no-copy)]")?;
                (false, Secrets::default())
            }
        };
        RunLog::over(path, copy, file, secrets)
    }

    /// The log at `path`, written to `file`.
    pub(crate) fn over(
        path: PathBuf,
        copy: bool,
        file: impl Write + Send + 'static,
        secrets: Secrets,
    ) -> std::io::Result<RunLog> {
        let shared = Arc::new(Shared::default());
        let writer = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("run-log".into())
            .spawn(move || writer.write_all(file, &secrets))?;
        Ok(RunLog { path, copy, shared })
    }

    /// The file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Who started the command: the name of the log's folder.
    pub fn agent(&self) -> String {
        let folder = self.path.parent().and_then(Path::file_name);
        folder.map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    }

    /// Appends output of one stream. While the buffer is full it waits for the disk; what a stuck disk leaves over is left out and counted.
    pub fn write(&self, from: Stream, bytes: &[u8]) {
        if self.copy && !bytes.is_empty() {
            self.shared.add_output(from, bytes.to_vec(), STUCK);
        }
    }

    /// Whether the command's output waits for the disk now: the command may stand still because of us.
    pub fn holds(&self) -> bool {
        self.shared.lock().holds > 0
    }

    /// For how long the output has waited for the disk so far.
    pub fn held(&self) -> Duration {
        self.shared.lock().held()
    }

    /// The run is being stopped: no output waits for the disk from now on, and [`RunLog::finish`] waits only for a moment.
    pub fn let_go(&self) {
        self.shared.lock().let_go.get_or_insert_with(Instant::now);
        self.shared.moved.notify_all();
    }

    /// Appends a line of `run`'s own.
    pub fn note(&self, line: &Safe) {
        self.shared.add(Piece::Line(line.to_string()));
    }

    /// Ends the log: what is still held, `summary` when there is one, and the run's one final record ([`RunEnd`], user decision 422) as the last
    /// line. Waits for the disk while it goes on taking something, and says what the log could not take.
    pub fn finish(&self, summary: &Safe, end: &RunEnd) -> Lost {
        let summary = if summary.as_str().is_empty() {
            String::new()
        } else {
            format!("{summary}\n")
        };
        self.shared
            .add(Piece::End(format!("{summary}{}\n", end.record(&self.path))));
        self.shared.finished(STUCK)
    }
}

impl Drop for RunLog {
    /// One that was not finished keeps what came, without an end record.
    fn drop(&mut self) {
        self.shared.add(Piece::End(String::new()));
        self.shared.finished(STUCK);
    }
}

/// The writer's file, held as long as it is open so that [`clean`] leaves it alone.
#[cfg(unix)]
struct Open(HeldLock);
#[cfg(not(unix))]
struct Open(File);

impl Open {
    #[cfg(unix)]
    fn new(path: &Path) -> std::io::Result<Open> {
        let file = File::options().write(true).create_new(true).open(path)?;
        // Waits for no longer than a look at it takes ([`running`]).
        HeldLock::lock(file, Mode::Exclusive).map(Open)
    }

    #[cfg(not(unix))]
    fn new(path: &Path) -> std::io::Result<Open> {
        use std::os::windows::fs::OpenOptionsExt;
        /// FILE_SHARE_READ and FILE_SHARE_WRITE, without FILE_SHARE_DELETE.
        const READ_AND_WRITE: u32 = 3;
        let mut new = File::options();
        new.write(true).create_new(true).share_mode(READ_AND_WRITE);
        new.open(path).map(Open)
    }

    fn file(&self) -> &File {
        #[cfg(unix)]
        return self.0.file();
        #[cfg(not(unix))]
        return &self.0;
    }
}

impl Write for Open {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.file().write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.file().flush()
    }
}

/// A new log in `dir`, which is made when it is not there; a clean-up may take the empty folder away in between, so that is tried again.
fn open_new(dir: &Path, stamp: &str, short: &str) -> std::io::Result<(Open, PathBuf)> {
    let mut last = std::io::Error::other("no free run log name");
    let mut n = 1;
    for _ in 0..20 {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(match n {
            1 => format!("{stamp}-{short}.log"),
            n => format!("{stamp}-{short}-{n}.log"),
        });
        match Open::new(&path) {
            Ok(file) => return Ok((file, path)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                n += 1;
                last = e;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => last = e,
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_env::file_time::set_modified;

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
        let end = read_end_of(log.path()).expect("the record");
        assert_eq!(
            (end.class.as_deref(), end.quiet_max_secs),
            (Some("cargo-test"), Some(2.5))
        );
        // A log with no record (of an older tree, or a run still going) has no end.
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
        assert!(!ours.exists() && theirs.join("a.txt").exists());
    }

    #[test]
    fn the_logs_of_a_run_are_found_by_its_id_and_time_in_every_folder() {
        let d = tempfile::tempdir().unwrap();
        let log = |id: &str, agent: &'static str, second: u32| {
            let stamp = format!("20261125T0728{second:02}.000Z");
            RunLog::create(id, d.path(), &agent.into(), &stamp, &"sh".into(), kept()).unwrap()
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
            held_secs: None,
        };
        early.finish(&Safe::default(), &end);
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
        assert_eq!(
            clean_name("implementer:RT 3/../x", 64),
            "implementer-RT-3-..-x"
        );
        assert_eq!(clean_name("../..", 64), "run");
        assert!(is_run_log("20261125T072833.123Z-cargo-test.log"));
        assert!(is_run_log("20261125T072833.123Z-cargo-test-2.log"));
        assert!(!is_run_log("notes.log") && !is_run_log("20261125T072833.123Z-cargo-test.txt"));
    }

    fn kept() -> Keep {
        Keep::Masked(Secrets::default())
    }

    fn end() -> RunEnd {
        RunEnd {
            exit: 0,
            seconds: 1.0,
            hung: false,
            class: None,
            quiet_max_secs: None,
            held_secs: None,
        }
    }

    #[test]
    fn a_log_holds_the_whole_output_masked_and_ends_with_its_record() {
        let d = tempfile::tempdir().unwrap();
        let value = ["quiet", "Harbour", "72"].concat();
        let secrets = Secrets::of([("NAS_PASSWORD".to_string(), value.clone())]);
        let stamp = "20261125T072833.123Z";
        let make =
            |copy| RunLog::create("r-1", d.path(), &"A".into(), stamp, &"sh".into(), copy).unwrap();
        let log = make(Keep::Masked(secrets));
        let other = make(Keep::Off);
        assert!(other.path().to_string_lossy().ends_with("-sh-2.log"));
        let (a, b) = value.split_at(5);
        for log in [&log, &other] {
            log.write(Stream::Out, format!("one {a}").as_bytes());
            // The other stream in between: each is masked on its own.
            log.write(Stream::Err, b"err\n");
            log.write(Stream::Out, format!("{b} two\nno line break").as_bytes());
            assert_eq!(
                log.finish(&"run: the summary".into(), &end()),
                Lost::default()
            );
            // A helper that is left behind holds the pipe and goes on talking: the record stays the last line.
            log.write(Stream::Out, b"late\n");
            log.note(&"late".into());
        }
        let text = |log: &RunLog| std::fs::read_to_string(log.path()).unwrap();
        let record = |log: &RunLog| end().record(log.path());
        assert_eq!(
            text(&log),
            format!(
                "{LOG_HEADER}\n{RUN_LINE}r-1\nerr\none *** two\nno line break\nrun: the summary\n{}\n",
                record(&log)
            )
        );
        assert_eq!(
            text(&other),
            format!(
                "{LOG_HEADER}\n{RUN_LINE}r-1\n[run: the output is not kept (--no-copy)]\nrun: the summary\n{}\n",
                record(&other)
            )
        );
    }

    /// A disk that takes nothing until it is let go.
    struct Disk {
        to: Arc<Mutex<Vec<u8>>>,
        go: std::sync::mpsc::Receiver<()>,
        fails: bool,
    }

    impl Write for Disk {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let _ = self.go.recv();
            if self.fails {
                return Err(std::io::Error::other("the disk is full"));
            }
            self.to.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// 50 MB in the pieces a pipe gives, while the disk takes nothing at all: the command is not held up.
    #[test]
    fn fifty_megabytes_at_once_wait_for_the_disk_and_not_the_command() {
        let shared = Shared::default();
        let piece = vec![b'y'; 8 * 1024];
        for _ in 0..50_000_000 / piece.len() + 1 {
            shared.add_output(Stream::Out, piece.clone(), Duration::ZERO);
        }
        let q = shared.lock();
        assert_eq!((&q.lost, q.held()), (&Lost::default(), Duration::ZERO));
    }

    /// A writer to a disk of its own, and the two streams of a command that say three times what the buffer holds. Gives what is on the
    /// disk, what the log says it lost and how long the streams were held.
    fn much_output(
        fails: bool,
        // clock: data — the bound the caller chose, handed on
        stuck: Duration,
        meanwhile: impl FnOnce(&Shared, std::sync::mpsc::Sender<()>),
    ) -> (String, Lost, (Duration, u32), u64) {
        let shared = Arc::new(Shared::default());
        let to = Arc::new(Mutex::new(Vec::new()));
        let (go, wait) = std::sync::mpsc::channel();
        let disk = Disk {
            to: Arc::clone(&to),
            go: wait,
            fails,
        };
        let writer = Arc::clone(&shared);
        let writer = std::thread::spawn(move || writer.write_all(disk, &Secrets::default()));
        let line = [&[b'x'; 65_535][..], b"\n"].concat();
        let lines = 3 * BUFFER / 2 / line.len();
        let streams = [Stream::Out, Stream::Err].map(|from| {
            let (shared, line) = (Arc::clone(&shared), line.clone());
            std::thread::spawn(move || {
                for _ in 0..lines {
                    // clock: data — the bound the caller chose, handed on
                    shared.add_output(from, line.clone(), stuck);
                    assert!(shared.lock().waiting <= BUFFER);
                }
            })
        });
        meanwhile(&shared, go);
        streams.into_iter().for_each(|s| s.join().unwrap());
        shared.add(Piece::End("the end\n".into()));
        let lost = shared.finished(STUCK);
        writer.join().unwrap();
        let text = String::from_utf8(to.lock().unwrap().clone()).unwrap();
        let held = shared.lock().held();
        let waits = shared.lock().waits;
        (text, lost, (held, waits), (2 * lines * line.len()) as u64)
    }

    fn until_held(shared: &Shared) {
        paddock_testkit::wait::wait_until("a stream waits for the disk", || {
            shared.lock().holds > 0
        });
    }

    /// Both streams wait, neither for the other, and the disk gets every byte.
    #[test]
    fn a_disk_that_is_behind_holds_the_output_and_loses_none() {
        let (text, lost, held, all) = much_output(false, STUCK, |shared, go| {
            until_held(shared);
            // From here on it takes everything.
            drop(go);
        });
        let kept: usize = text
            .lines()
            .filter(|l| l.starts_with('x'))
            .map(|l| l.len() + 1)
            .sum();
        assert_eq!((kept as u64, lost), (all, Lost::default()));
        assert!(held.0 > Duration::ZERO && text.ends_with("x\nthe end\n"));
    }

    /// A disk that takes nothing holds the output once, for as long as a stuck one may, and what is left out is said where it is.
    #[test]
    fn a_disk_that_stands_still_costs_the_log_and_not_the_command() {
        for fails in [false, true] {
            let stuck = Duration::from_millis(50);
            // clock: expires — a disk that takes nothing
            let (text, lost, held, all) = much_output(fails, stuck, |shared, go| {
                paddock_testkit::wait::wait_until("the streams have given up", || {
                    let q = shared.lock();
                    q.lost.bytes >= 2 * (BUFFER as u64) - 1_000_000
                });
                // clock: expires — a disk that takes nothing
                let end = shared.finished(Duration::from_millis(1));
                assert!(end.why.is_some_and(|w| w.contains("took nothing")));
                drop(go);
            });
            let (held, waits) = held;
            assert!(held >= stuck, "{held:?}");
            // Each of the two streams waits for the disk once and no more: a line after the one that gave up is left out at once.
            assert!(
                (1..=2).contains(&waits),
                "{waits} waits for a disk that took nothing"
            );
            if fails {
                assert_eq!(lost.why.as_deref(), Some("the disk is full"));
                assert!(lost.bytes >= all && text.is_empty(), "{lost:?}");
                continue;
            }
            let kept: usize = text
                .lines()
                .filter(|l| l.starts_with('x'))
                .map(|l| l.len() + 1)
                .sum();
            assert_eq!((kept as u64 + lost.bytes, lost.why), (all, None));
            let said: u64 = text
                .lines()
                .filter_map(|l| {
                    let n = l.strip_prefix("[run: ")?.split(' ').next()?;
                    n.parse::<u64>().ok()
                })
                .sum();
            assert_eq!(said, lost.bytes, "each gap is said where it is");
            assert!(text.ends_with("the end\n"));
        }
    }

    /// A stop frees both streams at once, however long a stuck disk may take otherwise, and the end waits no longer than a moment.
    #[test]
    fn a_stop_lets_go_of_the_output_and_of_the_end() {
        let never = Duration::from_secs(3600);
        // clock: absence — a stream waits out a stuck disk although the run is stopped
        let (_, lost, ..) = much_output(false, never, |shared, go| {
            until_held(shared);
            shared.lock().let_go = Some(Instant::now());
            shared.moved.notify_all();
            paddock_testkit::wait::wait_until("the streams go on", || shared.lock().holds == 0);
            // clock: absence — the end waits out a stuck disk although the run is stopped
            let end = shared.finished(never);
            assert!(end.why.is_some_and(|w| w.contains("was stopped")));
            drop(go);
        });
        assert!(lost.bytes > 0);
    }

    /// The stop comes while the end already waits for a disk that is only slow.
    #[test]
    fn a_stop_that_comes_while_the_end_waits_ends_that_wait() {
        let shared = Arc::new(Shared::default());
        let beside = Arc::clone(&shared);
        let stop = std::thread::spawn(move || {
            paddock_testkit::wait::wait_until("the end waits", || beside.lock().ends > 0);
            beside.lock().let_go = Some(Instant::now());
            // The disk goes on, and never comes to the end.
            while beside.lock().let_go.is_some() {
                beside.lock().written += 1;
                beside.moved.notify_all();
            }
        });
        // clock: absence — the end waits for the slow disk although the run is stopped
        let end = shared.finished(Duration::from_secs(3600));
        shared.lock().let_go = None;
        stop.join().unwrap();
        assert!(end.why.is_some_and(|w| w.contains("was stopped")));
    }

    /// A log's file that notes, as it is closed, whether the writer had said before that it is done.
    struct Closing {
        shared: Arc<Shared>,
        said_before: Arc<Mutex<Option<bool>>>,
    }

    impl Write for Closing {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Drop for Closing {
        fn drop(&mut self) {
            *self.said_before.lock().unwrap() = Some(self.shared.lock().done);
        }
    }

    /// Whoever waits for the end may look at once whether the log is still written ([`running`]), so its file is closed by then (run 11831:
    /// a command that was over still showed as running).
    #[test]
    fn the_file_is_closed_before_the_writer_says_that_it_is_done() {
        let shared = Arc::new(Shared::default());
        let said_before = Arc::new(Mutex::new(None));
        let file = Closing {
            shared: Arc::clone(&shared),
            said_before: Arc::clone(&said_before),
        };
        shared.add(Piece::End(String::new()));
        shared.write_all(file, &Secrets::default());
        assert_eq!(*said_before.lock().unwrap(), Some(false));
        assert!(shared.lock().done);
    }

    #[test]
    fn the_clean_up_reaches_every_old_log_and_no_young_or_running_one() {
        let d = tempfile::tempdir().unwrap();
        let runs = d.path();
        // A push makes a new folder for each of its rows.
        let many = 40;
        for i in 0..many {
            std::fs::create_dir(runs.join(format!("pre-push-{i}-0"))).unwrap();
        }
        // The folders are as old as a day, all but one.
        // clock: data — the time of day the sweep is told
        let now = SystemTime::now() + CLEAN_EVERY + Duration::from_secs(60);
        let fresh = runs.join("int-az");
        std::fs::create_dir(&fresh).unwrap();
        set_modified(&fresh, now).unwrap();
        // clock: data — the age a file is given
        let old = now - MAX_AGE - Duration::from_secs(60);
        let put = |name: &str, at: SystemTime| {
            let path = runs.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let f = File::create(&path).unwrap();
            f.set_modified(at).unwrap();
            path
        };
        let gone = [
            put("pre-push-7-0/20261101T000000.000Z-x.log", old),
            put("pre-push-39-0/20261101T000000.000Z-x.log", old),
            put("shim/2026-11-01.log", old),
        ];
        let stays = [
            put("pre-push-7-1/20261101T000000.000Z-x.log", now),
            put("shim/2026-12-23.log", now),
            put("notes/mine.log", old),
        ];
        let running = RunLog::create(
            "r-1",
            runs,
            &"quiet".into(),
            "20261101T000000.000Z",
            &"sh".into(),
            kept(),
        )
        .unwrap();
        let f = File::options().append(true).open(running.path()).unwrap();
        f.set_modified(old).unwrap();
        for log in gone.iter().chain(&stays) {
            std::fs::create_dir_all(record_of(log).join("r-1")).unwrap();
        }
        // Changed just now, but the clean-up empties it itself.
        set_modified(&runs.join("pre-push-7-0"), now).unwrap();
        let mut over = HashSet::new();
        let lives = |over: &mut HashSet<PathBuf>| -> Vec<PathBuf> {
            super::running(runs, over)
                .unwrap()
                .into_iter()
                .map(|f| f.path)
                .collect()
        };
        assert_eq!(
            lives(&mut over),
            [running.path()],
            "the others were written, and nobody writes them now"
        );
        assert_eq!(over.len(), 3);
        let first = clean_when_due(runs, now).unwrap();
        let want = Cleaned {
            logs: 3,
            folders: many,
            failed: vec![],
        };
        assert_eq!(first, want);
        assert!(gone.iter().all(|p| !p.exists()));
        assert!(!record_of(&gone[0]).exists() && record_of(&stays[0]).exists());
        assert!(stays.iter().all(|p| p.exists()) && running.path().exists());
        assert!(
            fresh.exists(),
            "somebody has just made it, to write into it"
        );
        // Once a day is enough, and the next day it is due again; the log is old now and its run is over.
        assert_eq!(clean_when_due(runs, now + CLEAN_EVERY / 2), None);
        let quiet = running.path().to_path_buf();
        running.finish(&Safe::default(), &end());
        drop(running);
        // The clean-up below removes it; before, it is a log like any other.
        assert_eq!(lives(&mut HashSet::new()).len(), 0);
        File::options()
            .append(true)
            .open(&quiet)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let next = clean_when_due(runs, now + CLEAN_EVERY).unwrap();
        assert_eq!((next.logs, quiet.exists()), (1, false));
    }

    #[test]
    fn the_troubleshooting_logs_old_days_go_and_nothing_else_does() {
        let d = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        for (name, age) in [
            // clock: data — the age a file is given
            ("run.2026-11-01.log", MAX_AGE + Duration::from_secs(60)),
            ("run.2026-12-23.log", MAX_AGE / 2),
            ("other.2026-11-01.log", MAX_AGE * 2),
            ("run.notes.log", MAX_AGE * 2),
        ] {
            std::fs::write(d.path().join(name), "x").unwrap();
            set_modified(&d.path().join(name), now - age).unwrap();
        }
        let mut out = Cleaned::default();
        clean_own_logs(d.path(), now, &mut out);
        assert_eq!((out.logs, files(d.path()).len()), (1, 3));
        assert!(!d.path().join("run.2026-11-01.log").exists());
    }

    /// A link leads out of the folder, and a folder that only looks like a record is somebody else's.
    #[test]
    fn the_clean_up_follows_no_link_and_takes_no_other_folder() {
        let (d, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let now = SystemTime::now();
        // clock: data — the age a file is given
        let old = now - MAX_AGE - Duration::from_secs(60);
        let name = "20261101T000000.000Z-x.log";
        let put = |path: PathBuf| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "x").unwrap();
            set_modified(&path, old).unwrap();
            path
        };
        let agent = d.path().join("agent");
        let mut stays = vec![
            put(agent.join("20261101T000000.000Z-z.data").join("mine")),
            put(agent.join("below").join(name)),
            put(outside.path().join(name)),
        ];
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(outside.path(), d.path().join("linked")).unwrap();
            symlink(&stays[2], agent.join(name)).unwrap();
            stays.push(agent.join(name));
        }
        let gone = put(agent.join("20261101T000000.000Z-y.log"));
        let want = Cleaned {
            logs: 1,
            ..Cleaned::default()
        };
        assert_eq!(clean(d.path(), now), want);
        assert!(!gone.exists());
        for path in &mut stays {
            assert!(path.symlink_metadata().is_ok(), "{}", path.display());
        }
    }
}
