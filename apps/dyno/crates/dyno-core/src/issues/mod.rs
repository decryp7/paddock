//! Issues: the problems the operating system itself recorded (application crashes and hangs, bad shutdowns, hardware
//! warnings, failing services, memory exhaustion, update and driver failures), normalised into one [`Issue`] type.
//! Per-OS readers live in `dyno-platform` behind [`IssueSource`]; this module is the pure part: the types, text
//! hygiene, the daily stability score, leaderboards and trends ([`stats`]). Observe-only: Dyno reads logs the OS
//! already keeps, never writes them, and shows the event text as plain text (ADR 0008, WP-06).

pub mod read_times;
pub mod stats;

use crate::health::Severity;
use crate::ports::PlatformError;
use crate::time::{Timestamp, DAY, HOUR, MINUTE, SECOND};
use serde::{Deserialize, Serialize};

pub use read_times::{Known, ReadTimes, LOOK_BACK, OVERLAP};
pub use stats::{
    build_overview, collapse_across_sources, crash_days, crash_loops, crashes_counted, daily_scores, day_score, left_out, stability,
    window_start, Counted, DayScore, IssuesOverview, Stability, Tally, Trend,
};

/// Longest app name kept, in characters.
pub const MAX_APP: usize = 120;
/// Longest title kept, in characters.
pub const MAX_TITLE: usize = 160;
/// Longest evidence text kept, in characters.
pub const MAX_EVIDENCE: usize = 1_200;
/// Most issues one reader may return per read (a log storm must not flood the store).
pub const MAX_PER_READ: usize = 500;
/// Most issues the page lists.
pub const MAX_LISTED: usize = 500;
/// The longest window the page can ask for, in days.
pub const MAX_DAYS: u32 = 90;

/// What went wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IssueKind {
    /// An application ended abnormally.
    AppCrash,
    /// An application stopped responding.
    AppHang,
    /// The machine shut down without warning (power loss, kernel panic, a forced reset).
    BadShutdown,
    /// The disk or file system reported an error.
    DiskError,
    /// The memory or processor reported a hardware error.
    MemoryError,
    /// The machine got hot enough to slow down or shut down.
    Overheating,
    /// A service failed to start or stopped unexpectedly.
    ServiceFailure,
    /// The system ran out of memory and ended programs.
    MemoryExhaustion,
    /// An update failed to install.
    UpdateFailure,
    /// A driver failed or had to be reset.
    DriverFailure,
    /// A program was ended by a signal sent from outside (SIGTERM, SIGKILL, ...), with no sign that it failed itself: a user,
    /// an installer or the system stopped it. Not a crash, costs no stability points. Appended.
    StoppedFromOutside,
}

impl IssueKind {
    /// Every kind, in the order the page lists them.
    pub const ALL: [IssueKind; 11] = [
        IssueKind::AppCrash,
        IssueKind::AppHang,
        IssueKind::BadShutdown,
        IssueKind::DiskError,
        IssueKind::MemoryError,
        IssueKind::Overheating,
        IssueKind::ServiceFailure,
        IssueKind::MemoryExhaustion,
        IssueKind::UpdateFailure,
        IssueKind::DriverFailure,
        IssueKind::StoppedFromOutside,
    ];

    /// The user-facing name.
    pub fn label(self) -> &'static str {
        match self {
            IssueKind::AppCrash => "App crash",
            IssueKind::AppHang => "App not responding",
            IssueKind::BadShutdown => "Unexpected shutdown",
            IssueKind::DiskError => "Disk error",
            IssueKind::MemoryError => "Memory error",
            IssueKind::Overheating => "Overheating",
            IssueKind::ServiceFailure => "Service failure",
            IssueKind::MemoryExhaustion => "Out of memory",
            IssueKind::UpdateFailure => "Update failure",
            IssueKind::DriverFailure => "Driver failure",
            IssueKind::StoppedFromOutside => "Stopped from outside",
        }
    }

    /// How serious one occurrence is.
    pub fn severity(self) -> Severity {
        match self {
            IssueKind::BadShutdown | IssueKind::DiskError | IssueKind::MemoryError | IssueKind::Overheating => Severity::Critical,
            IssueKind::AppCrash | IssueKind::AppHang | IssueKind::MemoryExhaustion | IssueKind::DriverFailure => Severity::Warning,
            IssueKind::ServiceFailure | IssueKind::UpdateFailure | IssueKind::StoppedFromOutside => Severity::Info,
        }
    }

    /// How many stability points one occurrence costs (see [`stats::day_score`]).
    pub fn weight(self) -> u32 {
        match self {
            IssueKind::BadShutdown | IssueKind::MemoryError => 20,
            IssueKind::DiskError => 15,
            IssueKind::Overheating | IssueKind::MemoryExhaustion => 10,
            IssueKind::AppCrash | IssueKind::DriverFailure => 8,
            IssueKind::AppHang | IssueKind::ServiceFailure => 5,
            IssueKind::UpdateFailure => 3,
            IssueKind::StoppedFromOutside => 0,
        }
    }
}

