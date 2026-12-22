//! The text of a roadmap file: read with the line of every fault, written in one fixed form.

use crate::entry::{Cleared, Entry};
use crate::{Fields, Kind};
use serde::Deserialize;
use std::fmt;
use toml::{Spanned, Value};

/// The version of the format this crate reads and writes.
pub const FORMAT: i64 = 1;

const HEAD: &str = "# Written by the roadmap command. Hand edits are checked and committed by the next command; comments go into `note`.\n";

/// What is wrong in a file, where, and what to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The file's name.
    pub file: String,
    /// The line, when one line is to blame.
    pub line: Option<usize>,
    /// What is wrong.
    pub what: String,
    /// What to do.
    pub next: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => write!(f, "{}:{line}: {}. {}", self.file, self.what, self.next),
            None => write!(f, "{}: {}. {}", self.file, self.what, self.next),
        }
    }
}

/// The first key of every file; the others are read only when this one is known.
#[derive(Deserialize)]
struct Version {
    format: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[expect(
        dead_code,
        reason = "read as `Version` first; named here so that it is a known key"
    )]
    format: i64,
    #[serde(default)]
    entry: Vec<Spanned<Entry>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewFile {
    #[expect(
        dead_code,
        reason = "read as `Version` first; named here so that it is a known key"
    )]
    format: i64,
    #[serde(default)]
    entry: Vec<Fields>,
}

/// The entries of `text` with the line each begins on. `file` is the name used in a problem.
///
/// # Errors
///
/// Text that is no TOML, another format, an unknown key, state or kind, a missing required field, or a comment below the first lines
/// (the next write would lose it).
pub fn parse(file: &str, text: &str) -> Result<Vec<(usize, Entry)>, Problem> {
    version(file, text)?;
    let read: File = toml::from_str(text).map_err(|e| unreadable(file, text, &e))?;
    if let Some(line) = comment_below_the_head(text) {
        return Err(Problem {
            file: file.into(),
            line: Some(line),
            what: "a comment below the first lines would be lost at the next write".into(),
            next: "Move its text into the `note` of the entry.".into(),
        });
    }
    Ok(read
        .entry
        .into_iter()
        .map(|e| (line_of(text, e.span().start), e.into_inner()))
        .collect())
}

/// The entries to add of a file that a scan or a review wrote: `[[entry]]` tables without number, state and dates.
///
/// # Errors
///
/// As [`parse`].
pub fn parse_new(file: &str, text: &str) -> Result<Vec<Fields>, Problem> {
    version(file, text)?;
    let read: NewFile = toml::from_str(text).map_err(|e| unreadable(file, text, &e))?;
    Ok(read.entry)
}

/// Reads and judges the `format` key alone, so a newer file is called newer and not broken.
pub(crate) fn version(file: &str, text: &str) -> Result<(), Problem> {
    let read: Version = toml::from_str(text).map_err(|e| unreadable(file, text, &e))?;
    let problem = |what: String, next: &str| Problem {
        file: file.into(),
        line: None,
        what,
        next: next.into(),
    };
    match read.format {
        Some(FORMAT) => Ok(()),
        Some(n) if n > FORMAT => Err(problem(
            format!("it is in format {n}, and this tool reads format {FORMAT}"),
            "A newer tool wrote it: update the tool.",
        )),
        Some(n) => Err(problem(
            format!("format {n} does not exist"),
            "Write `format = 1` in its first lines.",
        )),
        None => Err(problem(
            "it does not say its format".into(),
            "Write `format = 1` in its first lines, or take back the last edit.",
        )),
    }
}

pub(crate) fn unreadable(file: &str, text: &str, e: &toml::de::Error) -> Problem {
    Problem {
        file: file.into(),
        line: e.span().map(|s| line_of(text, s.start)),
        what: e.message().trim_end_matches('.').replace('\n', " "),
        next: "Correct that line, or take back the last edit.".into(),
    }
}

/// The 1-based line byte `at` is on.
fn line_of(text: &str, at: usize) -> usize {
    1 + text
        .as_bytes()
        .iter()
        .take(at)
        .filter(|b| **b == b'\n')
        .count()
}

/// The line of the first comment after the first table header. `text` is valid TOML, so only strings need care.
fn comment_below_the_head(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let (mut at, mut line, mut headed) = (0, 1, false);
    while let Some(&b) = bytes.get(at) {
        match b {
            b'\n' => line += 1,
            b'[' => headed = true,
            b'#' if headed => return Some(line),
            b'#' => {
                while bytes.get(at + 1).is_some_and(|b| *b != b'\n') {
                    at += 1;
                }
            }
            b'"' | b'\'' => {
                let end = string_end(bytes, at);
                line += bytes[at..end].iter().filter(|b| **b == b'\n').count();
                at = end;
                continue;
            }
            _ => {}
        }
        at += 1;
    }
    None
}

/// The place after the string that opens at `at`.
fn string_end(bytes: &[u8], at: usize) -> usize {
    let quote = bytes[at];
    let long = bytes[at..].starts_with(&[quote; 3]);
    let mut i = at + if long { 3 } else { 1 };
    while let Some(&b) = bytes.get(i) {
        if b == b'\\' && quote == b'"' {
            i += 2;
        } else if b != quote {
            i += 1;
        } else if !long {
            return i + 1;
        } else if bytes[i..].starts_with(&[quote; 3]) {
            // Up to two more quotes belong to the text before the closing three.
            i += 3;
            while bytes.get(i) == Some(&quote) {
                i += 1;
            }
            return i;
        } else {
            i += 1;
        }
    }
    bytes.len()
}

/// The text of a file with `entries`, in the one fixed form.
pub fn render<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> String {
    let mut out = format!("{HEAD}format = {FORMAT}\n");
    for entry in entries {
        out.push_str("\n[[entry]]\n");
        for (key, value) in entry.fields() {
            let value = match (&entry.cleared, key) {
                (Some(cleared), "cleared") => cleared_text(cleared),
                _ => value.to_string(),
            };
            out.push_str(&format!("{key} = {value}\n"));
        }
    }
    out
}

/// The cleared commit on one line, the commit first.
fn cleared_text(c: &Cleared) -> String {
    format!(
        "{{ head = {}, review = {}, at = {} }}",
        Value::String(c.head.clone()),
        Value::String(c.review.clone()),
        c.at
    )
}

/// The kind named by `word`, or what is wrong with it.
pub(crate) fn kind(word: &str) -> Result<Kind, String> {
    Kind::parse(word).ok_or_else(|| format!("`{word}` is no kind: it is `work` or `decision`"))
}
