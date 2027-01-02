//! Where formatted lines go: one file per process per day (`<process>.YYYY-MM-DD.log`) with a size budget, old days
//! removed, and standard output for development.

use crate::clef::{Enrichment, format_event};
use crate::clock::{Clock, now_utc};
use crate::error::lock;
use jiff::civil::Date;
use jiff::{SignedDuration, Timestamp, tz::TimeZone};
use paddock_env::{There, there};
use serde_json::Map;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// A destination for formatted lines (without the newline). Implementations must not panic and must not fail the caller:
/// a full disk or a locked file drops the line.
pub trait LineSink: Send + Sync + 'static {
    /// Writes one line.
    fn write_line(&self, level: log::Level, line: &str);
}

/// Standard output (a terminal while developing; nowhere in a GUI build).
#[derive(Debug, Clone, Copy, Default)]
pub struct StdoutSink;

impl LineSink for StdoutSink {
    fn write_line(&self, _: log::Level, line: &str) {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "a window program has no standard output, and a log that can't write has nowhere to say so"
        )]
        let _ = writeln!(std::io::stdout().lock(), "{line}");
    }
}

/// A failed open is retried at most this often (a broken disk must not make every line slow).
const RETRY_AFTER: SignedDuration = SignedDuration::from_secs(30);

/// Most bytes the daily files of one process keep in all (today's included): the oldest days go first. 30 days at a normal rate are far
/// below it; it is the bound that makes keeping a month safe.
pub const TOTAL_CAP_BYTES: u64 = 100 * 1024 * 1024;

struct State {
    day: Option<Date>,
    file: Option<File>,
    written: u64,
    warned: bool,
    failed_at: Option<Timestamp>,
    problem: Option<String>,
    dropped: u64,
    /// What went wrong around the file and does not stop it: written into it with the next line.
    notices: Vec<String>,
}

/// The daily files of one process: today's file, at most `max_bytes` a day (errors always pass, a one-time notice says
/// when the limit was reached), and the newest `keep_files` older days.
pub struct DailyFiles {
    dir: PathBuf,
    prefix: String,
    keep_files: usize,
    max_bytes: u64,
    total_cap: u64,
    clock: Arc<dyn Clock>,
    enrich: Enrichment,
    state: Mutex<State>,
}

impl DailyFiles {
    /// Files `<prefix>.<day>.log` in `dir`. Nothing is created until the first line.
    pub fn new(
        dir: &Path,
        prefix: &str,
        keep_files: u32,
        max_bytes: u64,
        clock: Arc<dyn Clock>,
        enrich: Enrichment,
    ) -> Self {
        DailyFiles {
            dir: dir.to_path_buf(),
            prefix: prefix.to_string(),
            keep_files: keep_files as usize,
            max_bytes,
            total_cap: TOTAL_CAP_BYTES,
            clock,
            enrich,
            state: Mutex::new(State {
                day: None,
                file: None,
                written: 0,
                warned: false,
                failed_at: None,
                problem: None,
                dropped: 0,
                notices: Vec::new(),
            }),
        }
    }

    /// The file lines go to today.
    pub fn active_file(&self) -> PathBuf {
        self.dir
            .join(file_name(&self.prefix, utc_date(now_utc(&*self.clock))))
    }

    /// Another total cap than [`TOTAL_CAP_BYTES`] (tests, and apps that keep less).
    pub fn with_total_cap(mut self, bytes: u64) -> Self {
        self.total_cap = bytes;
        self
    }

    /// Why the file cannot be written, in words for the user; `None` while it works.
    pub fn problem(&self) -> Option<String> {
        lock(&self.state).problem.clone()
    }

    /// Lines dropped because the file could not be written.
    pub fn dropped(&self) -> u64 {
        lock(&self.state).dropped
    }

