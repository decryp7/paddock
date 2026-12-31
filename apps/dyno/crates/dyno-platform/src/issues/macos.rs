//! macOS: the current user's crash and hang reports (`~/Library/Logs/DiagnosticReports`) and the unified log through
//! `log show`. Both are the user's own data; Dyno reads report headers and a bounded part of each report, keeps a short
//! plain-text summary and never logs report contents.

use super::{hours_back, parse_timestamp, timeout_for, ToolRunner};
use dyno_core::issues::{kind_for_signal, Begins, Issue, IssueKind, IssueSource, IssueSourceId, LogRead, NoControl, ReadControl};
use dyno_core::metrics::not_understood;
use dyno_core::ports::PlatformError;
use dyno_core::time::{Timestamp, DAY, HOUR};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Most bytes read from one report.
const MAX_REPORT_BYTES: usize = 512 * 1024;
/// Most report files looked at per read.
const MAX_FILES: usize = 2_000;
/// Files older than the window by more than this are not opened (the name carries a local time, the file time is exact).
const SLACK_MS: i64 = 36 * 3_600_000;
/// So long the system keeps a report at least. Apple doesn't document it. Seen on macOS 27.3, 31 December 2026: it moves a report into
/// `Retired` within a day, and in four such folders with 580 reports the oldest was between 6 and 8 days old.
const KEPT: i64 = 7 * DAY;

/// The crash and hang reports in a folder.
pub struct MacReports {
    dir: PathBuf,
}

impl MacReports {
    /// Reads reports from `dir`.
    pub fn new(dir: PathBuf) -> MacReports {
        MacReports { dir }
    }

    /// The current user's `~/Library/Logs/DiagnosticReports`.
    pub fn for_user() -> MacReports {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        MacReports::new(home.join("Library").join("Logs").join("DiagnosticReports"))
    }
}

impl IssueSource for MacReports {
    fn id(&self) -> IssueSourceId {
        IssueSourceId::MacReports
    }

    fn read(&self, since: Timestamp, until: Timestamp) -> Result<LogRead, PlatformError> {
        let mut unread = Unread::default();
        let mut files = Vec::new();
        // What was there before this began is still there, as far as anybody knows.
        let mut begins = until.minus(KEPT);
        for (n, dir) in [self.dir.clone(), self.dir.join("Retired")].into_iter().enumerate() {
            let entries = match std::fs::read_dir(&dir) {
                Ok(e) => e,
                // No folder means nothing has ever crashed (or reports are off): that is a valid, empty answer.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) if n > 0 => {
                    unread.older = Some(e);
                    continue;
                }
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                    return Err(PlatformError::AccessDenied(
                        "Dyno may not read your crash reports. Allow it in System Settings, Privacy & Security, Files and Folders.".into(),
                    ))
                }
                Err(e) => return Err(PlatformError::Failed(format!("The crash reports folder could not be read ({e})."))),
            };
            for entry in entries {
                let Some(entry) = unread.or(entry) else { continue };
                let path = entry.path();
                let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
                    continue;
                };
                if !is_report(&name) {
                    continue;
                }
                // Not `entry.metadata()`: a link is judged by the file that it names.
                let Some(about) = unread.or(std::fs::metadata(&path)) else {
                    continue;
                };
                if !about.is_file() {
                    continue;
                }
                let Some(changed) = unread.or(about.modified()) else { continue };
                let at = time_of(changed);
                begins = begins.min(at);
                if at.plus(SLACK_MS) >= since && at <= until.plus(SLACK_MS) {
                    files.push((at, name, path));
                }
            }
        }
        // The newest: what is left out is as old as possible.
        files.sort_by_key(|(at, ..)| std::cmp::Reverse(*at));
        let left_out = files.get(MAX_FILES).map(|(at, ..)| at.plus(SLACK_MS));
        let mut out = Vec::new();
        for (at, name, path) in files.into_iter().take(MAX_FILES) {
            let Some((head, complete)) = unread.or(read_head(&path)) else {
                continue;
            };
            match report_issue(&name, at, &head, complete) {
                Ok(issue) => out.extend(issue.filter(|i| i.at >= since && i.at <= until)),
                Err(NotAReport) => unread.count += 1,
            }
        }
        Ok(LogRead::of(out, since, Begins::At(begins).cut(left_out))?.without(unread.words()))
    }
}

/// Reports that are there and could not be read.
#[derive(Default)]
struct Unread {
    count: usize,
    first: Option<std::io::Error>,
    /// Of the folder of the older ones.
    older: Option<std::io::Error>,
}

impl Unread {
    /// What was read, or it is counted. A report that went meanwhile is none.
    fn or<T>(&mut self, read: std::io::Result<T>) -> Option<T> {
        match read {
            Ok(it) => Some(it),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                self.count += 1;
                self.first.get_or_insert(e);
                None
            }
        }
    }

    fn words(&self) -> Option<String> {
        if let Some(e) = &self.older {
            return Some(format!("The folder of the older crash reports could not be read ({e})."));
        }
        let reports = match self.count {
            0 => return None,
            1 => "One crash report".to_owned(),
            n => format!("{n} crash reports"),
        };
        Some(match &self.first {
            Some(e) => format!("{reports} could not be read ({e})."),
            None => format!("{reports} could not be understood."),
        })
    }
}

fn time_of(at: SystemTime) -> Timestamp {
    let since_epoch = at.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    Timestamp(i64::try_from(since_epoch.as_millis()).unwrap_or(i64::MAX))
}

/// What has the name of a report and doesn't begin like one.
#[derive(Debug, PartialEq, Eq)]
pub struct NotAReport;

