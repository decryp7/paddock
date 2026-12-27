//! The not-measured channel: a test that could not look says so, and the gate that ran it never counts the run as a pass (ER-33).
//!
//! nextest has no "not measured" state: a test that returns early with a `NOT MEASURED` line passes. A gate that wants to know sets
//! [`VAR`] to a file for the run (the push gate's host-test rows, `ci test-cache run`); a test that cannot measure appends one JSON
//! line to it through `paddock_testkit::not_measured` (the writer, [`append`]); the gate reads the file after nextest ends
//! ([`read`]) and reports the row `not measured`, never passed (a push without a test browser leaves the `real-browser` group's tests to CI: rule 109). One declared format, written and read here (ER-42, ER-22).
//!
//! A line is `{"test":..,"package":..,"reason":..,"next":..,"group":..}`. A line that cannot be understood is counted ([`Read::unreadable`]),
//! never guessed at; a file that exists but cannot be read is an error to its reader, which treats the run as not measured.

use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The variable that names the run's not-measured file: set by the gate, read by every test below it.
pub const VAR: &str = "PADDOCK_NOT_MEASURED_FILE";

/// The file name a gate gives a run inside its run folder.
pub const FILE_NAME: &str = "not-measured.jsonl";

/// The variable nextest names a running test's group in.
pub const GROUP_VAR: &str = "NEXTEST_TEST_GROUP";

/// One test that could not measure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// The test, as its thread is named (`module::test`).
    pub test: String,
    /// The Cargo package of the test (`CARGO_PKG_NAME`), empty when unknown.
    pub package: String,
    /// What it could not look at.
    pub reason: String,
    /// What to do so the next run measures.
    pub next: String,
    /// The nextest test group the test ran in ([`GROUP_VAR`]: the workspace's `.config/nextest.toml` puts it there); empty when unknown.
    pub group: String,
}

impl Record {
    /// The one line of the file for this record (no newline).
    #[must_use]
    pub fn line(&self) -> String {
        json!({"test": self.test, "package": self.package, "reason": self.reason, "next": self.next, "group": self.group}).to_string()
    }

    /// The record a line holds, or `None` for a line of no known shape.
    #[must_use]
    pub fn parse(line: &str) -> Option<Record> {
        // conformance: dropped-error — `Read::of` counts such a line as unreadable, and the run then never counts as measured
        let v: Value = serde_json::from_str(line).ok()?;
        Some(Record {
            test: v["test"].as_str()?.to_string(),
            package: v["package"].as_str().unwrap_or_default().to_string(),
            reason: v["reason"].as_str()?.to_string(),
            next: v["next"].as_str().unwrap_or_default().to_string(),
            group: v["group"].as_str().unwrap_or_default().to_string(),
        })
    }
}

/// The file this process was told to write, from its environment (`None`: no gate asked, the test only prints).
#[must_use]
pub fn path_from_env() -> Option<PathBuf> {
    std::env::var_os(VAR)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Appends `record` to `path`. A record that cannot be written is an error for the caller, `paddock_testkit::not_measured!`, which then fails the
/// test: without the record nobody would know that it could not look. One line is one `write`, so tests that append at the same time do not
/// tear each other's lines.
///
/// # Errors
/// The folder or the file cannot be created or written.
pub fn append(path: &Path, record: &Record) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    f.write_all(format!("{}\n", record.line()).as_bytes())
}

/// What a not-measured file says.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Read {
    /// The records, in order.
    pub records: Vec<Record>,
    /// Lines that held no record.
    pub unreadable: usize,
}

impl Read {
    /// The summary of the lines in `text`.
    #[must_use]
    pub fn of(text: &str) -> Read {
        let mut r = Read::default();
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            match Record::parse(line) {
                Some(rec) => r.records.push(rec),
                None => r.unreadable += 1,
            }
        }
        r
    }

    /// Whether nothing was recorded and every line was understood: the run measured everything it asked.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.records.is_empty() && self.unreadable == 0
    }

    /// The tests, as `package test` (just `test` when the package is unknown), once each, in order.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for r in &self.records {
            let n = if r.package.is_empty() {
                r.test.clone()
            } else {
                format!("{} {}", r.package, r.test)
            };
            if !out.contains(&n) {
                out.push(n);
            }
        }
        out
    }

    /// `not measured: <n> tests (<names>)`: the row's reason. `n` counts the tests, and a line that could not be read is said apart.
    #[must_use]
    pub fn summary(&self) -> String {
        let names = self.names();
        let mut s = format!("not measured: {} tests ({})", names.len(), names.join(", "));
        if self.unreadable > 0 {
            s.push_str(&format!(
                "; {} line(s) of the not-measured file could not be read",
                self.unreadable
            ));
        }
        s
    }
}

/// The records of the file `path`: an absent file is a clean read (no test called), a file that exists and cannot be read is an error
/// (never a pass, ER-33).
///
/// # Errors
/// The file exists and cannot be read.
pub fn read(path: &Path) -> std::io::Result<Read> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Read::of(&String::from_utf8_lossy(&bytes))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Read::default()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(test: &str, package: &str) -> Record {
        Record {
            test: test.into(),
            package: package.into(),
            reason: "no browser".into(),
            next: "install it".into(),
            group: "real-browser".into(),
        }
    }

    #[test]
    fn a_record_survives_its_line_and_odd_text_stays_one_line() {
        let r = Record {
            test: "a::b".into(),
            package: "p".into(),
            reason: "has \"quotes\"\nand a newline".into(),
            next: String::new(),
            group: String::new(),
        };
        assert!(!r.line().contains('\n'));
        assert_eq!(Record::parse(&r.line()), Some(r));
    }

    #[test]
    fn the_summary_counts_tests_once_and_names_the_unreadable_lines() {
        let text = format!(
            "{}\n{}\nnot json\n\n{}\n",
            rec("a", "p").line(),
            rec("a", "p").line(),
            rec("b", "").line()
        );
        let r = Read::of(&text);
        assert_eq!(r.names(), ["p a", "b"]);
        assert_eq!(
            r.summary(),
            "not measured: 2 tests (p a, b); 1 line(s) of the not-measured file could not be read"
        );
        assert!(!r.is_clean());
        assert!(Read::of("").is_clean());
    }

    #[test]
    fn append_and_read_round_trip_and_an_absent_file_is_clean() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("run").join(FILE_NAME);
        assert!(read(&f).unwrap().is_clean());
        append(&f, &rec("a", "p")).unwrap();
        append(&f, &rec("b", "p")).unwrap();
        assert_eq!(read(&f).unwrap().records, [rec("a", "p"), rec("b", "p")]);
    }

    #[test]
    fn a_file_that_exists_and_cannot_be_read_is_an_error() {
        let d = tempfile::tempdir().unwrap();
        // A folder where the file should be: it exists and cannot be read as a file.
        assert!(read(d.path()).is_err());
    }
}