    /// Opens (or rotates to) today's file; on failure remembers why.
    fn open_today(&self, st: &mut State, today: Date) {
        st.day = None;
        st.file = None;
        let path = self.dir.join(file_name(&self.prefix, today));
        let opened = std::fs::create_dir_all(&self.dir)
            .and_then(|()| OpenOptions::new().create(true).append(true).open(&path));
        match opened {
            Ok(f) => {
                st.notices.clear();
                st.written = match f.metadata() {
                    Ok(m) => m.len(),
                    Err(why) => {
                        st.notices.push(format!(
                            "How much was written today is not known ({why}), so the daily limit counts from now"
                        ));
                        0
                    }
                };
                st.file = Some(f);
                st.day = Some(today);
                st.warned = false;
                st.failed_at = None;
                st.problem = None;
                self.prune(today, &mut st.notices);
            }
            Err(e) => {
                st.failed_at = Some(now_utc(&*self.clock));
                st.problem = Some(format!(
                    "the log file {} cannot be written ({e}); check the folder's rights and free space",
                    path.display()
                ));
            }
        }
    }

    /// Removes the days beyond the newest `keep_files` older ones. Only this process's files are touched. What could not be done goes into
    /// `notices`: this runs inside the log, so it cannot log.
    fn prune(&self, today: Date, notices: &mut Vec<String>) {
        let mut left = Failures::default();
        let mut days: Vec<(Date, PathBuf)> = Vec::new();
        match std::fs::read_dir(&self.dir) {
            Ok(entries) => {
                for entry in entries {
                    match entry {
                        Ok(e) => days.extend(
                            parse_day(&self.prefix, &e.file_name().to_string_lossy())
                                .filter(|d| *d != today)
                                .map(|d| (d, e.path())),
                        ),
                        Err(why) => left.add("an entry of the log folder", &why),
                    }
                }
            }
            Err(why) => left.add("the log folder", &why),
        }
        days.sort_by_key(|d| std::cmp::Reverse(d.0));
        let (kept, old) = days.split_at(self.keep_files.min(days.len()));
        for (_, path) in old {
            left.remove(path);
        }
        // The total cap: today's file counts, then the newest older days while they fit; the rest go, oldest first. One
        // busy day (Debug) can take at most its daily budget, so it can never push out more than that.
        let mut total = left.size(&self.dir.join(file_name(&self.prefix, today)));
        for (_, path) in kept {
            total += left.size(path);
            if total > self.total_cap {
                left.remove(path);
            }
        }
        notices.extend(left.notice());
    }
}

/// What the clean-up of old days could not do: the first cause and how many there were.
#[derive(Default)]
struct Failures {
    first: Option<String>,
    count: usize,
}

impl Failures {
    fn add(&mut self, what: &str, why: &std::io::Error) {
        self.count += 1;
        self.first.get_or_insert_with(|| format!("{what}: {why}"));
    }

    fn add_file(&mut self, path: &Path, why: &std::io::Error) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        self.add(&name, why);
    }

    fn remove(&mut self, path: &Path) {
        if let There::NotKnown(why) = there(std::fs::remove_file(path)) {
            self.add_file(path, &why);
        }
    }

    /// The size of a file; one that went meanwhile takes no room, and one that can't be looked at is counted as none and said.
    fn size(&mut self, path: &Path) -> u64 {
        match there(path.metadata()) {
            There::Yes(m) => m.len(),
            There::No => 0,
            There::NotKnown(why) => {
                self.add_file(path, &why);
                0
            }
        }
    }

    fn notice(self) -> Option<String> {
        let first = self.first?;
        let more = match self.count {
            1 => String::new(),
            n => format!(" (and {} more)", n - 1),
        };
        Some(format!(
            "Old log files may stay longer than set, because they could not be read or removed: {first}{more}"
        ))
    }
}