/// Whether the signal (`SIGKILL`, `kill`, `15`, `signal 9`) is one that others send to end a program, so that receiving it says
/// nothing about the program itself: SIGHUP, SIGINT, SIGKILL and SIGTERM. Anything else (SIGSEGV, SIGABRT, ...) is the program's own failure.
pub fn is_outside_signal(signal: &str) -> bool {
    let t = signal.trim().to_ascii_uppercase();
    let t = t.strip_prefix("SIGNAL ").unwrap_or(&t);
    let t = t.strip_prefix("SIG").unwrap_or(t);
    matches!(t, "HUP" | "INT" | "KILL" | "TERM" | "1" | "2" | "9" | "15")
}

/// The kind of a program that ended by `signal`: [`IssueKind::StoppedFromOutside`] for a signal others send, else
/// [`IssueKind::AppCrash`]. Callers pass `None` when no signal is known (that stays a crash).
pub fn kind_for_signal(signal: Option<&str>) -> IssueKind {
    match signal {
        Some(s) if is_outside_signal(s) => IssueKind::StoppedFromOutside,
        _ => IssueKind::AppCrash,
    }
}

/// Where an issue was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IssueSourceId {
    /// macOS `~/Library/Logs/DiagnosticReports` (the current user's crash and hang reports).
    MacReports,
    /// The macOS unified log, through `log show`.
    MacLog,
    /// The Windows Event Log (Application, System and Windows Update channels).
    WindowsEvents,
    /// The systemd journal.
    Journal,
    /// `coredumpctl`.
    Coredumps,
}

impl IssueSourceId {
    /// The user-facing name.
    pub fn label(self) -> &'static str {
        match self {
            IssueSourceId::MacReports => "Crash reports",
            IssueSourceId::MacLog => "System log",
            IssueSourceId::WindowsEvents => "Windows Event Log",
            IssueSourceId::Journal => "System journal",
            IssueSourceId::Coredumps => "Core dumps",
        }
    }

    /// Whether the crashes of apps stand in it.
    pub fn tells_of_crashes(self) -> bool {
        match self {
            IssueSourceId::MacReports | IssueSourceId::WindowsEvents | IssueSourceId::Coredumps => true,
            IssueSourceId::MacLog | IssueSourceId::Journal => false,
        }
    }
}

/// One problem the OS recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    /// Stable id: the same event read twice has the same id (so re-reading a log never duplicates it).
    pub id: String,
    /// When it happened.
    pub at: Timestamp,
    /// What kind.
    pub kind: IssueKind,
    /// How serious one occurrence of its kind is (set from the kind, so every reader and the page agree).
    pub severity: Severity,
    /// The application, service or device it concerns; empty when none applies.
    pub app: String,
    /// One line.
    pub title: String,
    /// The OS's own words (bounded, plain text: shown, never interpreted as markup).
    pub evidence: String,
    /// Where it was read.
    pub source: IssueSourceId,
}

impl Issue {
    /// An issue with text cleaned and bounded. `key` is whatever distinguishes this event from another of the same kind,
    /// app and time (a record number, a report's incident id); it only feeds the id.
    pub fn new(source: IssueSourceId, at: Timestamp, kind: IssueKind, app: &str, title: &str, evidence: &str, key: &str) -> Issue {
        let app = clean(app, MAX_APP);
        Issue {
            id: format!("{:016x}", fnv1a(&format!("{source:?}|{kind:?}|{}|{app}|{key}", at.millis()))),
            at,
            kind,
            severity: kind.severity(),
            title: clean(title, MAX_TITLE),
            evidence: clean(evidence, MAX_EVIDENCE),
            app,
            source,
        }
    }
}

