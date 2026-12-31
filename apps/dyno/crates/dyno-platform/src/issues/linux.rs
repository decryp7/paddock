//! Linux: the systemd journal (`journalctl`, kernel and service messages matched by a curated pattern) and
//! `coredumpctl` (crashes with a core dump). Both are read-only and run with timeouts. A machine without systemd, or a
//! user who may not read the journal, gets an "unavailable: reason" entry that says what would help.

use super::{hours_back, timeout_for, ToolRunner};
use crate::runner::{tool, Stoppable, ToolOutput};
use dyno_core::grouping::file_name;
use dyno_core::issues::{
    kind_for_signal, why_unread, Begins, Issue, IssueKind, IssueSource, IssueSourceId, LogRead, NoControl, ReadControl,
};
use dyno_core::metrics::not_understood;
use dyno_core::ports::PlatformError;
use dyno_core::time::{Timestamp, HOUR};
use std::time::Duration;

/// How far back the journal is read, and the list of core dumps, in hours.
const JOURNAL_HOURS: u32 = 24 * 14;
const COREDUMP_HOURS: u32 = 24 * 30;
/// Most records asked of the journal: the newest.
const MAX_RECORDS: usize = 2_000;

/// The journal messages worth a look (an extended regular expression for `journalctl --grep`, which uses PCRE2).
pub const JOURNAL_PATTERN: &str = "Out of memory|oom-kill|Killed process|I/O error|EXT4-fs error|BTRFS error|XFS .*(corruption|error)|Machine check|Hardware Error|temperature above threshold|thermal throttling|Failed to start|Failed with result|Main process exited, code=(dumped|killed)|uncleanly shut down|NVRM: Xid|GPU HANG|ring .* timeout";

/// What a journal message means, with the app or unit it names. Pure.
pub fn classify(message: &str, unit: &str) -> Option<(IssueKind, String, String)> {
    let m = message;
    let has = |needles: &[&str]| needles.iter().any(|n| m.contains(n));
    if has(&["Out of memory", "oom-kill", "Killed process"]) {
        let app = m
            .split("Killed process")
            .nth(1)
            .and_then(|r| r.split_once('(').and_then(|(_, x)| x.split(')').next()))
            .or_else(|| m.split("task=").nth(1).and_then(|r| r.split(',').next()))
            .unwrap_or("")
            .to_string();
        return Some((
            IssueKind::MemoryExhaustion,
            app,
            "The system ran out of memory and ended a program".into(),
        ));
    }
    if has(&["I/O error", "EXT4-fs error", "BTRFS error"]) || (m.contains("XFS") && has(&["corruption", "error"])) {
        return Some((
            IssueKind::DiskError,
            String::new(),
            "A disk or file system reported an error".into(),
        ));
    }
    if has(&["Machine check", "Hardware Error"]) {
        return Some((IssueKind::MemoryError, String::new(), "The hardware reported an error".into()));
    }
    if has(&["temperature above threshold", "thermal throttling"]) {
        return Some((
            IssueKind::Overheating,
            String::new(),
            "The processor got hot and slowed down".into(),
        ));
    }
    if m.contains("uncleanly shut down") {
        return Some((IssueKind::BadShutdown, String::new(), "The system did not shut down cleanly".into()));
    }
    if has(&["NVRM: Xid", "GPU HANG", "timeout"]) && has(&["NVRM: Xid", "GPU HANG", "ring "]) {
        return Some((
            IssueKind::DriverFailure,
            String::new(),
            "The graphics driver had to be reset".into(),
        ));
    }
    if has(&["Failed to start", "Failed with result", "Main process exited, code="]) {
        let app = if unit.is_empty() { unit_in_message(m) } else { unit.to_string() };
        let title = if app.is_empty() {
            "A service failed".to_string()
        } else {
            format!("{app} failed")
        };
        return Some((IssueKind::ServiceFailure, app, title));
    }
    None
}

fn unit_in_message(m: &str) -> String {
    if let Some(r) = m.strip_prefix("Failed to start ") {
        return r.trim_end_matches('.').to_string();
    }
    m.split_whitespace()
        .find(|w| w.ends_with(".service") || w.ends_with(".service:"))
        .map(|w| w.trim_end_matches(':').to_string())
        .unwrap_or_default()
}