impl LineSink for DailyFiles {
    fn write_line(&self, level: log::Level, line: &str) {
        let now = now_utc(&*self.clock);
        let today = utc_date(now);
        let mut st = lock(&self.state);
        if st.day != Some(today) {
            let retry_ok = st
                .failed_at
                .is_none_or(|t| now.duration_since(t) >= RETRY_AFTER || now < t);
            if retry_ok {
                self.open_today(&mut st, today);
            }
        }
        if st.file.is_none() {
            st.dropped += 1;
            return;
        }
        let len = line.len() as u64 + 1;
        // Once the budget is reached, only errors pass for the rest of the day, also a shorter line that would still fit.
        // Debug and Trace may use only half of the day's budget, so a Debug session cannot crowd out the day's Info, Warn and Error
        // lines (which is what a bug report is read from).
        let budget = if level > log::Level::Info {
            self.max_bytes / 2
        } else {
            self.max_bytes
        };
        let full_ok = !st.warned && st.written + len <= self.max_bytes;
        let admitted = level == log::Level::Error || (full_ok && st.written + len <= budget);
        let mut out = String::new();
        let mut say = |notice: &str| {
            out.push_str(&format_event(
                now,
                log::Level::Warn,
                "paddock_log",
                notice,
                Map::new(),
                &self.enrich,
            ));
            out.push('\n');
        };
        for notice in std::mem::take(&mut st.notices) {
            say(&notice);
        }
        // The one-time notice is for the day's whole budget; a Debug line over its half is dropped without ending the day for the rest.
        if !admitted && !full_ok && !st.warned {
            st.warned = true;
            say(&format!(
                "The log reached its daily limit of {} MB; only errors are written until tomorrow",
                self.max_bytes / (1024 * 1024)
            ));
        }
        if admitted {
            out.push_str(line);
            out.push('\n');
        }
        if out.is_empty() {
            return;
        }
        let written = match st.file.as_mut() {
            Some(file) => file.write_all(out.as_bytes()),
            None => Err(std::io::Error::other("no file is open")),
        };
        if let Err(why) = written {
            // A full disk or a vanished folder: drop the line, and reopen on the next one.
            st.dropped += 1;
            st.day = None;
            st.failed_at = Some(now);
            st.problem = Some(format!(
                "writing to the log file in {} failed ({why}); check free space and the folder's rights",
                self.dir.display()
            ));
        } else {
            st.written += out.len() as u64;
        }
    }
}

/// The UTC calendar day of a stamp (the day a file is named for).
fn utc_date(ts: Timestamp) -> Date {
    ts.to_zoned(TimeZone::UTC).date()
}

/// The file in `dir` that the process with this prefix writes to today. For whoever reads the logs and doesn't write them, such as a
/// report that is made from the command line; the writer asks [`LogHandle::active_file`](crate::LogHandle::active_file).
pub fn today_file(dir: &Path, prefix: &str) -> PathBuf {
    dir.join(file_name(
        prefix,
        utc_date(now_utc(&crate::clock::SystemClock)),
    ))
}

fn file_name(prefix: &str, day: Date) -> String {
    format!("{prefix}.{}.log", day.strftime("%Y-%m-%d"))
}