/// Plain text: control characters become spaces (newlines are kept as `\n` in evidence), runs of blanks collapse and the
/// result is cut to `max` characters with an ellipsis.
pub fn clean(text: &str, max: usize) -> String {
    let mut out = String::with_capacity(text.len().min(max + 4));
    let mut blank = false;
    let mut newline = false;
    for c in text.trim().chars() {
        if c == '\n' || c == '\r' {
            newline = true;
            blank = false;
            continue;
        }
        if c.is_control() || c.is_whitespace() {
            blank = true;
            continue;
        }
        if newline && !out.is_empty() {
            out.push('\n');
        } else if blank && !out.is_empty() {
            out.push(' ');
        }
        newline = false;
        blank = false;
        out.push(c);
    }
    if out.chars().count() > max {
        let cut: String = out.chars().take(max.saturating_sub(1)).collect();
        return format!("{}…", cut.trim_end());
    }
    out
}

/// FNV-1a, 64 bit: a stable, dependency-free hash for ids (not a security measure).
pub fn fnv1a(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Where a log begins, as the log itself tells: the system clears old entries away, so what was asked for says nothing about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Begins {
    /// All of its entries from here on are still there.
    At(Timestamp),
    /// Nobody could find it out, and why.
    NotKnown(String),
}

impl Begins {
    /// From when on `found` are all issues of the log, and what is to be said about it. Where the beginning is not known the first that was
    /// found is the first that is known. None: nothing is.
    pub fn known(self, found: &[Issue]) -> (Option<Timestamp>, Option<String>) {
        match self {
            Begins::At(begins) => (Some(begins), None),
            Begins::NotKnown(why) => (found.iter().map(|i| i.at).min(), Some(why)),
        }
    }

    /// The reader left out what is older than this.
    pub fn cut(self, at: Option<Timestamp>) -> Begins {
        match (self, at) {
            (Begins::At(begins), Some(at)) => Begins::At(begins.max(at)),
            (Begins::NotKnown(_), Some(at)) => Begins::At(at),
            (begins, None) => begins,
        }
    }
}

/// What a reader found in its log. Only [`LogRead::of`] makes one.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LogRead {
    /// Newest first, each once, at most [`MAX_PER_READ`].
    pub issues: Vec<Issue>,
    /// From here on these are all of them. Later than what was asked for when the log begins later, when the reader doesn't look that far
    /// back, or when there were more issues than it tells.
    pub from: Timestamp,
    /// A part of the log could not be read, and why: there may be more issues at any time.
    pub missing: Option<String>,
}

impl LogRead {
    /// The issues of a log that begins at `begins` and was asked for the time from `asked` on. More than [`MAX_PER_READ`]: the newest, and
    /// the time that they cover is shorter.
    ///
    /// # Errors
    /// Nobody knows where the log begins, and there is nothing in it: nothing was read.
    pub fn of(mut issues: Vec<Issue>, asked: Timestamp, begins: Begins) -> Result<LogRead, PlatformError> {
        let (known, missing) = begins.known(&issues);
        let Some(begins) = known else {
            return Err(PlatformError::Failed(missing.unwrap_or_default()));
        };
        issues.sort_by(|a, b| b.at.cmp(&a.at).then(a.id.cmp(&b.id)));
        issues.dedup_by(|a, b| a.id == b.id);
        // The newest that is left out: what is as old may be incomplete too.
        let left_out = issues.get(MAX_PER_READ).map(|i| i.at.plus(1));
        issues.truncate(MAX_PER_READ);
        Ok(LogRead {
            issues,
            from: asked.max(begins).max(left_out.unwrap_or(asked)),
            missing,
        })
    }

    /// The same, when a part of the log could not be read.
    pub fn without(mut self, missing: Option<String>) -> LogRead {
        self.missing = missing.or(self.missing);
        self
    }
}

