//! The small TOML reader of the register files of ADR 0052 (`features.toml`, `wiring.toml`): the port of
//! `conformance/src/checks/lib/mini-toml.mjs`, C85's one reader. `[[array]]` and `[table]` headers, `key = value` with a basic
//! string, an integer, a boolean, an array (also over several lines) and an inline table, and `#` comments. It is not a full TOML
//! parser (no dotted keys, no multi-line strings, no dates): anything it cannot read is reported with its line, never skipped, so a
//! register cannot lose a row silently (ER-33).
//!
//! Hardening (it reads files from a branch under review): input over 1 MiB is refused, nesting is capped, reading is linear in the
//! size of the input. A continuation of an unclosed array stops at the next line that starts in column 0 with a header or a
//! `key =`, so one bad value never swallows the rest of the file.

use crate::check::jsre::{DOT, head_units, is_js_space, rx};
use regex::Regex;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::LazyLock;

/// The largest register the reader takes.
pub const MAX_BYTES: usize = 1 << 20;
const MAX_DEPTH: usize = 16;

/// One row: its keys and the 1-based line of its header (1 for the top-level keys).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Row {
    /// The 1-based line of the row's header.
    pub line: usize,
    /// The keys set in the row, in no particular order.
    pub keys: Map<String, Value>,
}

/// What a header name holds: the rows of `[[name]]`, or the one row of `[name]`.
#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    /// `[[name]]` rows, in file order.
    Rows(Vec<Row>),
    /// The one `[name]` table.
    One(Row),
}

/// A line the reader could not read, with why.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    /// Its 1-based line.
    pub line: usize,
    /// What is wrong.
    pub message: String,
}

/// A read register: the tables by name (top-level keys are the `""` table) and the problems.
#[derive(Debug, Clone, PartialEq)]
pub struct Parsed {
    /// The tables by name.
    pub tables: BTreeMap<String, Entry>,
    /// The lines that could not be read.
    pub problems: Vec<Problem>,
}

impl Parsed {
    /// The rows of `[[name]]` (none when the name is absent or is a `[name]` table).
    pub fn rows(&self, name: &str) -> &[Row] {
        match self.tables.get(name) {
            Some(Entry::Rows(r)) => r,
            _ => &[],
        }
    }

    /// The `[name]` table, when there is one.
    pub fn table(&self, name: &str) -> Option<&Row> {
        match self.tables.get(name) {
            Some(Entry::One(r)) => Some(r),
            _ => None,
        }
    }
}

/// Where the keys of the current line go.
enum Target {
    Named(String),
    /// The row of a header that was refused (a repeated `[name]`): its keys are read and dropped, as the JavaScript reader did.
    Orphan,
}

static ARRAY_HEADER: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"^\[\[\s*([A-Za-z0-9_.-]+)\s*\]\]\s*(#{DOT}*)?$")));
static TABLE_HEADER: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"^\[\s*([A-Za-z0-9_.-]+)\s*\]\s*(#{DOT}*)?$")));
static KEY_LINE: LazyLock<Regex> = LazyLock::new(|| rx(r"^([A-Za-z0-9_-]+)\s*=\s*"));
static HEADER_AT_COLUMN_0: LazyLock<Regex> = LazyLock::new(|| rx(r"^(\[\[?\s*[A-Za-z0-9_.-]+\s*\]\]?|[A-Za-z0-9_-]+\s*=)"));
static REST: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"^[ \t\r]*(#{DOT}*)?$")));