/// What stands in one record of the journal.
#[derive(Debug, PartialEq, Eq)]
pub struct Record {
    /// When it was written.
    pub at: Timestamp,
    /// The issue it tells of, when Dyno knows what the message means.
    pub issue: Option<Issue>,
}

/// One `journalctl -o json` line. `None`: it is no record, or it has no message: `journalctl` leaves a very long one out. Pure.
pub fn journal_record(line: &str) -> Option<Record> {
    // conformance: dropped-error — the caller counts the lines that are no record, and says how many
    let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let at = Timestamp(v.get("__REALTIME_TIMESTAMP")?.as_str()?.parse::<i64>().ok()? / 1000);
    let message = match v.get("MESSAGE")? {
        serde_json::Value::String(text) => text.clone(),
        // The bytes of a message that is not all text.
        serde_json::Value::Array(bytes) => {
            let bytes: Option<Vec<u8>> = bytes.iter().map(|b| b.as_u64().and_then(|b| u8::try_from(b).ok())).collect();
            String::from_utf8_lossy(&bytes?).into_owned()
        }
        _ => return None,
    };
    let unit = v
        .get("UNIT")
        .or_else(|| v.get("_SYSTEMD_UNIT"))
        .and_then(|u| u.as_str())
        .unwrap_or("");
    let cursor = v.get("__CURSOR").and_then(|c| c.as_str()).unwrap_or("");
    let issue =
        classify(&message, unit).map(|(kind, app, title)| Issue::new(IssueSourceId::Journal, at, kind, &app, &title, &message, cursor));
    Some(Record { at, issue })
}

/// What a tool of systemd says of its rights and its files before it answers, in the first line of its error output.
enum Journals {
    /// Nothing.
    AllRead,
    /// Some messages are not in the answer, and why.
    PartRead(String),
}

/// # Errors
/// There is no journal, or this account may read none of it.
fn journals(said: &str) -> Result<Journals, PlatformError> {
    let rights = "Add your account to the systemd-journal group (log out and in again), then read again.";
    if said.contains("No journal files were found") {
        return Err(PlatformError::Unsupported("This system keeps no journal.".into()));
    }
    if said.contains("due to insufficient permissions") {
        return Err(PlatformError::AccessDenied(format!(
            "Your account may not read the system journal. {rights}"
        )));
    }
    if said.contains("currently not seeing messages from") {
        return Ok(Journals::PartRead(format!("Your account sees only its own messages. {rights}")));
    }
    // One damaged file of many: "Journal file ... corrupted, ignoring file."
    if said.contains("ignoring file") {
        return Ok(Journals::PartRead(
            "A file of the journal could not be read, and what it holds is not known.".into(),
        ));
    }
    if said.trim().is_empty() || said.contains("No coredumps found") {
        return Ok(Journals::AllRead);
    }
    // "Failed to search journal ACL: ...": whether this account sees everything could not be found out.
    Ok(Journals::PartRead(format!(
        "Whether everything was read is not known: \"{}\".",
        said.trim()
    )))
}

/// What `journalctl` says of the files that it can read: what is missing of them, and where they begin. Its other answers say neither: a time
/// that the journal doesn't have any more looks like a quiet one, and with `-o json` it keeps quiet about messages that this account may not
/// see (systemd, `journalctl.c`: that output sets `arg_quiet`).
fn about_files(runner: &dyn ToolRunner) -> Result<(Option<String>, Begins), PlatformError> {
    let about = runner.run_tool(&tool("journalctl", &["--no-pager", "--header"]), Duration::from_secs(60))?;
    match journals(&about.error)? {
        _ if !about.ok => Err(failed("journalctl", &about)),
        Journals::PartRead(why) => Ok((Some(why), files_begin(&about.stdout))),
        Journals::AllRead => Ok((None, files_begin(&about.stdout))),
    }
}