/// Reads at most [`MAX_REPORT_BYTES`] of a file; the flag says the whole file was read.
fn read_head(path: &Path) -> std::io::Result<(Vec<u8>, bool)> {
    use std::io::Read;
    let mut buf = Vec::new();
    std::fs::File::open(path)?.take(MAX_REPORT_BYTES as u64 + 1).read_to_end(&mut buf)?;
    let complete = buf.len() <= MAX_REPORT_BYTES;
    buf.truncate(MAX_REPORT_BYTES);
    Ok((buf, complete))
}

fn is_report(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".ips", ".crash", ".hang", ".spin", ".panic"].iter().any(|e| lower.ends_with(e))
}

/// The app part of a report's file name: everything before the `-YYYY-MM-DD-HHMMSS` suffix (and a `_host` or `.nnn` tail).
pub fn app_from_file_name(name: &str) -> String {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    let bytes = stem.as_bytes();
    // `-2026-10-22-204857` is 18 bytes, optionally followed by `.000` style duplicates already removed by the extension cut.
    let mut end = stem.len();
    for i in (0..bytes.len().saturating_sub(16)).rev() {
        let tail = &stem[i..];
        if tail.len() >= 16
            && tail.starts_with('-')
            && tail.as_bytes()[5] == b'-'
            && tail.as_bytes()[8] == b'-'
            && tail[1..5].bytes().all(|c| c.is_ascii_digit())
        {
            end = i;
            break;
        }
    }
    let app = &stem[..end];
    // Duplicated reports from one second are `name-2026-10-22-194919.0002.ips`: the stem still ends in `.0002`.
    let app = app.split("_2026-").next().unwrap_or(app);
    app.trim_start_matches("ExcUserFault_").to_string()
}

/// One report as an issue, or `None` when it is not a crash, hang or panic. `head` is the start of the file, `complete`
/// says it is the whole file. Pure.
///
/// # Errors
/// It has the name of a report with a head, and has none.
pub fn report_issue(file_name: &str, mtime: Timestamp, head: &[u8], complete: bool) -> Result<Option<Issue>, NotAReport> {
    let lower = file_name.to_ascii_lowercase();
    let text = String::from_utf8_lossy(head);
    let (kind, app, at, evidence, key) = if lower.ends_with(".ips") {
        let (first, body) = text.split_once('\n').unwrap_or((&text, ""));
        let header: serde_json::Value = serde_json::from_str(first.trim()).map_err(|_| NotAReport)?;
        let bug = header
            .get("bug_type")
            .and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string())))
            .ok_or(NotAReport)?;
        if bug != "309" {
            return Ok(None);
        }
        // The signal that ended it: a program others stopped (SIGTERM, SIGKILL) is not a crash.
        // Only a plain signal counts: the OS ending a program (code signing, a watchdog, RunningBoard, jetsam) is also a SIGKILL
        // but names another termination namespace, and that is a failure of the program or its install.
        let signal = if complete {
            serde_json::from_str::<serde_json::Value>(body.trim()).ok().and_then(|b| {
                let signal = b.get("exception")?.get("signal")?.as_str()?.to_string();
                let namespace = b.get("termination").and_then(|t| t.get("namespace")).and_then(|n| n.as_str());
                namespace.is_none_or(|n| n.eq_ignore_ascii_case("SIGNAL")).then_some(signal)
            })
        } else {
            None
        };
        let kind = kind_for_signal(signal.as_deref());
        let app = header
            .get("app_name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map_or_else(|| app_from_file_name(file_name), str::to_string);
        let at = header
            .get("timestamp")
            .and_then(|v| v.as_str())
            .and_then(parse_timestamp)
            .unwrap_or(mtime);
        let mut evidence = Vec::new();
        if let Some(v) = header.get("app_version").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            evidence.push(format!("Version {v}."));
        }
        if complete {
            if let Ok(b) = serde_json::from_str::<serde_json::Value>(body.trim()) {
                evidence.extend(crash_evidence(&b));
            }
        }
        if let Some(os) = header.get("os_version").and_then(|v| v.as_str()) {
            evidence.push(os.to_string());
        }
        let key = header.get("incident_id").and_then(|v| v.as_str()).unwrap_or(file_name).to_string();
        (kind, app, at, evidence.join(" "), key)
    } else {
        let kind = if lower.ends_with(".crash") {
            kind_for_signal(text_report_signal(&text).as_deref())
        } else if lower.ends_with(".hang") || lower.ends_with(".spin") {
            IssueKind::AppHang
        } else if lower.ends_with(".panic") {
            IssueKind::BadShutdown
        } else {
            return Ok(None);
        };
        let app = if kind == IssueKind::BadShutdown {
            String::new()
        } else {
            app_from_file_name(file_name)
        };
        (kind, app, mtime, format!("Report: {file_name}"), file_name.to_string())
    };
    let title = match kind {
        IssueKind::AppCrash => format!("{} quit unexpectedly", name_or(&app, "An app")),
        IssueKind::StoppedFromOutside => format!("{} was stopped from outside", name_or(&app, "An app")),
        IssueKind::AppHang => format!("{} stopped responding", name_or(&app, "An app")),
        _ => "The Mac restarted because of a problem".to_string(),
    };
    Ok(Some(Issue::new(IssueSourceId::MacReports, at, kind, &app, &title, &evidence, &key)))
}

/// The signal named in the `Exception Type:  EXC_CRASH (SIGKILL)` line of a text report.
fn text_report_signal(text: &str) -> Option<String> {
    let line = text.lines().find(|l| l.trim_start().starts_with("Exception Type:"))?;
    let inner = line.rsplit_once('(')?.1.split(')').next()?;
    Some(inner.trim().to_string())
}