/// A reader of one OS problem log. Observe-only. Contract (like every port): no panics; a source the OS refuses or lacks
/// is a [`PlatformError`] with a reason the user can read (it becomes an "unavailable: reason" entry, never an error for
/// the page); external tools run with timeouts; at most [`MAX_PER_READ`] issues are returned, newest first.
pub trait IssueSource: Send + Sync {
    /// The concrete adapter behind this port (for the wiring test and the agent's start log). Nobody overrides it.
    fn adapter(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
    /// Which source this is.
    fn id(&self) -> IssueSourceId;
    /// The issues that happened in `[since, until]`, and how much of that time they are.
    fn read(&self, since: Timestamp, until: Timestamp) -> Result<LogRead, PlatformError>;
    /// How far back this reader looks at most, in milliseconds. Asked for more, it reads this much.
    fn reaches_back(&self) -> i64 {
        i64::from(MAX_DAYS) * crate::time::DAY
    }
    /// Whether [`read_controlled`](Self::read_controlled) honours Cancel and reports progress (a source that streams the output
    /// of a tool). A source that does not is read in one uninterruptible step.
    fn controllable(&self) -> bool {
        false
    }
    /// [`read`](Self::read) that reports a growing count of the records it parsed and stops its tool when `control` is
    /// cancelled (the result is then dropped by the caller). The default ignores `control`.
    fn read_controlled(&self, since: Timestamp, until: Timestamp, control: &dyn ReadControl) -> Result<LogRead, PlatformError> {
        let _ = control;
        self.read(since, until)
    }
}

/// What a running read tells its owner and asks of it (the job that runs the read): a growing count and the cancel signal.
pub trait ReadControl: Send + Sync {
    /// Whether the owner asked the read to stop.
    fn cancelled(&self) -> bool;
    /// Records parsed so far (only grows).
    fn parsed(&self, records: u64);
    /// Calls `stop` once, at once, when the owner cancels (and straight away when it already did) until the returned guard is
    /// dropped. The read uses it to kill a child process, so Cancel does not wait for the tool's next line.
    fn on_cancel(&self, stop: Box<dyn Fn() + Send + Sync>) -> Box<dyn Send>;
}

/// A [`ReadControl`] that is never cancelled and ignores progress.
pub struct NoControl;

impl ReadControl for NoControl {
    fn cancelled(&self) -> bool {
        false
    }
    fn parsed(&self, _records: u64) {}
    fn on_cancel(&self, _stop: Box<dyn Fn() + Send + Sync>) -> Box<dyn Send> {
        Box::new(())
    }
}

/// What the last read of a source found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SourceState {
    /// Read; this many issues were found in the last read.
    Read(u32),
    /// Could not be read, and why.
    Unavailable(String),
    /// Not read yet.
    Pending,
}

/// One source and how its last read went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceStatus {
    /// Which.
    pub source: IssueSourceId,
    /// Its name.
    pub label: String,
    /// How the last read went.
    pub state: SourceState,
    /// When it was last tried.
    pub at: Option<Timestamp>,
    /// It was read, but not all of it: what is missing, and why.
    pub missing: Option<String>,
}

/// Why a log could not be read, for a person. A tool that took too long has only the name of a command to say.
pub fn why_unread(e: &PlatformError) -> String {
    match e {
        PlatformError::Timeout(_) => "it took too long. Dyno tries again by itself.".into(),
        other => other.to_string(),
    }
}

impl SourceStatus {
    /// A source that has not been read yet.
    pub fn pending(source: IssueSourceId) -> SourceStatus {
        SourceStatus {
            source,
            label: source.label().into(),
            state: SourceState::Pending,
            at: None,
            missing: None,
        }
    }

    /// The status after reading `result` at `at`.
    pub fn after(source: IssueSourceId, at: Timestamp, result: &Result<LogRead, PlatformError>) -> SourceStatus {
        SourceStatus {
            source,
            label: source.label().into(),
            state: match result {
                Ok(read) => SourceState::Read(read.issues.len() as u32),
                Err(e) => SourceState::Unavailable(clean(&why_unread(e), MAX_TITLE)),
            },
            at: Some(at),
            missing: result
                .as_ref()
                .ok()
                .and_then(|read| read.missing.as_ref())
                .map(|why| clean(why, MAX_TITLE)),
        }
    }

    /// Whether the last read worked. A part may be missing even so.
    pub fn is_readable(&self) -> bool {
        matches!(self.state, SourceState::Read(_))
    }

