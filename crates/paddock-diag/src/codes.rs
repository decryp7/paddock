//! Names of files and folders in a report, as codes: `~/Documents/name-77b0e3d5a41f.xlsx`.
//!
//! - The same name has the same code in every report from this computer, so a reader can follow a file through the log.
//! - A code is an HMAC-SHA256 with a key that only this computer has ([`kept`]), else somebody could guess a name and check it.
//! - Words that say nothing about a person stay: the folders of the system, the program's own name, the ending of a file.
//! - Where it isn't certain that a name ends, all that may belong to it goes, and the report says how long it was.
//!
//! What it can't see: a name without a folder in the middle of a sentence ("plan.docx is open"), and a folder in it without an ending
//! ("work/taxes"), which looks like "and/or". A program logs a name in a field of its own ([`says_name`]), where nothing has to be found.
//! Addresses of the internet stay as they are.

pub(crate) mod kept;

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

/// Most names of which one report, and the list on this computer, know what they stand for.
pub(crate) const MAX_NAMES: usize = 50_000;
/// Longest name in the list, characters. A longer one is cut there.
const MAX_LISTED: usize = 300;
/// Longest ending that stays, characters.
const MAX_ENDING: usize = 8;
const FRONT: &str = "name-";
/// 12 hex digits: among 300,000 names, two with the same code are found in one of 6,000 reports.
const DIGITS: usize = 12;

/// Names that every computer has, in small letters.
const PLAIN: &[&str] = &[
    ".cache",
    ".config",
    ".local",
    "appdata",
    "application support",
    "applications",
    "bin",
    "caches",
    "config",
    "contents",
    "crashreports",
    "data",
    "desktop",
    "dev",
    "diagnosticreports",
    "documents",
    "downloads",
    "drivers",
    "etc",
    "folders",
    "frameworks",
    "home",
    "launchagents",
    "launchdaemons",
    "lib",
    "lib64",
    "libexec",
    "library",
    "local",
    "locallow",
    "logs",
    "macos",
    "microsoft",
    "movies",
    "music",
    "opt",
    "pictures",
    "preferences",
    "private",
    "proc",
    "program files",
    "program files (x86)",
    "programdata",
    "public",
    "resources",
    "roaming",
    "run",
    "sbin",
    "settings.json",
    "share",
    "shared",
    "state",
    "sys",
    "system",
    "system32",
    "syswow64",
    "temp",
    "tmp",
    "users",
    "usr",
    "var",
    "videos",
    "volumes",
    "windows",
];

/// Makes the codes of one report, and remembers what they stand for.
#[derive(Clone)]
pub(crate) struct Codes {
    /// `None`: no key could be made. Then a name goes without a code.
    key: Option<Hmac<Sha256>>,
    /// The program's own names, in small letters.
    own: Vec<String>,
    seen: Arc<Mutex<Seen>>,
}

/// What the codes of a report stand for.
#[derive(Debug, Clone, Default)]
pub(crate) struct Seen {
    pub names: BTreeMap<String, String>,
    /// So many more didn't fit.
    pub more: usize,
}

impl Codes {
    /// Codes by `key`. `own` are the names of the program.
    pub fn new(key: Option<&[u8; 32]>, own: &[&str]) -> Self {
        // conformance: dropped-error — HMAC takes a key of any length; without one names go without a code, which the tests see
        let key = key.and_then(|key| Hmac::new_from_slice(key).ok());
        let own = own.iter().map(|name| name.to_lowercase()).collect();
        Self {
            key,
            own,
            seen: Arc::default(),
        }
    }