fn name_or<'a>(app: &'a str, fallback: &'a str) -> &'a str {
    if app.is_empty() {
        fallback
    } else {
        app
    }
}

/// A short account of why a process crashed, from the report's exception and termination records.
fn crash_evidence(body: &serde_json::Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(ex) = body.get("exception") {
        let ty = ex.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let sig = ex.get("signal").and_then(|v| v.as_str()).unwrap_or("");
        match (ty.is_empty(), sig.is_empty()) {
            (false, false) => out.push(format!("Exception {ty} ({sig}).")),
            (false, true) => out.push(format!("Exception {ty}.")),
            (true, false) => out.push(format!("Signal {sig}.")),
            _ => {}
        }
    }
    if let Some(t) = body.get("termination") {
        let reasons: Vec<&str> = t
            .get("reasons")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str()).take(2).collect())
            .unwrap_or_default();
        if !reasons.is_empty() {
            out.push(format!("{}.", reasons.join("; ").trim_end_matches('.')));
        } else if let Some(i) = t.get("indicator").and_then(|v| v.as_str()) {
            out.push(format!("{i}."));
        }
    }
    out
}

/// What the unified log reader asks for. Kernel shutdown causes, memory pressure kills, storage errors and launchd
/// services that exit abnormally; everything else in the log is none of Dyno's business.
pub const LOG_PREDICATE: &str = "(process == \"kernel\" AND (eventMessage CONTAINS \"Previous shutdown cause\" OR eventMessage CONTAINS \"low swap: killing\" OR eventMessage CONTAINS \"VM compressor space shortage\" OR eventMessage CONTAINS \"I/O error\")) OR (process == \"launchd\" AND eventMessage CONTAINS \"Service exited with abnormal code\")";

/// The unified log through `/usr/bin/log show`, run at lower priority (reading a day of log is slow and must not slow the user's work).
pub struct MacLog {
    runner: Box<dyn ToolRunner>,
    files: PathBuf,
}

/// Where the system keeps the messages that `log show` prints, in files of which it removes the oldest when there are too many.
pub const LOG_FILES: &str = "/var/db/diagnostics/Persist";

impl MacLog {
    /// A reader running `log` through `runner`, of the log that is kept in `files`.
    pub fn new(runner: Box<dyn ToolRunner>, files: PathBuf) -> MacLog {
        MacLog { runner, files }
    }

    /// The log begins with its oldest file. `log show` doesn't tell: a time that the log doesn't have any more looks like a quiet one. A Mac
    /// under load keeps only some hours (31 December 2026: `log show --last 72h` began at 09:19, as the oldest of 51 files did).
    fn begins(&self) -> Begins {
        let of = |name: &str| std::fs::metadata(self.files.join(name)).and_then(|about| Ok(about.created()?.min(about.modified()?)));
        let oldest = std::fs::read_dir(&self.files).and_then(|files| {
            let mut oldest = None;
            for file in files {
                let name = file?.file_name();
                let Some(name) = name.to_str().filter(|name| name.ends_with(".tracev3")) else {
                    continue;
                };
                match of(name) {
                    Ok(at) => oldest = Some(oldest.map_or(at, |old: SystemTime| old.min(at))),
                    // The system has just removed it.
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
            }
            Ok(oldest)
        });
        match oldest {
            Ok(Some(at)) => Begins::At(time_of(at)),
            Ok(None) => Begins::NotKnown("How far the system log goes back is not known: its folder has no log file.".into()),
            Err(e) => Begins::NotKnown(format!("How far the system log goes back could not be read ({e}).")),
        }
    }
}

impl IssueSource for MacLog {
    fn id(&self) -> IssueSourceId {
        IssueSourceId::MacLog
    }

    fn read(&self, since: Timestamp, until: Timestamp) -> Result<LogRead, PlatformError> {
        self.read_controlled(since, until, &NoControl)
    }

    fn reaches_back(&self) -> i64 {
        i64::from(MAX_HOURS) * HOUR
    }

    fn controllable(&self) -> bool {
        true
    }