/// Reads a register file. `ops` counts the steps taken, so a test can bound the work without a clock.
pub fn parse(text: &str, ops: &mut u64) -> Parsed {
    let mut tables: BTreeMap<String, Entry> = BTreeMap::new();
    let mut problems = Vec::new();
    tables.insert(String::new(), Entry::One(Row { line: 1, keys: Map::new() }));
    if text.len() > MAX_BYTES {
        problems.push(Problem {
            line: 1,
            message: format!("the file is larger than {MAX_BYTES} bytes (1 MiB); a register is never that big"),
        });
        return Parsed { tables, problems };
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let mut target = Target::Named(String::new());
    let mut orphan = Row::default();
    let mut n = 0;
    while n < lines.len() {
        *ops += 1;
        let t = lines[n].trim_start_matches(is_js_space);
        if t.is_empty() || t.starts_with('#') {
            n += 1;
            continue;
        }
        if let Some(m) = ARRAY_HEADER.captures(t) {
            let name = m[1].to_string();
            let row = Row {
                line: n + 1,
                keys: Map::new(),
            };
            match tables.get_mut(&name) {
                Some(Entry::One(_)) => {
                    problems.push(Problem {
                        line: n + 1,
                        message: format!("[[{name}]] was already a [{name}] table"),
                    });
                    orphan = row;
                    target = Target::Orphan;
                }
                Some(Entry::Rows(rows)) => {
                    rows.push(row);
                    target = Target::Named(name);
                }
                None => {
                    tables.insert(name.clone(), Entry::Rows(vec![row]));
                    target = Target::Named(name);
                }
            }
            n += 1;
            continue;
        }
        if let Some(m) = TABLE_HEADER.captures(t) {
            let name = m[1].to_string();
            let row = Row {
                line: n + 1,
                keys: Map::new(),
            };
            if tables.contains_key(&name) {
                problems.push(Problem {
                    line: n + 1,
                    message: format!("the table [{name}] appears twice (the second one would hide the first)"),
                });
                orphan = row;
                target = Target::Orphan;
            } else {
                tables.insert(name.clone(), Entry::One(row));
                target = Target::Named(name);
            }
            n += 1;
            continue;
        }
        let Some(kv) = KEY_LINE.captures(t) else {
            problems.push(Problem {
                line: n + 1,
                message: format!("cannot read this line: {}", head_units(t, 60)),
            });
            n += 1;
            continue;
        };
        let key = kv[1].to_string();
        let start = n;
        // A value can run over several lines (an array): take lines until it is complete, never past a header or a `key =` in column 0.
        let mut parts = vec![t[kv[0].len()..].to_string()];
        let mut st = ScanState::default();
        let mut bad = scan_line(&parts[0], &mut st, ops);
        while bad.is_none() && st.depth > 0 {
            if n + 1 >= lines.len() || HEADER_AT_COLUMN_0.is_match(lines[n + 1]) {
                bad = Some("a value is not closed before the next header or key".to_string());
                break;
            }
            n += 1;
            parts.push(lines[n].to_string());
            bad = scan_line(lines[n], &mut st, ops);
        }
        let result = (|| -> Result<Value, String> {
            if let Some(b) = bad {
                return Err(b);
            }
            let body: Vec<char> = parts.join("\n").chars().collect();
            let (value, at) = parse_value(&body, 0, ops, 0)?;
            let rest: String = body[at..].iter().collect();
            if !REST.is_match(&rest) {
                return Err(format!(
                    "unexpected text after the value: {}",
                    head_units(rest.trim_matches(is_js_space), 30)
                ));
            }
            Ok(value)
        })();
        let row = match &target {
            Target::Orphan => &mut orphan,
            Target::Named(name) => match tables.get_mut(name) {
                Some(Entry::One(r)) => r,
                Some(Entry::Rows(rows)) => rows.last_mut().unwrap_or(&mut orphan),
                None => &mut orphan,
            },
        };
        match result {
            Ok(_) if row.keys.contains_key(&key) => {
                problems.push(Problem {
                    line: start + 1,
                    message: format!("{key}: the key {key} is set twice"),
                });
            }
            Ok(value) => {
                row.keys.insert(key, value);
            }
            Err(e) => problems.push(Problem {
                line: start + 1,
                message: format!("{key}: {e}"),
            }),
        }
        n += 1;
    }
    Parsed { tables, problems }
}

#[derive(Default)]
struct ScanState {
    depth: i64,
    in_str: bool,
}

/// Scans the rest of one line of a value, updating the bracket depth and whether a string is open; a string that runs past its line
/// is an error. Stops at a `#` outside a string.
fn scan_line(line: &str, st: &mut ScanState, ops: &mut u64) -> Option<String> {
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        *ops += 1;
        if st.in_str {
            if c == '\\' {
                chars.next();
            } else if c == '"' {
                st.in_str = false;
            }
        } else if c == '"' {
            st.in_str = true;
        } else if c == '#' {
            break;
        } else if c == '[' || c == '{' {
            st.depth += 1;
        } else if c == ']' || c == '}' {
            st.depth -= 1;
        }
    }
    st.in_str.then(|| "a string is not closed".to_string())
}