/// Where the journal begins, from `journalctl --header`: with the first message of the oldest file of the system. An account that sees only
/// its own messages has files of its own. Each file has the lines `File path: <path>` and `Head realtime timestamp: <words> (<hexadecimal
/// microseconds>)`, the number 0 when it is empty (systemd v249 and v255, `journal_file_print_header`). Pure.
pub fn files_begin(header: &str) -> Begins {
    let mut is_of_system = false;
    let mut oldest: [Option<i64>; 2] = [None, None];
    for line in header.lines() {
        if let Some(path) = line.trim().strip_prefix("File path: ") {
            is_of_system = file_name(path).starts_with("system");
        } else if let Some(at) = line.trim().strip_prefix("Head realtime timestamp: ") {
            let micros = at.rsplit_once('(').and_then(|(_, hex)| hex.strip_suffix(')'));
            let Some(micros) = micros.and_then(|hex| i64::from_str_radix(hex, 16).ok()) else {
                return Begins::NotKnown(not_understood("journalctl --header"));
            };
            let oldest = &mut oldest[usize::from(!is_of_system)];
            if micros > 0 {
                *oldest = Some(oldest.map_or(micros, |old| old.min(micros)));
            }
        }
    }
    match oldest[0].or(oldest[1]) {
        Some(micros) => Begins::At(Timestamp(micros / 1000)),
        None => Begins::NotKnown("How far the journal goes back is not known: it told of no file with a message.".into()),
    }
}

/// The end of a tool that failed.
fn failed(name: &str, out: &ToolOutput) -> PlatformError {
    let why = if out.error.is_empty() { "no message" } else { out.error.as_str() };
    PlatformError::Failed(format!("{name} failed: {why}"))
}

/// The systemd journal.
pub struct Journal {
    runner: Box<dyn ToolRunner>,
}

impl Journal {
    /// A reader running `journalctl` through `runner`.
    pub fn new(runner: Box<dyn ToolRunner>) -> Journal {
        Journal { runner }
    }
}

impl IssueSource for Journal {
    fn id(&self) -> IssueSourceId {
        IssueSourceId::Journal
    }

    fn reaches_back(&self) -> i64 {
        i64::from(JOURNAL_HOURS) * HOUR
    }

    fn read(&self, since: Timestamp, until: Timestamp) -> Result<LogRead, PlatformError> {
        self.read_controlled(since, until, &NoControl)
    }

    fn controllable(&self) -> bool {
        true
    }

    fn read_controlled(&self, since: Timestamp, until: Timestamp, control: &dyn ReadControl) -> Result<LogRead, PlatformError> {
        let runner = Stoppable {
            runner: self.runner.as_ref(),
            control,
        };
        let hours = hours_back(since, until).min(JOURNAL_HOURS);
        let since = since.max(until.minus(self.reaches_back()));
        let ask = tool(
            "journalctl",
            &[
                "--no-pager",
                "-o",
                "json",
                "-n",
                &MAX_RECORDS.to_string(),
                &format!("--since=-{hours}h"),
                &format!("--grep={JOURNAL_PATTERN}"),
            ],
        );
        let out = runner.run_tool(&ask, timeout_for(hours))?;
        // No message matched: it ends with 1 and says nothing, or only that a file is damaged.
        let nothing_matched = out.stdout.trim().is_empty() && (out.error.is_empty() || out.error.contains("ignoring file"));
        if !out.ok && !nothing_matched {
            journals(&out.error)?;
            return Err(failed("journalctl", &out));
        }
        let lines: Vec<&str> = out.stdout.lines().filter(|l| !l.trim().is_empty()).collect();
        let records: Vec<Record> = lines.iter().filter_map(|l| journal_record(l)).collect();
        let unread = lines.len() - records.len();
        control.parsed(records.len() as u64);
        // Asked behind the read: meanwhile the system may have removed the oldest file. It tells too whether this account sees all of it.
        let (mut missing, begins) = about_files(&runner)?;
        if unread > 0 {
            log::warn!(Records = lines.len(), Unread = unread; "records of the journal could not be understood");
            if records.is_empty() {
                return Err(PlatformError::Failed(not_understood("journalctl")));
            }
            missing.get_or_insert(format!("{unread} of {} records could not be understood.", lines.len()));
        }
        // As many as were asked for: older ones were left out.
        let oldest = records.iter().map(|r| r.at).min().filter(|_| lines.len() >= MAX_RECORDS);
        let begins = begins.cut(oldest.map(|oldest| oldest.plus(1)));
        let issues = records
            .into_iter()
            .filter_map(|r| r.issue)
            .filter(|i| i.at >= since && i.at <= until)
            .collect();
        Ok(LogRead::of(issues, since, begins)?.without(missing))
    }
}

/// The signal's name for the numbers `coredumpctl` reports.
pub fn signal_name(n: i64) -> String {
    match n {
        4 => "SIGILL".into(),
        6 => "SIGABRT".into(),
        7 => "SIGBUS".into(),
        8 => "SIGFPE".into(),
        11 => "SIGSEGV".into(),
        n => format!("signal {n}"),
    }
}