    /// Streams `log show`: every record parsed so far is reported, and Cancel kills the child process at once.
    fn read_controlled(&self, since: Timestamp, until: Timestamp, control: &dyn ReadControl) -> Result<LogRead, PlatformError> {
        let since = since.max(until.minus(self.reaches_back()));
        // Nothing is asked for from before the log begins: that only takes time.
        let first = match self.begins() {
            Begins::At(at) => since.max(at),
            Begins::NotKnown(_) => since,
        };
        let hours = hours_back(first, until);
        let args: Vec<String> = ["show", "--last"]
            .iter()
            .map(|s| s.to_string())
            .chain([
                format!("{hours}h"),
                "--style".into(),
                "ndjson".into(),
                "--predicate".into(),
                LOG_PREDICATE.into(),
            ])
            .collect();
        let mut out: Vec<Issue> = Vec::new();
        let mut records = 0u64;
        let mut unread = 0u64;
        self.runner
            .run_lines("/usr/bin/log", &args, timeout_for(hours), control, &mut |line| {
                records += 1;
                if records.is_multiple_of(PROGRESS_EVERY) || records == 1 {
                    control.parsed(records);
                }
                match log_issue(line) {
                    Ok(issue) => out.extend(issue.filter(|i| i.at >= since && i.at <= until)),
                    Err(NotARecord) => unread += 1,
                }
            })?;
        control.parsed(records);
        if unread > 0 && unread == records {
            return Err(PlatformError::Failed(not_understood("log")));
        }
        let missing = (unread > 0).then(|| format!("{unread} of {records} records could not be understood."));
        // Asked again: while it was read, which can take more than a minute, the system may have removed the oldest file.
        Ok(LogRead::of(out, since, self.begins())?.without(missing))
    }
}

/// How far back the unified log is read: a longer read takes too long on a busy Mac.
const MAX_HOURS: u32 = 72;
/// How many records are parsed between two reports of progress (the owner throttles what reaches the screen).
const PROGRESS_EVERY: u64 = 64;

/// A line that is no record of the log.
#[derive(Debug, PartialEq, Eq)]
pub struct NotARecord;

/// One `log show --style ndjson` line as an issue, when it is one of the events Dyno curates. The last line only counts the records
/// (`{"count":0,"finished":1}`), and an empty line says nothing. Pure.
///
/// # Errors
/// It is no record, or one of these events without its time.
pub fn log_issue(line: &str) -> Result<Option<Issue>, NotARecord> {
    if line.trim().is_empty() {
        return Ok(None);
    }
    let v: serde_json::Value = serde_json::from_str(line.trim()).map_err(|_| NotARecord)?;
    let Some(message) = v.get("eventMessage").and_then(|m| m.as_str()) else {
        return Ok(None);
    };
    let process = v
        .get("processImagePath")
        .and_then(|p| p.as_str())
        .map(|p| dyno_core::grouping::file_name(p).to_string())
        .unwrap_or_default();
    let Some((kind, app, title)) = classify_log(&process, message) else {
        return Ok(None);
    };
    let at = v
        .get("timestamp")
        .and_then(|t| t.as_str())
        .and_then(parse_timestamp)
        .ok_or(NotARecord)?;
    let key = v.get("machTimestamp").map(|m| m.to_string()).unwrap_or_default();
    Ok(Some(Issue::new(IssueSourceId::MacLog, at, kind, &app, &title, message, &key)))
}

/// What a log message from `process` means, if anything. Pure.
pub fn classify_log(process: &str, message: &str) -> Option<(IssueKind, String, String)> {
    match process {
        "kernel" => {
            if let Some(rest) = message.split("Previous shutdown cause:").nth(1) {
                let cause: i64 = rest
                    .trim()
                    .split(|c: char| !(c.is_ascii_digit() || c == '-'))
                    .next()?
                    .parse()
                    .ok()?;
                // 5 is a normal shutdown. Zero and negative causes (power loss, a panic, a hardware trip) and 3 (the power
                // button held down) are not; other positive values are left alone because their meaning is not documented.
                return (cause <= 0 || cause == 3).then(|| {
                    (
                        IssueKind::BadShutdown,
                        String::new(),
                        format!("The Mac shut down without warning (cause {cause})"),
                    )
                });
            }
            if let Some(rest) = message.split("low swap: killing").nth(1) {
                let app = rest
                    .rsplit_once('(')
                    .and_then(|(_, r)| r.split(')').next())
                    .unwrap_or("")
                    .to_string();
                return Some((
                    IssueKind::MemoryExhaustion,
                    app,
                    "The Mac ran out of memory and ended a program".into(),
                ));
            }
            if message.contains("VM compressor space shortage") {
                return Some((
                    IssueKind::MemoryExhaustion,
                    String::new(),
                    "The Mac ran out of memory and ended a program".into(),
                ));
            }
            if message.contains("I/O error") {
                return Some((IssueKind::DiskError, String::new(), "A disk reported an input/output error".into()));
            }
            None
        }
        "launchd" => {
            let (label, rest) = message.split_once(": ")?;
            if !rest.contains("Service exited with abnormal code") {
                return None;
            }
            let label = label.split('[').next().unwrap_or(label).trim().to_string();
            Some((
                IssueKind::ServiceFailure,
                label.clone(),
                format!("{} stopped with an error", name_or(&label, "A background service")),
            ))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::Scripted;
    use super::*;

    const HEADER: &str = r#"{"app_name":"bench_reads_base","timestamp":"2026-10-22 20:48:57.00 +0800","app_version":"1.2","bug_type":"309","os_version":"macOS 27.0.1 (26A434)","incident_id":"C439B0A0","name":"bench_reads_base"}"#;
    const BODY: &str = r#"{"exception":{"type":"EXC_CRASH","signal":"SIGABRT"},"termination":{"namespace":"DYLD","indicator":"Library missing","reasons":["Library not loaded: @rpath/libduckdb.dylib","Referenced from: x"]}}"#;

    #[test]
    fn a_sigkill_counts_as_stopped_from_outside_only_when_the_termination_is_a_plain_signal() {
        // (the termination block of an invented report, expected kind)
        let table = [
            (
                r#","termination":{"namespace":"SIGNAL","indicator":"Killed: 9"}"#,
                IssueKind::StoppedFromOutside,
            ),
            (r#","termination":{"namespace":"signal"}"#, IssueKind::StoppedFromOutside),
            ("", IssueKind::StoppedFromOutside),
            (r#","termination":{"indicator":"Killed: 9"}"#, IssueKind::StoppedFromOutside),
            (
                r#","termination":{"namespace":"CODESIGNING","indicator":"Invalid Page"}"#,
                IssueKind::AppCrash,
            ),
            (
                r#","termination":{"namespace":"WATCHDOG","indicator":"scene-update watchdog"}"#,
                IssueKind::AppCrash,
            ),
            (
                r#","termination":{"namespace":"RUNNINGBOARD","indicator":"launch timed out"}"#,
                IssueKind::AppCrash,
            ),
            (
                r#","termination":{"namespace":"JETSAM","indicator":"per-process-limit"}"#,
                IssueKind::AppCrash,
            ),
            (
                r#","termination":{"namespace":"DYLD","indicator":"Library missing"}"#,
                IssueKind::AppCrash,
            ),
            (r#","termination":{"namespace":""}"#, IssueKind::AppCrash),
        ];
        for (termination, want) in table {
            let body = format!(r#"{{"exception":{{"type":"EXC_CRASH","signal":"SIGKILL"}}{termination}}}"#);
            let text = format!("{HEADER}\n{body}");
            let i = report_issue("bench_reads_base-2026-10-22-204857.ips", Timestamp(1), text.as_bytes(), true)
                .unwrap()
                .unwrap();
            assert_eq!(i.kind, want, "{termination}");
        }
    }

    #[test]
    fn a_report_of_a_program_ended_by_a_signal_from_outside_is_not_a_crash() {
        // (signal in the report, expected kind, expected title)
        let table = [
            (
                "SIGKILL",
                IssueKind::StoppedFromOutside,
                "bench_reads_base was stopped from outside",
            ),
            (
                "SIGTERM",
                IssueKind::StoppedFromOutside,
                "bench_reads_base was stopped from outside",
            ),
            ("SIGABRT", IssueKind::AppCrash, "bench_reads_base quit unexpectedly"),
            ("SIGSEGV", IssueKind::AppCrash, "bench_reads_base quit unexpectedly"),
        ];
        for (signal, kind, title) in table {
            let body = format!(
                r#"{{"exception":{{"type":"EXC_CRASH","signal":"{signal}"}},"termination":{{"namespace":"SIGNAL","indicator":"x"}}}}"#
            );
            let text = format!("{HEADER}\n{body}");
            let i = report_issue("bench_reads_base-2026-10-22-204857.ips", Timestamp(1), text.as_bytes(), true)
                .unwrap()
                .unwrap();
            assert_eq!((i.kind, i.title.as_str()), (kind, title), "{signal}");
        }
        // The old text format names the signal in the exception line.
        let old = "Process: foo [1]\nException Type:  EXC_CRASH (SIGKILL)\n";
        let i = report_issue("foo-2026-10-22-204857.crash", Timestamp(1), old.as_bytes(), true)
            .unwrap()
            .unwrap();
        assert_eq!(i.kind, IssueKind::StoppedFromOutside);
        let abort = "Process: foo [1]\nException Type:  EXC_CRASH (SIGABRT)\n";
        assert_eq!(
            report_issue("foo-2026-10-22-204857.crash", Timestamp(1), abort.as_bytes(), true)
                .unwrap()
                .unwrap()
                .kind,
            IssueKind::AppCrash
        );
    }

    #[test]
    fn a_crash_report_becomes_an_issue_with_evidence() {
        let text = format!("{HEADER}\n{BODY}");
        let i = report_issue("bench_reads_base-2026-10-22-204857.ips", Timestamp(1), text.as_bytes(), true)
            .unwrap()
            .unwrap();
        assert_eq!(i.kind, IssueKind::AppCrash);
        assert_eq!(i.app, "bench_reads_base");
        assert_eq!(i.at, parse_timestamp("2026-10-22T12:48:57Z").unwrap());
        assert_eq!(i.title, "bench_reads_base quit unexpectedly");
        assert!(i.evidence.contains("Exception EXC_CRASH (SIGABRT)."), "{}", i.evidence);
        assert!(
            i.evidence
                .contains("Library not loaded: @rpath/libduckdb.dylib; Referenced from: x."),
            "{}",
            i.evidence
        );
        assert!(i.evidence.contains("Version 1.2."));
        assert!(i.evidence.contains("macOS 27.0.1"));
        assert_eq!(i.source, IssueSourceId::MacReports);
    }

    #[test]
    fn a_truncated_or_odd_report_still_yields_the_header_facts() {
        let cut = format!("{HEADER}\n{{\"exception\":{{\"type\":\"EXC_");
        let i = report_issue("a-2026-10-22-204857.ips", Timestamp(1), cut.as_bytes(), false)
            .unwrap()
            .unwrap();
        assert!(!i.evidence.contains("Exception"));
        let bad_body = format!("{HEADER}\nnot json");
        assert!(report_issue("a-2026-10-22-204857.ips", Timestamp(1), bad_body.as_bytes(), true)
            .unwrap()
            .is_some());
        // Header alone, no body.
        assert!(report_issue("a-2026-10-22-204857.ips", Timestamp(1), HEADER.as_bytes(), true)
            .unwrap()
            .is_some());
    }

    #[test]
    fn reports_that_are_not_crashes_are_skipped() {
        let other = HEADER.replace("309", "298");
        assert!(report_issue("a-2026-10-22-204857.ips", Timestamp(1), other.as_bytes(), true)
            .unwrap()
            .is_none());
        assert_eq!(report_issue("a.ips", Timestamp(1), b"not json at all", true), Err(NotAReport));
        assert_eq!(report_issue("a.ips", Timestamp(1), b"", true), Err(NotAReport));
        assert!(report_issue("notes.txt", Timestamp(1), b"{}", true).unwrap().is_none());
        let numeric = HEADER.replace("\"309\"", "309");
        assert!(report_issue("a.ips", Timestamp(1), numeric.as_bytes(), true).unwrap().is_some());
    }

    #[test]
    fn text_reports_use_the_file_name_and_time() {
        let c = report_issue("Safari_2026-10-22-101112_host.crash", Timestamp(5), b"", true)
            .unwrap()
            .unwrap();
        assert_eq!((c.kind, c.app.as_str(), c.at), (IssueKind::AppCrash, "Safari", Timestamp(5)));
        let h = report_issue("Mail_2026-10-22-101112_host.hang", Timestamp(5), b"", true)
            .unwrap()
            .unwrap();
        assert_eq!(h.kind, IssueKind::AppHang);
        assert_eq!(h.title, "Mail stopped responding");
        let s = report_issue("Mail_2026-10-22-101112_host.spin", Timestamp(5), b"", true)
            .unwrap()
            .unwrap();
        assert_eq!(s.kind, IssueKind::AppHang);
        let p = report_issue("Kernel_2026-10-22-101112_host.panic", Timestamp(5), b"", true)
            .unwrap()
            .unwrap();
        assert_eq!(p.kind, IssueKind::BadShutdown);
        assert!(p.app.is_empty());
    }

    #[test]
    fn file_names_give_the_app() {
        assert_eq!(app_from_file_name("bench_reads_base-2026-10-22-204857.ips"), "bench_reads_base");
        assert_eq!(
            app_from_file_name("debrief-ai-fake-worker-2026-10-23-101318.0002.ips"),
            "debrief-ai-fake-worker"
        );
        assert_eq!(
            app_from_file_name("ExcUserFault_com.apple.WebKit.Networking.Development-2026-10-22-191000.ips"),
            "com.apple.WebKit.Networking.Development"
        );
        assert_eq!(app_from_file_name("Safari_2026-10-22-101112_host.crash"), "Safari");
        assert_eq!(app_from_file_name("plain.ips"), "plain");
    }

    #[test]
    fn the_reports_folder_is_read_with_the_window_and_missing_means_empty() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let text = format!("{HEADER}\n{BODY}");
        let file = dir.path().join("bench_reads_base-2026-10-22-204857.ips");
        std::fs::write(&file, &text).unwrap();
        let day = parse_timestamp("2026-10-22T12:48:57Z").unwrap();
        let modified = std::time::UNIX_EPOCH + std::time::Duration::from_millis(day.millis() as u64);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        std::fs::write(dir.path().join("readme.txt"), "x").unwrap();
        std::fs::create_dir(dir.path().join("Retired")).unwrap();
        let src = MacReports::new(dir.path().to_path_buf());
        let found = src.read(day.minus(60_000), day.plus(60_000)).unwrap().issues;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].app, "bench_reads_base");
        assert_eq!(src.id(), IssueSourceId::MacReports);
        // A window days away neither opens the file nor returns it.
        assert!(src
            .read(day.plus(10 * 86_400_000), day.plus(11 * 86_400_000))
            .unwrap()
            .issues
            .is_empty());
        assert!(src
            .read(day.minus(11 * 86_400_000), day.minus(10 * 86_400_000))
            .unwrap()
            .issues
            .is_empty());
        // The report's own time decides inside the slack: a window just after it finds nothing.
        assert!(src.read(day.plus(120_000), day.plus(240_000)).unwrap().issues.is_empty());
        let missing = MacReports::new(dir.path().join("nope"));
        assert_eq!(
            missing.read(Timestamp(0), day),
            LogRead::of(vec![], Timestamp(0), Begins::At(day.minus(KEPT)))
        );
        // One that is there and can't be understood is said. One of another day is none of this time.
        let broken = dir.path().join("b-2026-10-22-204857.ips");
        std::fs::write(&broken, "half").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&broken)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        let part = src.read(day.minus(60_000), day.plus(60_000)).unwrap();
        assert_eq!(part.issues.len(), 1);
        assert_eq!(part.missing.as_deref(), Some("One crash report could not be understood."));
        assert_eq!(
            src.read(day.plus(10 * 86_400_000), day.plus(11 * 86_400_000)).unwrap().missing,
            None
        );
    }

    /// macOS moves a report into `Retired` within a day, and removes it after about a week.
    #[test]
    fn reports_that_the_system_put_aside_are_read_too_and_older_ones_are_gone() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let day = parse_timestamp("2026-10-22T12:48:57Z").unwrap();
        let aside = dir.path().join("Retired");
        std::fs::create_dir(&aside).unwrap();
        let src = MacReports::new(dir.path().to_path_buf());
        let read = || src.read(day.minus(20 * DAY), day.plus(1000)).unwrap();
        assert_eq!(
            (read().issues.len(), read().from),
            (0, day.plus(1000).minus(KEPT)),
            "a Mac without a crash"
        );
        let report = |at: Timestamp| {
            let file = aside.join(format!("Mail-{}.hang", at.millis()));
            std::fs::write(&file, "").unwrap();
            let file = std::fs::File::options().write(true).open(file).unwrap();
            file.set_modified(SystemTime::UNIX_EPOCH + std::time::Duration::from_millis(at.millis() as u64))
                .unwrap();
        };
        report(day);
        assert_eq!((read().issues.len(), read().from), (1, day.plus(1000).minus(KEPT)));
        report(day.minus(10 * DAY));
        assert_eq!(
            (read().issues.len(), read().from),
            (2, day.minus(10 * DAY)),
            "this Mac keeps them longer"
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_folder_says_what_to_allow() {
        use std::os::unix::fs::PermissionsExt;
        let dir = paddock_testkit::private_tempdir().unwrap();
        let locked = dir.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let r = MacReports::new(locked.clone()).read(Timestamp(0), Timestamp(1));
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A privileged test runner can read anything; otherwise the reason names the setting to change.
        if let Err(e) = r {
            assert!(
                matches!(e, PlatformError::AccessDenied(ref m) if m.contains("Privacy & Security")),
                "{e}"
            );
        }
    }

    #[test]
    fn log_lines_are_classified() {
        let line = |process: &str, msg: &str| {
            serde_json::json!({
                "processImagePath": format!("/usr/bin/{process}"),
                "eventMessage": msg,
                "timestamp": "2026-10-22 20:48:57.123456+0800",
                "machTimestamp": 99
            })
            .to_string()
        };
        let bad = log_issue(&line("kernel", "AppleSMC: Previous shutdown cause: 0")).unwrap().unwrap();
        assert_eq!(bad.kind, IssueKind::BadShutdown);
        assert!(bad.title.contains("cause 0"));
        assert_eq!(
            log_issue(&line("kernel", "Previous shutdown cause: -128")).unwrap().unwrap().kind,
            IssueKind::BadShutdown
        );
        assert_eq!(
            log_issue(&line("kernel", "Previous shutdown cause: 3")).unwrap().unwrap().kind,
            IssueKind::BadShutdown
        );
        assert!(log_issue(&line("kernel", "Previous shutdown cause: 5")).unwrap().is_none());
        assert!(log_issue(&line("kernel", "Previous shutdown cause: nonsense")).unwrap().is_none());
        let mem = log_issue(&line(
            "kernel",
            "low swap: killing largest compressed process with pid 123 (Photoshop)",
        ))
        .unwrap()
        .unwrap();
        assert_eq!((mem.kind, mem.app.as_str()), (IssueKind::MemoryExhaustion, "Photoshop"));
        assert_eq!(
            log_issue(&line("kernel", "memorystatus: VM compressor space shortage"))
                .unwrap()
                .unwrap()
                .kind,
            IssueKind::MemoryExhaustion
        );
        assert_eq!(
            log_issue(&line("kernel", "disk3: I/O error.")).unwrap().unwrap().kind,
            IssueKind::DiskError
        );
        let svc = log_issue(&line("launchd", "com.example.helper[412]: Service exited with abnormal code: 78"))
            .unwrap()
            .unwrap();
        assert_eq!((svc.kind, svc.app.as_str()), (IssueKind::ServiceFailure, "com.example.helper"));
        assert!(log_issue(&line("launchd", "com.example.helper[412]: Service exited normally"))
            .unwrap()
            .is_none());
        assert!(log_issue(&line("launchd", "no colon in this one")).unwrap().is_none());
        assert!(log_issue(&line("someone", "I/O error")).unwrap().is_none());
        assert_eq!(log_issue("not json"), Err(NotARecord));
        for nothing in [r#"{"eventMessage":"x"}"#, r#"{"count":0,"finished":1}"#, ""] {
            assert_eq!(log_issue(nothing), Ok(None), "{nothing}");
        }
        let timeless = r#"{"processImagePath":"/kernel","eventMessage":"disk3: I/O error."}"#;
        assert_eq!(log_issue(timeless), Err(NotARecord), "one of the events, and nobody knows when");
        assert_eq!(bad.at.millis() % 1000, 123);
    }

    /// The folder of the system log, with a file that was made at each of these times.
    fn log_files(made: &[Timestamp]) -> paddock_testkit::PrivateTemp {
        let dir = paddock_testkit::private_tempdir().unwrap();
        for (n, at) in made.iter().enumerate() {
            let file = std::fs::File::create(dir.path().join(format!("{n:016x}.tracev3"))).unwrap();
            // A file is as old as its last change at least, so the reader takes this time on every system.
            file.set_modified(SystemTime::UNIX_EPOCH + std::time::Duration::from_millis(at.millis() as u64))
                .unwrap();
        }
        dir
    }

    /// 832: `log show` prints what is there, whatever time it was asked for.
    #[test]
    fn the_log_begins_with_its_oldest_file() {
        let t = parse_timestamp("2026-10-22T12:48:57Z").unwrap();
        let end = r#"{"count":0,"finished":1}"#.to_owned();
        let event = |ago| {
            let at = dyno_core::issues::rfc3339(t.minus(ago));
            format!(r#"{{"processImagePath":"/kernel","eventMessage":"disk3: I/O error.","timestamp":"{at}"}}"#)
        };
        let read = |files: &Path, answer: String| {
            let runner = std::sync::Arc::new(Scripted::new(vec![Ok(answer)]));
            struct Shared(std::sync::Arc<Scripted>);
            impl ToolRunner for Shared {
                fn run_tool(&self, tool: &crate::runner::Tool, t: std::time::Duration) -> Result<crate::runner::ToolOutput, PlatformError> {
                    self.0.run_tool(tool, t)
                }
            }
            let read = MacLog::new(Box::new(Shared(runner.clone())), files.into()).read(t.minus(2 * DAY), t);
            let asked = runner.calls.lock().unwrap()[0].1[2].clone();
            (read, asked)
        };
        let files = log_files(&[t.minus(3 * HOUR), t.minus(5 * HOUR), t.minus(HOUR)]);
        std::fs::write(files.path().join("other"), "").unwrap();
        let (now, asked) = read(files.path(), end.clone());
        let now = now.unwrap();
        assert_eq!((now.from, now.missing), (t.minus(5 * HOUR), None));
        assert_eq!(asked, "5h", "nothing is asked for from before it");
        // 835: the system removes the oldest file while the log is read.
        struct Removes(PathBuf);
        impl ToolRunner for Removes {
            fn run_tool(&self, _: &crate::runner::Tool, _: std::time::Duration) -> Result<crate::runner::ToolOutput, PlatformError> {
                std::fs::remove_file(&self.0).unwrap();
                Ok(crate::runner::ToolOutput {
                    ok: true,
                    stdout: r#"{"count":0,"finished":1}"#.into(),
                    error: String::new(),
                })
            }
        }
        let oldest = files.path().join(format!("{:016x}.tracev3", 1));
        let meanwhile = MacLog::new(Box::new(Removes(oldest)), files.path().into()).read(t.minus(2 * DAY), t);
        assert_eq!(meanwhile.unwrap().from, t.minus(3 * HOUR));
        // Nobody can say where it begins: with the first event that was found, or nothing was read.
        let nothing = files.path().join("nope");
        let (now, asked) = read(&nothing, event(HOUR));
        let now = now.unwrap();
        assert_eq!((now.from, asked.as_str()), (t.minus(HOUR), "48h"));
        assert!(now.missing.unwrap().contains("goes back could not be read"));
        let (now, _) = read(&nothing, end);
        assert!(matches!(now, Err(PlatformError::Failed(why)) if why.contains("goes back could not be read")));
    }

    #[test]
    fn the_log_reader_asks_for_a_niced_bounded_read_and_reports_failures() {
        let line = serde_json::json!({
            "processImagePath": "/kernel",
            "eventMessage": "disk3: I/O error.",
            "timestamp": "2026-10-22 20:48:57.000000+0800",
            "machTimestamp": 1
        })
        .to_string();
        let t = parse_timestamp("2026-10-22T12:48:57Z").unwrap();
        // An old file, so that all of the time is asked for.
        let files = log_files(&[t.minus(9 * DAY)]);
        let runner = Scripted::new(vec![
            Ok(format!("{line}\n{line}\ngarbage\n")),
            Err(PlatformError::Timeout("log did not finish within 120 s.".into())),
            Ok("{\"count\":0,\"finished\":1}\n".into()),
            Ok("log: a new form\nof two lines\n".into()),
        ]);
        let calls = std::sync::Arc::new(runner);
        struct Shared(std::sync::Arc<Scripted>);
        impl ToolRunner for Shared {
            fn run_tool(&self, tool: &crate::runner::Tool, t: std::time::Duration) -> Result<crate::runner::ToolOutput, PlatformError> {
                self.0.run_tool(tool, t)
            }
        }
        let log = MacLog::new(Box::new(Shared(calls.clone())), files.path().into());
        let got = log.read(t.minus(3_600_000), t.plus(1_000)).unwrap();
        assert_eq!(got.issues.len(), 1, "the same event twice is one issue");
        assert_eq!(got.missing.as_deref(), Some("1 of 3 records could not be understood."));
        assert_eq!(got.from, t.minus(3_600_000));
        let (program, args, timeout) = calls.calls.lock().unwrap()[0].clone();
        assert_eq!(program, "/usr/bin/log", "run at lower priority by the runner, not through nice(1)");
        assert!(args.contains(&"show".to_string()) && args.contains(&"ndjson".to_string()));
        assert!(args.iter().any(|a| a == "2h"), "{args:?}");
        assert_eq!(timeout, std::time::Duration::from_secs(60));
        let err = log.read(t.minus(3 * 86_400_000), t).unwrap_err();
        assert!(matches!(err, PlatformError::Timeout(_)));
        let (_, args, timeout) = calls.calls.lock().unwrap()[1].clone();
        assert!(args.iter().any(|a| a == "72h"), "capped at three days: {args:?}");
        assert_eq!(timeout, std::time::Duration::from_secs(120));
        let quiet = log.read(t.minus(8 * 86_400_000), t).unwrap();
        assert_eq!(
            Ok(quiet),
            LogRead::of(vec![], t.minus(3 * 86_400_000), Begins::At(Timestamp(0))),
            "it looked at three days of eight"
        );
        assert!(log.read(t.minus(1), t).is_err(), "not one line is a record");
        assert_eq!(log.id(), IssueSourceId::MacLog);
    }

    #[test]
    fn the_log_reader_reports_a_growing_count_of_records_while_it_streams() {
        use std::sync::atomic::{AtomicU64, Ordering};
        struct Count(std::sync::Mutex<Vec<u64>>, AtomicU64);
        impl ReadControl for Count {
            fn cancelled(&self) -> bool {
                false
            }
            fn parsed(&self, n: u64) {
                self.0.lock().unwrap().push(n);
                self.1.store(n, Ordering::SeqCst);
            }
            fn on_cancel(&self, _: Box<dyn Fn() + Send + Sync>) -> Box<dyn Send> {
                Box::new(())
            }
        }
        let t = parse_timestamp("2026-10-22T12:48:57Z").unwrap();
        let text = (0..200)
            .map(|i| format!("{{\"eventMessage\":\"noise {i}\"}}\n"))
            .collect::<String>();
        struct One(String);
        impl ToolRunner for One {
            fn run_tool(&self, _: &crate::runner::Tool, _: std::time::Duration) -> Result<crate::runner::ToolOutput, PlatformError> {
                Ok(crate::runner::ToolOutput {
                    ok: true,
                    stdout: self.0.clone(),
                    error: String::new(),
                })
            }
        }
        let control = Count(Default::default(), AtomicU64::new(0));
        let got = MacLog::new(Box::new(One(text)), log_files(&[Timestamp(0)]).path().into())
            .read_controlled(t.minus(3_600_000), t, &control)
            .unwrap();
        assert!(got.issues.is_empty());
        let seen = control.0.lock().unwrap().clone();
        assert_eq!(seen.first(), Some(&1), "a count from the very first record");
        assert!(seen.len() >= 4, "{seen:?}");
        assert!(seen.windows(2).all(|w| w[0] <= w[1]), "never backwards: {seen:?}");
        assert_eq!(seen.last(), Some(&200));
        assert!(MacLog::new(Box::new(One(String::new())), PathBuf::new()).controllable());
    }
}