/// The index after the white space (and, when `comments`, the `#` comments) at `i`.
fn skip(s: &[char], mut i: usize, comments: bool, ops: &mut u64) -> usize {
    loop {
        *ops += 1;
        match s.get(i) {
            Some(' ' | '\t' | '\r' | '\n') => i += 1,
            Some('#') if comments => {
                while i < s.len() && s[i] != '\n' {
                    i += 1;
                    *ops += 1;
                }
            }
            _ => return i,
        }
    }
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn is_key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// Parses the value at `i`; returns it and the index past it, or why it cannot be read.
fn parse_value(s: &[char], i: usize, ops: &mut u64, depth: usize) -> Result<(Value, usize), String> {
    let i = skip(s, i, false, ops);
    let c = s.get(i).copied();
    if c == Some('"') {
        let mut j = i + 1;
        while j < s.len() && s[j] != '"' {
            *ops += 1;
            if s[j] == '\\' {
                j += 1;
            } else if s[j] == '\n' {
                break;
            }
            j += 1;
        }
        if s.get(j) != Some(&'"') {
            return Err("a string is not closed".into());
        }
        let raw: String = s[i..=j].iter().collect();
        return match serde_json::from_str::<String>(&raw) {
            Ok(v) => Ok((Value::String(v), j + 1)),
            Err(_) => Err(format!("a string cannot be read: {}", head_units(&raw, 40))),
        };
    }
    if c == Some('[') || c == Some('{') {
        if depth >= MAX_DEPTH {
            return Err(format!("nested more than {MAX_DEPTH} levels"));
        }
        let is_arr = c == Some('[');
        let close = if is_arr { ']' } else { '}' };
        let mut arr = Vec::new();
        let mut obj = Map::new();
        let mut i = i + 1;
        loop {
            i = skip(s, i, is_arr, ops);
            if i >= s.len() {
                return Err(if is_arr {
                    "an array is not closed"
                } else {
                    "an inline table is not closed"
                }
                .into());
            }
            if s[i] == close {
                let value = if is_arr { Value::Array(arr) } else { Value::Object(obj) };
                return Ok((value, i + 1));
            }
            let mut key = String::new();
            if !is_arr {
                let mut j = i;
                while j < s.len() && is_key_char(s[j]) {
                    j += 1;
                }
                let name_end = j;
                while j < s.len() && is_js_space(s[j]) {
                    j += 1;
                }
                if name_end == i || s.get(j) != Some(&'=') {
                    return Err("an inline table needs `key = value`".into());
                }
                j += 1;
                while j < s.len() && is_js_space(s[j]) {
                    j += 1;
                }
                key = s[i..name_end].iter().collect();
                i = j;
            }
            let (value, after) = parse_value(s, i, ops, depth + 1)?;
            if is_arr {
                arr.push(value);
            } else {
                if obj.contains_key(&key) {
                    return Err(format!("the key {key} is set twice in the inline table"));
                }
                obj.insert(key, value);
            }
            i = skip(s, after, is_arr, ops);
            if s.get(i) == Some(&',') {
                i += 1;
            } else if s.get(i) != Some(&close) {
                return Err(if is_arr {
                    "an array needs \",\" or \"]\" after a value"
                } else {
                    "an inline table needs \",\" or \"}\" after a value"
                }
                .into());
            }
        }
    }
    // `(true|false|-?\d+)(?![\w.])` at `i`.
    let rest = &s[i..];
    let starts = |w: &str| w.chars().enumerate().all(|(k, ch)| rest.get(k) == Some(&ch));
    let (scalar, len) = if starts("true") {
        (Some(Value::Bool(true)), 4)
    } else if starts("false") {
        (Some(Value::Bool(false)), 5)
    } else {
        let sign = usize::from(rest.first() == Some(&'-'));
        let digits = rest[sign..].iter().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 {
            (None, 0)
        } else {
            let text: String = rest[..sign + digits].iter().collect();
            let number = text
                .parse::<i64>()
                .map(Value::from)
                .unwrap_or_else(|_| text.parse::<f64>().map(Value::from).unwrap_or(Value::Null));
            (Some(number), sign + digits)
        }
    };
    if let Some(v) = scalar
        && !rest.get(len).is_some_and(|c| is_word(*c) || *c == '.')
    {
        return Ok((v, i + len));
    }
    let line: String = rest.iter().take_while(|c| **c != '\n').collect();
    Err(format!("a value cannot be read: {}", head_units(&line, 40)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(text: &str) -> Parsed {
        parse(text, &mut 0)
    }

    #[test]
    fn rows_tables_values_and_lines() {
        let p = read(
            "top = 1\n[[feature]]\nid = \"a\" # note\nlist = [\n  \"x\", # c\n  \"y\",\n]\nt = { a = \"b\", n = -2, f = false }\n[caps]\nunlisted = 3\n",
        );
        assert!(p.problems.is_empty(), "{:?}", p.problems);
        assert_eq!(p.table("").unwrap().keys["top"], json!(1));
        let f = &p.rows("feature")[0];
        assert_eq!(f.line, 2);
        assert_eq!(f.keys["list"], json!(["x", "y"]));
        assert_eq!(f.keys["t"], json!({"a": "b", "n": -2, "f": false}));
        assert_eq!(p.table("caps").unwrap().keys["unlisted"], json!(3));
    }

    #[test]
    fn what_it_cannot_read_is_named_with_its_line() {
        let p = read("[[a]]\nx = \"open\ny = 1\ny = 2\nz = [1,\n[t]\n[t]\nw = 1.5\n?\n");
        let got: Vec<(usize, &str)> = p.problems.iter().map(|q| (q.line, q.message.as_str())).collect();
        assert_eq!(
            got,
            vec![
                (2, "x: a string is not closed"),
                (4, "y: the key y is set twice"),
                (5, "z: a value is not closed before the next header or key"),
                (7, "the table [t] appears twice (the second one would hide the first)"),
                (8, "w: a value cannot be read: 1.5"),
                (9, "cannot read this line: ?"),
            ]
        );
    }

    #[test]
    fn a_huge_input_is_refused_and_work_is_linear() {
        let p = read(&"#".repeat(MAX_BYTES + 1));
        assert_eq!(p.problems.len(), 1);
        let small = "[[r]]\nk = [1, 2, 3]\n".repeat(100);
        let big = "[[r]]\nk = [1, 2, 3]\n".repeat(1000);
        let (mut a, mut b) = (0, 0);
        parse(&small, &mut a);
        parse(&big, &mut b);
        assert!(b <= a * 11, "{a} {b}");
    }

    #[test]
    fn nesting_is_capped() {
        let deep = format!("k = {}{}\n", "[".repeat(20), "]".repeat(20));
        assert_eq!(read(&deep).problems[0].message, "k: nested more than 16 levels");
    }
}