/// `coredumpctl --json=short list` output as issues, and how many entries have no time. Pure.
///
/// # Errors
/// It is no list, or no entry of it can be read.
pub fn coredump_issues(text: &str) -> Result<(Vec<Issue>, usize), String> {
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(text.trim()) else {
        return Err(not_understood("coredumpctl"));
    };
    let issues: Vec<Issue> = items
        .iter()
        .filter_map(|v| {
            let micros = v
                .get("time")
                .and_then(|t| t.as_i64().or_else(|| t.as_str().and_then(|s| s.parse().ok())))?;
            let exe = v.get("exe").and_then(|e| e.as_str()).unwrap_or("");
            let comm = v.get("comm").and_then(|e| e.as_str()).unwrap_or("");
            let app = if exe.is_empty() { comm } else { file_name(exe) };
            let sig = v.get("sig").and_then(|s| s.as_i64()).map(signal_name).unwrap_or_default();
            let pid = v.get("pid").and_then(|p| p.as_i64()).unwrap_or(0);
            let kind = kind_for_signal(v.get("sig").and_then(|s| s.as_i64()).map(|n| n.to_string()).as_deref());
            let who = if app.is_empty() { "A program" } else { app };
            let title = if kind == IssueKind::StoppedFromOutside {
                format!("{who} was stopped from outside")
            } else {
                format!("{who} crashed")
            };
            let evidence = format!("{sig}{}{}", if exe.is_empty() { "" } else { " in " }, exe);
            Some(Issue::new(
                IssueSourceId::Coredumps,
                Timestamp(micros / 1000),
                kind,
                app,
                &title,
                evidence.trim(),
                &pid.to_string(),
            ))
        })
        .collect();
    let unread = items.len() - issues.len();
    if issues.is_empty() && unread > 0 {
        return Err(not_understood("coredumpctl"));
    }
    Ok((issues, unread))
}

/// Crashes with a core dump, through `coredumpctl`.
pub struct Coredumps {
    runner: Box<dyn ToolRunner>,
}

impl Coredumps {
    /// A reader running `coredumpctl` through `runner`.
    pub fn new(runner: Box<dyn ToolRunner>) -> Coredumps {
        Coredumps { runner }
    }
}

impl IssueSource for Coredumps {
    fn id(&self) -> IssueSourceId {
        IssueSourceId::Coredumps
    }

    fn reaches_back(&self) -> i64 {
        i64::from(COREDUMP_HOURS) * HOUR
    }

    fn read(&self, since: Timestamp, until: Timestamp) -> Result<LogRead, PlatformError> {
        self.read_controlled(since, until, &NoControl)
    }

    fn controllable(&self) -> bool {
        true
    }