    /// What the codes stand for.
    pub fn seen(&self) -> Seen {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The names in a text as codes, and how many there were.
    pub fn text(&self, text: &str) -> (String, u32) {
        if !text.contains(SEPARATORS) {
            return (text.into(), 0);
        }
        let mut out = String::with_capacity(text.len());
        let (mut count, mut rest, mut before) = (0, text, None);
        while let Some(next) = rest.chars().next() {
            let begins =
                before.is_none_or(|c: char| c.is_whitespace() || "\"'`([{>=,;|:".contains(c));
            let taken = match begins.then(|| found(rest, before)).flatten() {
                Some(Found { root, end, certain }) => {
                    out.push_str(&rest[..root]);
                    self.path(&rest[root..end], certain, &mut out, &mut count);
                    end
                }
                None => {
                    out.push(next);
                    next.len_utf8()
                }
            };
            before = rest[..taken].chars().next_back();
            rest = &rest[taken..];
        }
        (out, count)
    }

    /// The value of a field that holds a name or a path, and nothing else ([`says_name`]).
    pub fn value(&self, value: &str) -> (String, u32) {
        // A number, such as how many files.
        if !value.contains(char::is_alphabetic) {
            return (value.into(), 0);
        }
        let (mut out, mut count) = (String::with_capacity(value.len()), 0);
        self.path(value, true, &mut out, &mut count);
        (out, count)
    }

    /// A path, name by name. When it isn't `certain` where it ends, a name with a space may be a name and the words behind it.
    fn path(&self, path: &str, certain: bool, out: &mut String, count: &mut u32) {
        let mut rest = path;
        while !rest.is_empty() {
            let name = &rest[..rest.find(SEPARATORS).unwrap_or(rest.len())];
            if name.is_empty() {
                let between = rest.len() - rest.trim_start_matches(SEPARATORS).len();
                out.push_str(&rest[..between]);
                rest = &rest[between..];
                continue;
            }
            if self.stays(name) {
                out.push_str(name);
            } else if !certain && name.contains(char::is_whitespace) {
                *count += 1;
                let left_out = rest.chars().count();
                out.push_str(&format!("<left out: {left_out} characters>"));
                return;
            } else {
                *count += 1;
                out.push_str(&self.code(name));
            }
            rest = &rest[name.len()..];
        }
    }

    /// Whether a name says nothing about a person.
    fn stays(&self, name: &str) -> bool {
        let small = name.to_lowercase();
        let stem = ending(&small).map_or(small.as_str(), |(stem, _)| stem);
        let is_own = |own: &String| {
            *own == stem
                || small
                    .strip_prefix(own.as_str())
                    .is_some_and(is_rest_of_a_log)
        };
        !name.contains(char::is_alphanumeric)
            || is_code(name)
            || PLAIN.contains(&small.as_str())
            || self.own.iter().any(is_own)
            || name.len() == 2 && name.ends_with(':')
            || is_placeholder(name)
    }

    fn code(&self, name: &str) -> String {
        let tail = ending(name)
            .map(|(_, ending)| format!(".{ending}"))
            .unwrap_or_default();
        let Some(key) = &self.key else {
            return format!("<name>{tail}");
        };
        let mut mac = key.clone();
        mac.update(name.as_bytes());
        let hash = mac.finalize().into_bytes();
        let digits: String = hash
            .iter()
            .take(DIGITS / 2)
            .map(|b| format!("{b:02x}"))
            .collect();
        let code = format!("{FRONT}{digits}{tail}");
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.names.len() < MAX_NAMES {
            seen.names
                .entry(code.clone())
                .or_insert_with(|| listed(name));
        } else if !seen.names.contains_key(&code) {
            seen.more += 1;
        }
        code
    }
}

/// A name as the list shows it: on one line, and cut.
fn listed(name: &str) -> String {
    let name = name.chars().take(MAX_LISTED);
    name.map(|c| if c.is_control() { '\u{fffd}' } else { c })
        .collect()
}

const SEPARATORS: [char; 2] = ['/', '\\'];

fn is_separator(c: char) -> bool {
    SEPARATORS.contains(&c)
}

/// `name-` and the digits, with an ending or without: what an earlier pass wrote.
fn is_code(name: &str) -> bool {
    let digits = name
        .strip_prefix(FRONT)
        .and_then(|rest| rest.split('.').next());
    digits.is_some_and(|digits| {
        digits.len() == DIGITS && digits.bytes().all(|b| b.is_ascii_hexdigit())
    })
}

/// What another rule put there: `<user>`, `[redacted]`.
fn is_placeholder(name: &str) -> bool {
    let inner = name
        .strip_prefix('<')
        .and_then(|rest| rest.strip_suffix('>'));
    inner.is_some_and(|word| !word.contains(['<', '>']))
        || name == paddock_log::REDACTED
        || name == paddock_log::SECRET
}

/// What follows the program's name in the name of a log: `-agent.2027-01-02.log`.
fn is_rest_of_a_log(rest: &str) -> bool {
    let day = rest
        .strip_suffix(".log")
        .and_then(|rest| rest.split_once('.'));
    day.is_some_and(|(process, day)| {
        let shape: String = day
            .chars()
            .map(|c| if c.is_ascii_digit() { '0' } else { c })
            .collect();
        shape == "0000-00-00" && (process.is_empty() || process.starts_with('-'))
    })
}

/// A name and its ending, such as `plan` and `docx`.
fn ending(name: &str) -> Option<(&str, &str)> {
    let (stem, ending) = name.rsplit_once('.')?;
    let fits = (1..=MAX_ENDING).contains(&ending.len())
        && ending.bytes().all(|b| b.is_ascii_alphanumeric())
        && ending.bytes().any(|b| b.is_ascii_alphabetic());
    (fits && !stem.is_empty()).then_some((stem, ending))
}

/// Whether a field with this name holds the name of a file or a folder: `Path`, `LogFile`, `output_dir`.
pub(crate) fn says_name(field: &str) -> bool {
    let begins_a_word = |i: usize, c: char| {
        c.is_uppercase() && field[..i].ends_with(|b: char| b.is_lowercase() || b.is_numeric())
    };
    let last = field.char_indices().rfind(|(i, c)| begins_a_word(*i, *c));
    let word = &field[last.map_or(0, |(i, _)| i)..];
    let word = word.rsplit(['_', '-', '.', ' ']).next().unwrap_or(word);
    let word = word.to_ascii_lowercase();
    matches!(
        word.strip_suffix('s').unwrap_or(&word),
        "path" | "file" | "filename" | "folder" | "dir" | "directory" | "directorie" | "cwd"
    )
}

/// Whether a field holds places in the code of the program, which a reader needs.
pub(crate) fn says_code(field: &str) -> bool {
    matches!(field, "Location" | "location" | "Backtrace")
}

/// A path in a text, from the beginning of the rest.
struct Found {
    /// What stands before its first name: `C:`, `~`, `file://`.
    root: usize,
    end: usize,
    certain: bool,
}

/// The path that begins here. `before` is the character in front of it.
fn found(rest: &str, before: Option<char>) -> Option<Found> {
    let Some(root) = root(rest) else {
        return relative(rest);
    };
    if let Some(quote @ ('"' | '\'' | '`')) = before
        && let Some(end) = closing_quote(rest, quote)
    {
        let end = without_place(&rest[..end]).max(root);
        return Some(Found {
            root,
            end,
            certain: true,
        });
    }
    let end = root + hard_end(&rest[root..]);
    let end = rest[..end].find(": ").map_or(end, |colon| colon.max(root));
    // A whole value, such as `Program = "C:\My tools\x.exe"`. Words behind a path have no ending.
    let last = rest.rsplit(SEPARATORS).next().unwrap_or(rest);
    let ends_as_a_name = !rest.contains(char::is_whitespace) || ending(last).is_some();
    let certain = before.is_none() && end == rest.len() && ends_as_a_name;
    let path = if certain {
        &rest[..end]
    } else {
        rest[..end].trim_end_matches([')', ']', '}', '.', ',', ';', ':', '\'', ' '])
    };
    Some(Found {
        root,
        end: without_place(path).max(root),
        certain,
    })
}

/// Where the path between two quotes ends: there nothing has to be guessed. An apostrophe inside a word ends nothing.
fn closing_quote(rest: &str, quote: char) -> Option<usize> {
    let line = &rest[..rest.find(['\n', '\r']).unwrap_or(rest.len())];
    let closes = |i: usize| quote != '\'' || !line[i + 1..].starts_with(char::is_alphanumeric);
    let (end, _) = line.match_indices(quote).find(|(i, _)| closes(*i))?;
    // In a text inside a text the quote has a backslash in front of it.
    Some(line[..end].trim_end_matches('\\').len())
}

/// Where a path ends at the latest. `<user>` is part of it.
fn hard_end(text: &str) -> usize {
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        at += match c {
            '<' => {
                let word = &text[at + 1..];
                match word.find('>') {
                    Some(end) if word[..end].bytes().all(|b| b.is_ascii_alphanumeric()) => end + 2,
                    _ => break,
                }
            }
            '\n' | '\r' | '\t' | '"' | '|' | '>' => break,
            c => c.len_utf8(),
        };
    }
    at
}