/// The day of a file named `<prefix>.<day>.log`; other files, and other prefixes (`app` vs `app-server`), give `None`.
fn parse_day(prefix: &str, name: &str) -> Option<Date> {
    let rest = name
        .strip_prefix(prefix)?
        .strip_prefix('.')?
        .strip_suffix(".log")?;
    // conformance: dropped-error — a name with no day in it is somebody else's file, which is what `None` says
    Date::strptime("%Y-%m-%d", rest).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clef::test_enrichment;
    use crate::clock::FakeClock;
    use std::time::Duration;

    fn clock() -> Arc<FakeClock> {
        Arc::new(FakeClock::at_wall(
            "2026-10-20T09:00:00Z".parse::<Timestamp>().unwrap().into(),
        ))
    }

    fn files(dir: &Path, keep: u32, max: u64, c: &Arc<FakeClock>) -> DailyFiles {
        DailyFiles::new(dir, "demo", keep, max, c.clone(), test_enrichment())
    }

    #[test]
    fn debug_lines_stop_at_half_the_days_budget_and_info_still_fits() {
        let t = tempfile::tempdir().unwrap();
        let c = clock();
        let f = files(t.path(), 3, 1000, &c);
        for _ in 0..100 {
            f.write_line(log::Level::Debug, &"d".repeat(49));
        }
        let after_debug = std::fs::metadata(f.active_file()).unwrap().len();
        assert!(
            after_debug <= 500,
            "debug stays within half the budget: {after_debug}"
        );
        f.write_line(log::Level::Info, "info still lands");
        f.write_line(log::Level::Warn, "so does a warning");
        let text = std::fs::read_to_string(f.active_file()).unwrap();
        assert!(
            text.contains("info still lands") && text.contains("so does a warning"),
            "{text}"
        );
        assert!(
            !text.contains("daily limit"),
            "debug alone did not use the budget up"
        );
    }

    #[test]
    fn the_total_cap_removes_the_oldest_days_first_and_never_today() {
        let t = tempfile::tempdir().unwrap();
        let c = clock();
        for day in 1..=5 {
            std::fs::write(
                t.path().join(format!("demo.2026-10-{:02}.log", 10 + day)),
                "x".repeat(100),
            )
            .unwrap();
        }
        // 30 days kept by count, but only about 250 bytes in all: today's file plus the newest older days that fit.
        let f = files(t.path(), 30, 1 << 20, &c).with_total_cap(250);
        f.write_line(log::Level::Info, "today");
        let mut names: Vec<String> = std::fs::read_dir(t.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "demo.2026-10-14.log",
                "demo.2026-10-15.log",
                "demo.2026-10-20.log"
            ],
            "{names:?}"
        );
    }

    #[test]
    fn writes_to_the_days_file_and_names_it() {
        let t = tempfile::tempdir().unwrap();
        let c = clock();
        let f = files(t.path(), 3, 1 << 20, &c);
        f.write_line(log::Level::Info, "one");
        f.write_line(log::Level::Info, "two");
        assert_eq!(f.active_file(), t.path().join("demo.2026-10-20.log"));
        assert_eq!(
            std::fs::read_to_string(f.active_file()).unwrap(),
            "one\ntwo\n"
        );
        assert_eq!(f.problem(), None);
    }

    #[test]
    fn a_new_day_starts_a_new_file_and_old_days_are_removed() {
        let t = tempfile::tempdir().unwrap();
        let c = clock();
        let f = files(t.path(), 2, 1 << 20, &c);
        // Files of other processes and unrelated files are never touched.
        std::fs::write(t.path().join("demo-server.2020-01-01.log"), "other process").unwrap();
        std::fs::write(t.path().join("notes.txt"), "mine").unwrap();
        for _ in 0..5 {
            f.write_line(log::Level::Info, "day");
            c.advance(Duration::from_secs(86_400));
        }
        f.write_line(log::Level::Info, "today");
        let mut names: Vec<String> = std::fs::read_dir(t.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "demo-server.2020-01-01.log",
                "demo.2026-10-23.log",
                "demo.2026-10-24.log",
                "demo.2026-10-25.log",
                "notes.txt"
            ],
            "today plus the two newest older days"
        );
    }

    #[test]
    fn after_the_daily_budget_only_errors_pass_and_the_notice_comes_once() {
        let t = tempfile::tempdir().unwrap();
        let c = clock();
        let f = files(t.path(), 3, 100, &c);
        let big = "x".repeat(60);
        f.write_line(log::Level::Info, &big);
        f.write_line(log::Level::Info, &big);
        f.write_line(log::Level::Info, &big);
        f.write_line(log::Level::Error, "an error");
        let text = std::fs::read_to_string(f.active_file()).unwrap();
        assert_eq!(text.matches(&big).count(), 1);
        assert_eq!(text.matches("daily limit").count(), 1);
        assert!(text.ends_with("an error\n"));
        // Tomorrow has a fresh budget and a fresh notice.
        c.advance(Duration::from_secs(86_400));
        f.write_line(log::Level::Info, &big);
        assert_eq!(
            std::fs::read_to_string(f.active_file()).unwrap(),
            format!("{big}\n")
        );
    }

    #[test]
    fn the_budget_counts_what_an_earlier_run_wrote_today() {
        let t = tempfile::tempdir().unwrap();
        let c = clock();
        std::fs::write(t.path().join("demo.2026-10-20.log"), "y".repeat(95)).unwrap();
        let f = files(t.path(), 3, 100, &c);
        f.write_line(log::Level::Info, "does not fit");
        let text = std::fs::read_to_string(f.active_file()).unwrap();
        assert!(!text.contains("does not fit") && text.contains("daily limit"));
    }

    #[test]
    fn an_unusable_folder_drops_lines_and_says_why_and_retries_later() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(t.path().join("blocker"), "a file, not a folder").unwrap();
        let c = clock();
        let f = files(&t.path().join("blocker").join("logs"), 3, 1 << 20, &c);
        f.write_line(log::Level::Info, "lost");
        f.write_line(log::Level::Error, "lost too");
        assert_eq!(f.dropped(), 2);
        assert!(f.problem().unwrap().contains("cannot be written"));
        // Repair the folder: the next line after the retry delay lands.
        std::fs::remove_file(t.path().join("blocker")).unwrap();
        f.write_line(log::Level::Info, "still waiting");
        assert_eq!(f.dropped(), 3, "no retry before the delay");
        c.advance(Duration::from_secs(31));
        f.write_line(log::Level::Info, "back");
        assert_eq!(std::fs::read_to_string(f.active_file()).unwrap(), "back\n");
        assert_eq!(f.problem(), None);
    }

    #[test]
    fn a_deleted_folder_while_running_recovers() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("logs");
        let c = clock();
        let f = files(&dir, 3, 1 << 20, &c);
        f.write_line(log::Level::Info, "first");
        // On Unix an open file survives its folder being removed, so only the reopen path is exercised there.
        std::fs::remove_dir_all(&dir).unwrap();
        f.write_line(log::Level::Info, "second");
        c.advance(Duration::from_secs(86_400));
        f.write_line(log::Level::Info, "third");
        assert_eq!(std::fs::read_to_string(f.active_file()).unwrap(), "third\n");
    }

    /// Old days that can't be removed are said once a day, in the file itself: the folder used to grow without a word.
    #[test]
    fn an_old_day_that_cannot_be_removed_is_said_in_the_file_once() {
        let t = tempfile::tempdir().unwrap();
        let c = clock();
        for day in ["2026-10-01", "2026-10-02"] {
            // A folder can't be removed as a file, for an administrator either.
            std::fs::create_dir(t.path().join(format!("demo.{day}.log"))).unwrap();
        }
        let f = files(t.path(), 0, 1 << 20, &c);
        f.write_line(log::Level::Info, "one");
        f.write_line(log::Level::Info, "two");
        let text = std::fs::read_to_string(f.active_file()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert!(
            lines[0].contains("demo.2026-10-02.log: ") && lines[0].contains("(and 1 more)"),
            "{text}"
        );
        assert_eq!(lines[1..], ["one", "two"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_log_whose_size_is_not_known_is_said_and_removes_nothing() {
        let t = tempfile::tempdir().unwrap();
        let c = clock();
        let looping = t.path().join("demo.2026-10-02.log");
        std::os::unix::fs::symlink(&looping, &looping).unwrap();
        std::fs::write(t.path().join("demo.2026-10-01.log"), "x").unwrap();
        let f = files(t.path(), 5, 1 << 20, &c);
        f.write_line(log::Level::Info, "one");
        let text = std::fs::read_to_string(f.active_file()).unwrap();
        assert!(text.contains("demo.2026-10-02.log: "), "{text}");
        assert!(t.path().join("demo.2026-10-01.log").try_exists().unwrap());
    }

    #[test]
    fn parses_only_its_own_files() {
        assert!(parse_day("app", "app.2026-10-20.log").is_some());
        assert!(parse_day("app", "app-server.2026-10-20.log").is_none());
        assert!(parse_day("app", "app.2026-13-40.log").is_none());
        assert!(parse_day("app", "app.2026-10-20.log.gz").is_none());
        StdoutSink.write_line(log::Level::Info, "{}");
    }

    #[test]
    fn a_write_that_fails_drops_the_line_says_why_and_reopens_on_the_next_one() {
        let t = tempfile::tempdir().unwrap();
        let c = clock();
        let f = files(t.path(), 3, 1 << 20, &c);
        f.write_line(log::Level::Info, "first");
        // The open file stops accepting writes (a full disk or a vanished share): a read-only handle fails the same way.
        lock(&f.state).file = Some(File::open(f.active_file()).unwrap());
        f.write_line(log::Level::Info, "lost");
        assert_eq!(f.dropped(), 1);
        let problem = f.problem().unwrap();
        let cause = File::open(f.active_file())
            .unwrap()
            .write_all(b"x")
            .unwrap_err()
            .to_string();
        assert!(
            problem.contains(&cause) && problem.contains("check free space"),
            "the real cause is in it: {problem}"
        );
        // The failure is retried after the back-off, and the file is reopened.
        c.advance(Duration::from_secs(31));
        f.write_line(log::Level::Info, "again");
        assert_eq!(f.problem(), None);
        assert_eq!(
            std::fs::read_to_string(f.active_file()).unwrap(),
            "first\nagain\n"
        );
    }
}