    /// Whether the last read worked and nothing was missing.
    pub fn is_whole(&self) -> bool {
        self.is_readable() && self.missing.is_none()
    }

    /// Why there may be more than what is known of this log, as its last read went.
    fn trouble(&self) -> Option<String> {
        match &self.state {
            SourceState::Read(_) => self.missing.as_ref().map(|why| format!("{}: {why}", self.label)),
            SourceState::Unavailable(why) => Some(format!("{}: {why}", self.label)),
            SourceState::Pending => Some(format!("{}: Dyno has not read it yet.", self.label)),
        }
    }
}

/// What the page asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IssuesQuery {
    /// How many days back (1 to [`MAX_DAYS`]).
    pub days: u32,
}

impl Default for IssuesQuery {
    fn default() -> Self {
        IssuesQuery { days: 14 }
    }
}

impl IssuesQuery {
    /// The query with `days` in range.
    pub fn normalised(self) -> IssuesQuery {
        IssuesQuery {
            days: self.days.clamp(1, MAX_DAYS),
        }
    }
}

/// A written issues file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedIssues {
    /// Where it was written.
    pub path: String,
    /// Its size in bytes.
    pub bytes: u64,
    /// How many issues it holds.
    pub count: u32,
    /// Why there may have been more issues. Nothing: all logs of these days were read.
    pub left_out: Option<String>,
}

/// Checks the destination of an issues export: absolute, a `.jsonl` file name, no dot segments.
pub fn validate_export_path(path: &str) -> Result<std::path::PathBuf, String> {
    if path.trim().is_empty() || path.len() > 1024 || path.contains('\0') {
        return Err("Choose where to save the issues.".into());
    }
    let p = std::path::Path::new(path);
    if !p.is_absolute() {
        return Err("Give the full path of the file to save.".into());
    }
    if crate::disk::has_dot_segment(p) {
        return Err("The save path may not contain \"..\".".into());
    }
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
    if !name.ends_with(".jsonl") || name.len() <= ".jsonl".len() {
        return Err("Save the issues as a file ending in .jsonl.".into());
    }
    Ok(p.to_path_buf())
}

/// Renders issues as JSON lines (one object per line, oldest first) for Debrief: `ts` (RFC 3339 UTC), `level`, `source`,
/// `app`, `kind` and `message`. Debrief reads this shape with its generic JSON-lines importer. The last line, written at `at`, says why
/// there may have been more (`left_out`): whoever gets the file sees no other word about it.
pub fn to_jsonl(issues: &[Issue], left_out: Option<&str>, at: Timestamp) -> String {
    let mut sorted: Vec<&Issue> = issues.iter().collect();
    sorted.sort_by_key(|i| (i.at, i.id.clone()));
    let of = |i: &Issue| {
        let level = match i.severity {
            Severity::Info => "info",
            Severity::Warning => "warning",
            Severity::Critical => "error",
        };
        serde_json::json!({
            "ts": rfc3339(i.at),
            "level": level,
            "source": i.source.label(),
            "app": i.app,
            "kind": i.kind.label(),
            "message": if i.evidence.is_empty() { i.title.clone() } else { format!("{} - {}", i.title, i.evidence) },
        })
    };
    let more = left_out.map(|why| {
        serde_json::json!({
            "ts": rfc3339(at),
            "level": "warning",
            "source": "Dyno",
            "app": "Dyno",
            "kind": "Not complete",
            "message": format!("There may have been more issues. {why}"),
        })
    });
    let lines = sorted.into_iter().map(of).chain(more);
    lines.map(|line| format!("{line}\n")).collect()
}

/// `2026-10-22T10:11:12.123Z` for a timestamp (proleptic Gregorian, UTC).
pub fn rfc3339(at: Timestamp) -> String {
    let ms = at.millis();
    let days = ms.div_euclid(crate::time::DAY);
    let rem = ms.rem_euclid(crate::time::DAY);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / crate::time::HOUR,
        rem % crate::time::HOUR / crate::time::MINUTE,
        rem % crate::time::MINUTE / crate::time::SECOND,
        rem % crate::time::SECOND
    )
}