/// How long the path is without a place in the file: `:12:5` or `(12,5)`.
fn without_place(path: &str) -> usize {
    let numbers = |c: char| c.is_ascii_digit() || c == ',';
    let inner = path.strip_suffix(')').unwrap_or(path);
    let before = inner.trim_end_matches(numbers);
    if let Some(shorter) = before.strip_suffix('(')
        && before.len() < inner.len()
    {
        return shorter.len();
    }
    let mut path = path;
    for _ in 0..2 {
        let name = path.trim_end_matches(|c: char| c.is_ascii_digit());
        path = match name.strip_suffix(':') {
            Some(shorter) if name.len() < path.len() => shorter,
            _ => break,
        };
    }
    path.len()
}

/// How long the beginning of a path is, when one begins here.
fn root(rest: &str) -> Option<usize> {
    let mut chars = rest.chars();
    let (first, second, third) = (chars.next()?, chars.next(), chars.next());
    let separates = |c: Option<char>| c.is_some_and(is_separator);
    let named = |c: Option<char>| {
        c.is_some_and(|c| !c.is_whitespace() && !is_separator(c) && c != '>' && c != '"')
    };
    if rest.starts_with("file://") {
        return Some("file://".len());
    }
    match first {
        c if c.is_ascii_alphabetic() && second == Some(':') && separates(third) => Some(2),
        '~' | '$' | '.' if separates(second) => Some(1),
        '.' if second == Some('.') && separates(third) => Some(2),
        '/' if named(second) => Some(0),
        '\\' if second == Some('\\') && named(third) => Some(0),
        '\\' if named(second) && word(rest)[1..].contains('\\') => Some(0),
        _ => None,
    }
}

/// The word that stands here.
fn word(rest: &str) -> &str {
    let end = rest.find(|c: char| c.is_whitespace() || "\"'`<>|()[]{},;=".contains(c));
    &rest[..end.unwrap_or(rest.len())]
}

/// `work/plan.docx`: names with a separator and, as "and/or" has one too, an ending. A place in Rust code stays, because the program's own
/// faults are told that way.
fn relative(rest: &str) -> Option<Found> {
    let word = word(rest).trim_end_matches(['.', ':']);
    let end = without_place(word);
    let path = &word[..end];
    let last = path.rsplit(SEPARATORS).next()?;
    let in_code = end < word.len() && last.ends_with(".rs");
    let is_path = path.contains('\\') || path.contains('/') && ending(last).is_some();
    let fits = is_path
        && !in_code
        && !path.contains("://")
        && path.starts_with(|c: char| c.is_alphanumeric() || c == '_');
    fits.then_some(Found {
        root: 0,
        end,
        certain: true,
    })
}

#[cfg(test)]
mod tests;