    fn read_controlled(&self, since: Timestamp, until: Timestamp, control: &dyn ReadControl) -> Result<LogRead, PlatformError> {
        let runner = Stoppable {
            runner: self.runner.as_ref(),
            control,
        };
        let hours = hours_back(since, until).min(COREDUMP_HOURS);
        let since = since.max(until.minus(self.reaches_back()));
        let ask = tool(
            "coredumpctl",
            &["--no-pager", "--json=short", &format!("--since=-{hours}h"), "list"],
        );
        let out = runner.run_tool(&ask, timeout_for(hours))?;
        let mut missing = match journals(&out.error)? {
            Journals::PartRead(why) => Some(why),
            Journals::AllRead => None,
        };
        // The list is made from the journal, and goes back as far as that.
        let begins = |missing: &mut Option<String>| match about_files(&runner) {
            Ok((part, begins)) => {
                *missing = missing.take().or(part);
                begins
            }
            Err(e) => Begins::NotKnown(format!("How far the list goes back is not known: {}", why_unread(&e))),
        };
        if out.stdout.trim().is_empty() {
            // It ends with 1 and says so when there is nothing to list; only the first line is known, and that may be about the rights.
            let words = ["No coredumps found", "not seeing messages", "ignoring file"];
            return if words.iter().any(|w| out.error.contains(w)) {
                let begins = begins(&mut missing);
                Ok(LogRead::of(Vec::new(), since, begins)?.without(missing))
            } else {
                Err(failed("coredumpctl", &out))
            };
        }
        if !out.ok {
            return Err(failed("coredumpctl", &out));
        }
        let (issues, unread) = coredump_issues(&out.stdout).map_err(PlatformError::Failed)?;
        control.parsed(issues.len() as u64);
        if unread > 0 {
            missing.get_or_insert(format!("{unread} of {} core dumps could not be understood.", issues.len() + unread));
        }
        let issues = issues.into_iter().filter(|i| i.at >= since && i.at <= until).collect();
        let begins = begins(&mut missing);
        Ok(LogRead::of(issues, since, begins)?.without(missing))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::Tool;
    use std::sync::{Arc, Mutex};

    fn entry(msg: &str, micros: i64, unit: Option<&str>) -> String {
        let mut v = serde_json::json!({"MESSAGE": msg, "__REALTIME_TIMESTAMP": micros.to_string(), "__CURSOR": format!("c{micros}")});
        if let Some(u) = unit {
            v["UNIT"] = u.into();
        }
        v.to_string()
    }

    #[test]
    fn the_tools_of_both_readers_hear_the_cancel() {
        let now = Timestamp(100 * HOUR);
        crate::issues::testing::hears_the_cancel(|runner| Box::new(Journal::new(runner)), now);
        crate::issues::testing::hears_the_cancel(|runner| Box::new(Coredumps::new(runner)), now);
    }

    #[test]
    fn journal_messages_are_classified() {
        let c = |m: &str| classify(m, "");
        let oom = c("Out of memory: Killed process 4242 (firefox) total-vm:1kB").unwrap();
        assert_eq!((oom.0, oom.1.as_str()), (IssueKind::MemoryExhaustion, "firefox"));
        let cg = c("oom-kill:constraint=CONSTRAINT_NONE,nodemask=(null),cpuset=/,task=java,pid=1").unwrap();
        assert_eq!(cg.1, "java");
        assert_eq!(
            c("blk_update_request: I/O error, dev sda, sector 1").unwrap().0,
            IssueKind::DiskError
        );
        assert_eq!(c("EXT4-fs error (device sda1): ext4_lookup").unwrap().0, IssueKind::DiskError);
        assert_eq!(c("XFS (sdb1): Metadata corruption detected").unwrap().0, IssueKind::DiskError);
        assert_eq!(
            c("mce: [Hardware Error]: Machine check events logged").unwrap().0,
            IssueKind::MemoryError
        );
        assert_eq!(
            c("CPU0: Core temperature above threshold, cpu clock throttled").unwrap().0,
            IssueKind::Overheating
        );
        assert_eq!(
            c("systemd-journald[1]: File /var/log/journal/x/system.journal corrupted or uncleanly shut down, renaming")
                .unwrap()
                .0,
            IssueKind::BadShutdown
        );
        assert_eq!(
            c("NVRM: Xid (PCI:0000:01:00): 79, GPU has fallen off the bus").unwrap().0,
            IssueKind::DriverFailure
        );
        assert_eq!(
            c("amdgpu 0000:03:00.0: ring gfx timeout, signaled seq=1").unwrap().0,
            IssueKind::DriverFailure
        );
        let svc = classify("foo.service: Failed with result 'exit-code'.", "foo.service").unwrap();
        assert_eq!(
            (svc.0, svc.1.as_str(), svc.2.as_str()),
            (IssueKind::ServiceFailure, "foo.service", "foo.service failed")
        );
        assert_eq!(c("Failed to start Foo Daemon.").unwrap().1, "Foo Daemon");
        assert_eq!(
            c("bar.service: Main process exited, code=dumped, status=11/SEGV").unwrap().1,
            "bar.service"
        );
        assert_eq!(c("Failed with result").unwrap().2, "A service failed");
        assert!(c("everything is fine").is_none());
        assert!(c("a timeout somewhere").is_none());
    }

    #[test]
    fn journal_lines() {
        let record = journal_record(&entry("blk_update_request: I/O error, dev sda", 1_761_127_872_123_456, None)).unwrap();
        assert_eq!(record.at, Timestamp(1_761_127_872_123));
        let i = record.issue.unwrap();
        assert_eq!((i.at, i.source), (record.at, IssueSourceId::Journal));
        let bytes = r#"{"MESSAGE":[73,47,79,32,101,114,114,111,114,255],"__REALTIME_TIMESTAMP":"1"}"#;
        assert_eq!(journal_record(bytes).unwrap().issue.unwrap().kind, IssueKind::DiskError);
        let other = journal_record(&entry("all is well", 5_000, None)).unwrap();
        assert_eq!((other.at, other.issue), (Timestamp(5), None));
        // A message over 4096 bytes is null.
        for unread in [
            "nope",
            r#"{"MESSAGE":"I/O error"}"#,
            r#"{"MESSAGE":null,"__REALTIME_TIMESTAMP":"1"}"#,
            r#"{"MESSAGE":[1,"x"],"__REALTIME_TIMESTAMP":"1"}"#,
        ] {
            assert_eq!(journal_record(unread), None, "{unread}");
        }
        let unit = journal_record(&entry("x.service: Failed with result 'exit-code'.", 5_000, Some("x.service"))).unwrap();
        assert_eq!(unit.issue.unwrap().app, "x.service");
    }

    #[test]
    fn coredumps() {
        let json = r#"[{"time":1761127872123456,"pid":77,"uid":1000,"gid":1000,"sig":11,"corefile":"present","exe":"/usr/bin/foo","size":1},{"time":"1761127872999000","sig":6,"comm":"bar"},{"nope":1}]"#;
        let (list, unread) = coredump_issues(json).unwrap();
        assert_eq!((list.len(), unread), (2, 1));
        assert_eq!((list[0].app.as_str(), list[0].kind), ("foo", IssueKind::AppCrash));
        assert_eq!(list[0].evidence, "SIGSEGV in /usr/bin/foo");
        assert_eq!(list[1].app, "bar");
        assert_eq!(list[1].evidence, "SIGABRT");
        for unread in ["not json", "{}", r#"[{"nope":1}]"#] {
            assert!(coredump_issues(unread).is_err(), "{unread}");
        }
        assert_eq!(coredump_issues("[]"), Ok((vec![], 0)));
        // A core dump from a signal others send is not a crash; the numbers coredumpctl reports are the signal's.
        let (ended, _) =
            coredump_issues(r#"[{"time":5000000,"pid":9,"sig":15,"exe":"/usr/bin/foo"},{"time":6000000,"pid":10,"sig":9,"comm":"bar"}]"#)
                .unwrap();
        assert!(ended.iter().all(|i| i.kind == IssueKind::StoppedFromOutside), "{ended:?}");
        assert_eq!(ended[0].title, "foo was stopped from outside");
        assert_eq!(signal_name(7), "SIGBUS");
        assert_eq!(signal_name(99), "signal 99");
        assert_eq!(signal_name(4), "SIGILL");
        assert_eq!(signal_name(8), "SIGFPE");
    }

    const HINT: &str = "Hint: You are currently not seeing messages from other users and the system.";

    /// Answers with these one after the other, and keeps what it was asked.
    #[derive(Clone)]
    struct Says(Arc<Mutex<Vec<ToolOutput>>>, Arc<Mutex<Vec<Tool>>>);

    impl ToolRunner for Says {
        fn run_tool(&self, tool: &Tool, _: Duration) -> Result<ToolOutput, PlatformError> {
            self.1.lock().unwrap().push(tool.clone());
            Ok(self.0.lock().unwrap().remove(0))
        }
    }

    /// `(ends with 0, output, first line of the error output)` per call.
    fn says(answers: &[(bool, &str, &str)]) -> Says {
        let answers = answers.iter().map(|(ok, stdout, error)| ToolOutput {
            ok: *ok,
            stdout: (*stdout).into(),
            error: (*error).into(),
        });
        Says(Arc::new(Mutex::new(answers.collect())), Arc::default())
    }

    const T: Timestamp = Timestamp(1_761_127_872_123);
    /// The lines of `journalctl --header` that count, as systemd v249 and v255 print them for each file. The first message of the system's
    /// oldest file is of 1 October 2025, 00:00 UTC, before all that is asked for here.
    const FILES: &str = "File path: /var/log/journal/0a/user-1000.journal\nState: ONLINE\nHead realtime timestamp: Mon 2025-09-01 00:00:00 UTC (63db20d7c8000)\n\nFile path: /var/log/journal/0a/system.journal\nState: ONLINE\nHead realtime timestamp: Mon 2025-10-20 00:00:00 UTC (6418bc3b5e000)\n\nFile path: /var/log/journal/0a/system@00-1.journal\nState: ARCHIVED\nHead realtime timestamp: Wed 2025-10-01 00:00:00 UTC (6400d8cb9c000)\nTail realtime timestamp: Mon 2025-10-20 00:00:00 UTC (6418bc3b5e000)\n";
    /// This account may read every file.
    const ALL: (bool, &str, &str) = (true, FILES, "");

    #[test]
    fn the_journal_reader_keeps_the_window_and_asks_for_the_rights() {
        let line = entry("blk_update_request: I/O error, dev sda", 1_761_127_872_123_456, None);
        let twice = format!("{line}\n{line}\n");
        let runner = says(&[(true, &twice, ""), ALL, (true, line.as_str(), ""), ALL]);
        let j = Journal::new(Box::new(runner.clone()));
        let read = j.read(T.minus(3_000_000), T.plus(1000)).unwrap();
        assert_eq!((read.issues.len(), read.from, read.missing), (1, T.minus(3_000_000), None));
        assert!(j.read(T.plus(10_000), T.plus(20_000)).unwrap().issues.is_empty());
        let asked = runner.1.lock().unwrap();
        // With `-o json` it wouldn't say what it leaves out.
        assert_eq!(asked[1].args, ["--no-pager", "--header"], "behind the read: 835");
        assert!(
            asked[0].args.iter().any(|a| a.starts_with("--grep=")) && asked[0].args.contains(&"--since=-1h".to_string()),
            "{asked:?}"
        );
        assert_eq!(j.id(), IssueSourceId::Journal);
    }

    #[test]
    fn a_journal_without_a_problem_was_read() {
        // CI run 14796, systemd 255: `--grep` without a match ends with 1 and says nothing at all.
        let read = Journal::new(Box::new(says(&[(false, "", ""), ALL]))).read(T.minus(20 * 24 * HOUR), T);
        assert_eq!(
            read,
            LogRead::of(vec![], T.minus(14 * 24 * HOUR), Begins::At(Timestamp(0))),
            "it looked at 14 days of 20"
        );
    }

    #[test]
    fn what_the_journal_reader_could_not_see_is_said() {
        let line = entry("blk_update_request: I/O error, dev sda", 1_761_127_872_123_456, None);
        let long = format!("{line}\n{}", r#"{"MESSAGE":null,"__REALTIME_TIMESTAMP":"1761127872123456"}"#);
        let damaged = "Journal file /var/log/journal/x/system.journal corrupted, ignoring file.";
        for (answers, issues, missing) in [
            ([(true, line.as_str(), ""), (true, FILES, HINT)], 1, "sees only its own messages"),
            ([(false, "", ""), (true, FILES, HINT)], 0, "systemd-journal group"),
            ([(true, line.as_str(), damaged), (true, FILES, damaged)], 1, "could not be read"),
            ([(false, "", damaged), (true, FILES, damaged)], 0, "could not be read"),
            (
                [
                    (true, line.as_str(), ""),
                    (true, FILES, "Failed to search journal ACL: No such file or directory"),
                ],
                1,
                "Whether everything was read is not known",
            ),
            ([(true, long.as_str(), ""), ALL], 1, "1 of 2 records could not be understood"),
        ] {
            let read = Journal::new(Box::new(says(&answers))).read(T.minus(1000), T).unwrap();
            assert_eq!(read.issues.len(), issues, "{answers:?}");
            assert!(read.missing.as_ref().is_some_and(|m| m.contains(missing)), "{read:?}");
        }
        let none = (true, "-- No entries --", "No journal files were found.");
        let refused = (false, "", "No journal files were opened due to insufficient permissions.");
        for (answers, why) in [
            (vec![none, none], "keeps no journal"),
            (vec![refused], "may not read the system journal"),
            (vec![(false, "", "Failed to open files")], "Failed to open files"),
            (vec![(false, "", "Failed to seek")], "Failed to seek"),
            (vec![(true, "a new form", ""), ALL], "does not understand"),
        ] {
            let e = Journal::new(Box::new(says(&answers))).read(T.minus(1000), T).unwrap_err();
            assert!(e.to_string().contains(why), "{e}");
        }
    }

    /// 832: the journal removes its oldest files, and an answer doesn't show it.
    #[test]
    fn the_journal_begins_with_the_first_message_of_the_systems_oldest_file() {
        let at = |header: &str| match files_begin(header) {
            Begins::At(at) => Ok(at.millis()),
            Begins::NotKnown(why) => Err(why),
        };
        let oldest = i64::from_str_radix("6400d8cb9c000", 16).unwrap() / 1000;
        assert_eq!(at(FILES), Ok(oldest), "not the file of one account");
        let own = "File path: /x/user-1000.journal\nHead realtime timestamp: a day (2710)\n";
        assert_eq!(at(own), Ok(10), "all that this account may see");
        let empty = "File path: /x/system.journal\nHead realtime timestamp:  ---  (0)\n";
        assert_eq!(at(&format!("{own}{empty}")), Ok(10));
        for nothing in ["", empty] {
            assert!(at(nothing).unwrap_err().contains("goes back is not known"));
        }
        assert!(at("File path: /x/system.journal\nHead realtime timestamp: yesterday\n").is_err());

        let line = entry("blk_update_request: I/O error, dev sda", 1_761_127_872_123_456, None);
        let began = format!(
            "File path: /x/system.journal\nHead realtime timestamp: a day ({:x})\n",
            (T.millis() - 500) * 1000
        );
        let began = (true, began.as_str(), "");
        let journal = |answers: &[(bool, &str, &str)]| Journal::new(Box::new(says(answers))).read(T.minus(HOUR), T);
        assert_eq!(journal(&[(false, "", ""), began]).unwrap().from, T.minus(500));
        let unknown = (true, "", "");
        let found = journal(&[(true, line.as_str(), ""), unknown]).unwrap();
        assert_eq!((found.from, found.missing.is_some()), (T, true), "from the first that was found");
        assert!(journal(&[(false, "", ""), unknown]).is_err(), "nothing was read");

        let none = (false, "", "No coredumps found.");
        let dumps = |answers: &[(bool, &str, &str)]| Coredumps::new(Box::new(says(answers))).read(T.minus(HOUR), T);
        assert_eq!(dumps(&[none, began]).unwrap().from, T.minus(500), "the list is of the journal");
        let refused = (false, "", "No journal files were opened due to insufficient permissions.");
        assert!(dumps(&[none, refused]).is_err(), "nobody knows how far it goes back");
    }

    #[test]
    fn a_full_answer_of_the_journal_covers_a_shorter_time() {
        let lines: Vec<String> = (0..MAX_RECORDS as i64)
            .map(|n| entry("all is well", (T.millis() - n) * 1000, None))
            .collect();
        let read = Journal::new(Box::new(says(&[(true, &lines.join("\n"), ""), ALL])))
            .read(T.minus(HOUR), T)
            .unwrap();
        assert_eq!(
            read.from,
            T.minus(MAX_RECORDS as i64 - 2),
            "what is as old as the oldest may be incomplete"
        );
    }

    #[test]
    fn the_coredump_reader_knows_nothing_to_list_from_nothing_read() {
        let json = r#"[{"time":1761127872123456,"pid":77,"sig":11,"exe":"/usr/bin/foo"}]"#;
        let some_unread = r#"[{"time":1761127872123456,"pid":77,"sig":11,"exe":"/usr/bin/foo"},{}]"#;
        for (answer, issues, missing) in [
            ((true, json, ""), 1, None),
            ((false, "", "No coredumps found."), 0, None),
            ((false, "", HINT), 0, Some("sees only its own")),
            ((true, json, HINT), 1, Some("sees only its own")),
            ((true, some_unread, ""), 1, Some("1 of 2 core dumps")),
        ] {
            let read = Coredumps::new(Box::new(says(&[answer, ALL])))
                .read(T.minus(1000), T.plus(1000))
                .unwrap();
            assert_eq!(read.issues.len(), issues, "{answer:?}");
            assert_eq!(read.missing.is_some(), missing.is_some(), "{read:?}");
            assert!(missing.is_none_or(|words| read.missing.unwrap().contains(words)));
        }
        for answer in [
            (true, "", ""),
            (false, "", "Unknown option"),
            (true, "a table", ""),
            (false, "", "No journal files were found."),
        ] {
            assert!(
                Coredumps::new(Box::new(says(&[answer]))).read(T.minus(1000), T).is_err(),
                "{answer:?}"
            );
        }
        assert_eq!(Coredumps::new(Box::new(says(&[]))).id(), IssueSourceId::Coredumps);
    }
}