/// Year, month and day for days since 1970-01-01 (Howard Hinnant's algorithm).
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Parses `2026-10-23 10:09:54.318304+0800`, `2026-10-22 20:48:57.00 +0800`, `2026-10-22T10:11:12.1234567Z` and
/// `2026-10-22T10:11:12+08:00`. A time without a zone is refused (it would be a guess).
///
/// `None`: it is not a time in one of these forms.
pub fn parse_timestamp(text: &str) -> Option<Timestamp> {
    let t = text.trim();
    let b = t.as_bytes();
    if b.len() < 19 || !t.is_char_boundary(19) {
        return None;
    }
    let num = |a: usize, z: usize| t.get(a..z)?.parse::<i64>().ok();
    if b[4] != b'-' || b[7] != b'-' || !(b[10] == b' ' || b[10] == b'T') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let (y, mo, d, h, mi, s) = (num(0, 4)?, num(5, 7)?, num(8, 10)?, num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    let mut rest = &t[19..];
    let mut millis = 0i64;
    if let Some(frac) = rest.strip_prefix('.') {
        let digits: String = frac.chars().take_while(char::is_ascii_digit).collect();
        let three: String = format!("{digits:0<3}").chars().take(3).collect();
        millis = three.parse().ok()?;
        rest = &frac[digits.len()..];
    }
    let rest = rest.trim_start();
    let offset_minutes: i64 = if rest == "Z" || rest == "z" {
        0
    } else {
        let sign = match rest.as_bytes().first()? {
            b'+' => 1,
            b'-' => -1,
            _ => return None,
        };
        let z: String = rest[1..].chars().filter(|c| *c != ':').collect();
        if z.len() != 4 || !z.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        sign * (z[..2].parse::<i64>().ok()? * 60 + z[2..].parse::<i64>().ok()?)
    };
    let days = days_from_civil(y, mo as u32, d as u32);
    let ms = days * DAY + h * HOUR + mi * MINUTE + s * SECOND + millis - offset_minutes * MINUTE;
    Some(Timestamp(ms))
}

/// Days since 1970-01-01 for a civil date.
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = i64::from(if m > 2 { m - 3 } else { m + 9 });
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    #[test]
    fn signals_others_send_are_not_crashes_and_the_programs_own_failures_are() {
        // (signal as a reader reports it, expected kind)
        let table = [
            (Some("SIGKILL"), IssueKind::StoppedFromOutside),
            (Some("SIGTERM"), IssueKind::StoppedFromOutside),
            (Some("SIGHUP"), IssueKind::StoppedFromOutside),
            (Some("SIGINT"), IssueKind::StoppedFromOutside),
            (Some("sigterm"), IssueKind::StoppedFromOutside),
            (Some("TERM"), IssueKind::StoppedFromOutside),
            (Some("9"), IssueKind::StoppedFromOutside),
            (Some("15"), IssueKind::StoppedFromOutside),
            (Some("signal 9"), IssueKind::StoppedFromOutside),
            (Some("SIGABRT"), IssueKind::AppCrash),
            (Some("SIGSEGV"), IssueKind::AppCrash),
            (Some("SIGBUS"), IssueKind::AppCrash),
            (Some("SIGILL"), IssueKind::AppCrash),
            (Some("6"), IssueKind::AppCrash),
            (Some("11"), IssueKind::AppCrash),
            (Some(""), IssueKind::AppCrash),
            (None, IssueKind::AppCrash),
        ];
        for (signal, want) in table {
            assert_eq!(kind_for_signal(signal), want, "{signal:?}");
        }
    }

    #[test]
    fn being_stopped_from_outside_costs_no_stability_and_is_not_a_warning() {
        assert_eq!(IssueKind::StoppedFromOutside.weight(), 0);
        assert_eq!(IssueKind::StoppedFromOutside.severity(), Severity::Info);
        assert_eq!(day_score(&[(IssueKind::StoppedFromOutside, 5)]), 100);
    }
    use super::*;

    fn issue(at: i64, kind: IssueKind, app: &str) -> Issue {
        Issue::new(IssueSourceId::MacReports, Timestamp(at), kind, app, "t", "e", "k")
    }

    #[test]
    fn ids_are_stable_and_distinguish_events() {
        let a = issue(1_000, IssueKind::AppCrash, "Safari");
        assert_eq!(a.id, issue(1_000, IssueKind::AppCrash, "Safari").id);
        assert_ne!(a.id, issue(1_001, IssueKind::AppCrash, "Safari").id);
        assert_ne!(a.id, issue(1_000, IssueKind::AppHang, "Safari").id);
        assert_ne!(a.id, issue(1_000, IssueKind::AppCrash, "Mail").id);
        assert_eq!(a.id.len(), 16);
    }

    #[test]
    fn text_is_cleaned_and_bounded() {
        assert_eq!(clean("  a \t b\u{7}c  ", 50), "a b c");
        assert_eq!(clean("line one\r\n\r\n  line two", 50), "line one\nline two");
        assert_eq!(clean(&"x".repeat(300), 10), "xxxxxxxxx…");
        assert_eq!(clean("", 5), "");
        let i = Issue::new(
            IssueSourceId::MacLog,
            Timestamp(0),
            IssueKind::AppHang,
            &"a".repeat(500),
            &"t".repeat(500),
            &"e".repeat(5_000),
            "",
        );
        assert_eq!(i.app.chars().count(), MAX_APP);
        assert_eq!(i.title.chars().count(), MAX_TITLE);
        assert_eq!(i.evidence.chars().count(), MAX_EVIDENCE);
        // Markup stays as text: nothing is interpreted here, and the UI never binds it as HTML.
        assert_eq!(clean("<b>x</b>", 50), "<b>x</b>");
    }

    #[test]
    fn every_kind_has_a_label_severity_and_weight() {
        for k in IssueKind::ALL {
            assert!(!k.label().is_empty());
            assert!(k.weight() <= 20 && (k.weight() > 0 || k == IssueKind::StoppedFromOutside), "{k:?}");
            let i = Issue::new(IssueSourceId::Journal, Timestamp(0), k, "a", "t", "e", "k");
            assert_eq!(i.severity, k.severity());
        }
        assert_eq!(IssueKind::ALL.len(), 11);
        assert_eq!(IssueKind::BadShutdown.severity(), Severity::Critical);
        assert_eq!(IssueKind::UpdateFailure.severity(), Severity::Info);
        assert_eq!(IssueKind::AppCrash.severity(), Severity::Warning);
    }

    #[test]
    fn source_status_reports_why_a_source_is_unavailable() {
        let ok = SourceStatus::after(
            IssueSourceId::Journal,
            Timestamp(5),
            &LogRead::of(vec![issue(1, IssueKind::AppCrash, "a")], Timestamp(0), Begins::At(Timestamp(0))),
        );
        assert_eq!(ok.state, SourceState::Read(1));
        assert!(ok.is_readable() && ok.is_whole());
        let refused = Some("The Application log could not be read.".to_owned());
        let part = SourceStatus::after(
            IssueSourceId::WindowsEvents,
            Timestamp(5),
            &LogRead::of(vec![], Timestamp(0), Begins::At(Timestamp(0))).map(|read| read.without(refused.clone())),
        );
        assert_eq!((part.is_readable(), part.is_whole(), part.missing), (true, false, refused));
        let bad = SourceStatus::after(
            IssueSourceId::Journal,
            Timestamp(5),
            &Err(PlatformError::AccessDenied("not in the journal group".into())),
        );
        assert_eq!(bad.state, SourceState::Unavailable("not in the journal group".into()));
        assert!(!bad.is_readable());
        assert_eq!(SourceStatus::pending(IssueSourceId::MacLog).state, SourceState::Pending);
        assert_eq!(bad.label, "System journal");
    }

    #[test]
    fn a_reader_says_from_when_on_its_issues_are_all_of_them() {
        let many = |n: i64| (0..n).map(|at| issue(at, IssueKind::AppCrash, "a")).collect::<Vec<_>>();
        let most = MAX_PER_READ as i64;
        let all = |issues| LogRead::of(issues, Timestamp(-7), Begins::At(Timestamp(-9))).unwrap();
        let whole = all(many(most));
        assert_eq!((whole.issues.len(), whole.from), (MAX_PER_READ, Timestamp(-7)));
        assert_eq!(whole.issues[0].at, Timestamp(most - 1), "newest first");
        let cut = all(many(most + 3));
        assert_eq!(
            (cut.issues.len(), cut.from),
            (MAX_PER_READ, Timestamp(3)),
            "0, 1 and 2 were left out"
        );
        assert_eq!(all([many(1), many(1)].concat()).issues.len(), 1);
    }

    /// What was asked for is not what was read: the system had cleared the older entries away.
    #[test]
    fn a_log_that_begins_later_than_asked_was_read_from_its_beginning() {
        let two = || vec![issue(30, IssueKind::AppCrash, "a"), issue(20, IssueKind::AppCrash, "a")];
        let of = |issues, begins: Begins| LogRead::of(issues, Timestamp(10), begins);
        let why = || Begins::NotKnown("Nobody knows when it begins.".into());
        let from = |read: Result<LogRead, PlatformError>| read.map(|read| (read.from, read.missing));
        assert_eq!(from(of(two(), Begins::At(Timestamp(15)))), Ok((Timestamp(15), None)));
        assert_eq!(from(of(vec![], Begins::At(Timestamp(15)))), Ok((Timestamp(15), None)));
        assert_eq!(
            from(of(two(), Begins::At(Timestamp(5)))),
            Ok((Timestamp(10), None)),
            "it was not looked at before"
        );
        let said = || "Nobody knows when it begins.".to_owned();
        assert_eq!(
            from(of(two(), why())),
            Ok((Timestamp(20), Some(said()))),
            "from the first that was found"
        );
        assert_eq!(from(of(vec![], why())), Err(PlatformError::Failed(said())), "nothing was read");
        assert_eq!(from(of(two(), why().cut(Some(Timestamp(25))))), Ok((Timestamp(25), None)));
        assert_eq!(
            from(of(two(), Begins::At(Timestamp(15)).cut(Some(Timestamp(12))))),
            Ok((Timestamp(15), None))
        );
    }

    #[test]
    fn query_is_clamped() {
        assert_eq!(IssuesQuery { days: 0 }.normalised().days, 1);
        assert_eq!(IssuesQuery { days: 9_999 }.normalised().days, MAX_DAYS);
        assert_eq!(IssuesQuery::default().days, 14);
    }

    #[test]
    fn dates_round_trip() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(days_from_civil(2026, 10, 22)), (2026, 10, 22));
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 29)), (2024, 2, 29));
        assert_eq!(days_from_civil(2000, 3, 1) - days_from_civil(2000, 2, 28), 2);
        assert_eq!(rfc3339(Timestamp(0)), "1970-01-01T00:00:00.000Z");
        assert_eq!(rfc3339(Timestamp(1_761_127_872_123)), "2025-10-22T10:11:12.123Z");
    }

    #[test]
    fn export_paths_are_checked() {
        #[cfg(unix)]
        {
            assert!(validate_export_path("/tmp/issues.jsonl").is_ok());
            assert!(validate_export_path("/tmp/ISSUES.JSONL").is_ok());
            assert!(validate_export_path("/tmp/../etc/x.jsonl").is_err());
            assert!(validate_export_path("/tmp/issues.txt").is_err());
        }
        assert!(validate_export_path("issues.jsonl").is_err());
    }

    #[test]
    fn jsonl_export_is_one_object_per_line_oldest_first() {
        let a = issue(2_000, IssueKind::AppCrash, "Safari");
        let b = issue(1_000, IssueKind::BadShutdown, "");
        let text = to_jsonl(&[a, b], None, Timestamp(0));
        let lines: Vec<serde_json::Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["kind"], "Unexpected shutdown");
        assert_eq!(lines[0]["level"], "error");
        assert_eq!(lines[1]["app"], "Safari");
        assert_eq!(lines[1]["level"], "warning");
        assert_eq!(lines[1]["message"], "t - e");
        assert!(lines[1]["ts"].as_str().unwrap().ends_with('Z'));
        assert_eq!(to_jsonl(&[], None, Timestamp(0)), "");
        let why = to_jsonl(&[], Some("System journal: Not allowed."), Timestamp(0));
        let why: serde_json::Value = serde_json::from_str(why.trim_end()).unwrap();
        assert_eq!(why["message"], "There may have been more issues. System journal: Not allowed.");
        assert_eq!(
            (why["ts"].as_str(), why["level"].as_str()),
            (Some("1970-01-01T00:00:00.000Z"), Some("warning"))
        );
    }
}
