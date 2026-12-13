//! The repository baseline (plan X27): config files every app repository outside the monorepo carries, kept equal to `templates/repo/`.
//! `templates/repo/manifest.json` lists them with a mode:
//!
//! - `exact`: the file equals the template (placeholders filled);
//! - `sections`: only the named TOML tables equal the template's (an app keeps its own `[bans]`, `[workspace.members]`, ...);
//! - `extends`: a JSON file whose `extends` contains the template's first entry (an app adds its own rules).
//!
//! Paths starting with `app/` follow `appDir` of `paddock.conformance.json`. Pure functions over text; the port of
//! `conformance/src/sync/baseline.mjs` (C28, which compared them, is retired; `sync` still shows and repairs them).

use super::{fill, normalise, strip_trailing_newlines};
use crate::check::config::Config;
use crate::check::jsre::rx;
use regex::Regex;
use serde_json::Value;
use std::path::Path;
use std::sync::LazyLock;

/// How a file is compared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The whole file.
    Exact,
    /// Only these TOML tables.
    Sections(Vec<String>),
    /// A JSON file's `extends`.
    Extends,
}

/// One entry of the manifest, its template text loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The path in the app repository (`app/` follows `appDir`).
    pub path: String,
    /// How it is compared.
    pub mode: Mode,
    /// The template text.
    pub text: String,
}

/// Loads `templates/repo/manifest.json` of the Paddock checkout `paddock` with every template's text.
pub fn load_manifest(paddock: &Path) -> Result<Vec<Entry>, String> {
    let dir = paddock.join("templates/repo");
    let file = dir.join("manifest.json");
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let manifest: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut out = Vec::new();
    for f in manifest["files"].as_array().map(Vec::as_slice).unwrap_or_default() {
        let path = f["path"].as_str().unwrap_or_default().to_string();
        let source = f["source"].as_str().unwrap_or(&path).to_string();
        let mode = match f["mode"].as_str().unwrap_or("exact") {
            "exact" => Mode::Exact,
            "extends" => Mode::Extends,
            "sections" => Mode::Sections(
                f["sections"]
                    .as_array()
                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                    .unwrap_or_default(),
            ),
            other => return Err(format!("manifest: unknown mode \"{other}\" for {path}")),
        };
        let src = dir.join(&source);
        let text = std::fs::read_to_string(&src).map_err(|e| format!("{}: {e}", src.display()))?;
        out.push(Entry { path, mode, text });
    }
    Ok(out)
}

/// The path in the app repository for a manifest path (`app/` follows `appDir`).
pub fn target_path(path: &str, config: &Config) -> String {
    match path.strip_prefix("app/") {
        Some(rest) => format!("{}/{rest}", config.str("appDir")),
        None => path.to_string(),
    }
}

static TABLE: LazyLock<Regex> = LazyLock::new(|| rx(r"\A\[[^\]]+\]\s*(?:#.*)?\z"));
static ARRAY_TABLE: LazyLock<Regex> = LazyLock::new(|| rx(r"\A\[\[[^\]]+\]\]\s*(?:#.*)?\z"));
static COMMENT: LazyLock<Regex> = LazyLock::new(|| rx(r"\s*#[^\n\r\u{2028}\u{2029}]*\z"));

/// One TOML table: its header (comment cut, trimmed) and its lines, the header line first.
struct Table<'a> {
    header: String,
    lines: Vec<&'a str>,
}

/// The tables of TOML text; a table runs to the next line that starts a table.
fn tables(text: &str) -> Vec<Table<'_>> {
    let mut out: Vec<Table<'_>> = Vec::new();
    for l in text.split('\n') {
        if TABLE.is_match(l) || ARRAY_TABLE.is_match(l) {
            let header = crate::check::jsre::trim(&COMMENT.replace(l, "")).to_string();
            out.push(Table { header, lines: vec![l] });
        } else if let Some(t) = out.last_mut() {
            t.lines.push(l);
        }
    }
    out
}

fn trim_table(lines: &[&str]) -> String {
    let mut n = lines.len();
    while n > 0 && crate::check::jsre::trim(lines[n - 1]).is_empty() {
        n -= 1;
    }
    lines[..n].join("\n")
}

/// The text of table `name` (header to its last non-blank line), if present.
fn table_text(text: &str, name: &str) -> Option<String> {
    let header = format!("[{name}]");
    tables(text).iter().find(|t| t.header == header).map(|t| trim_table(&t.lines))
}

/// JavaScript's `String.prototype.replace(pattern, replacement)` with a string pattern: the first occurrence only, and `$$`, `$&`,
/// `` $` `` and `$'` in the replacement read as JavaScript reads them.
fn js_replace_first(text: &str, pattern: &str, replacement: &str) -> String {
    let Some(at) = text.find(pattern) else { return text.to_string() };
    let (before, after) = (&text[..at], &text[at + pattern.len()..]);
    let mut sub = String::with_capacity(replacement.len());
    let mut chars = replacement.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '$' {
            sub.push(c);
            continue;
        }
        match chars.peek() {
            Some('$') => {
                sub.push('$');
                chars.next();
            }
            Some('&') => {
                sub.push_str(pattern);
                chars.next();
            }
            Some('`') => {
                sub.push_str(before);
                chars.next();
            }
            Some('\'') => {
                sub.push_str(after);
                chars.next();
            }
            _ => sub.push('$'),
        }
    }
    format!("{before}{sub}{after}")
}

/// `current` with the named tables of `source` put in place or appended.
pub fn apply_sections(current: &str, source: &str, sections: &[String]) -> String {
    let mut out = strip_trailing_newlines(current).to_string();
    for name in sections {
        let Some(want) = table_text(source, name) else { continue };
        let header = format!("[{name}]");
        let old = tables(&out).iter().find(|t| t.header == header).map(|t| trim_table(&t.lines));
        out = match old {
            Some(old) => js_replace_first(&out, &old, &want),
            None => format!("{out}\n\n{want}"),
        };
    }
    format!("{out}\n")
}

/// The named tables of `current` that differ from the source's.
pub fn section_diffs(current: &str, source: &str, sections: &[String]) -> Vec<String> {
    sections
        .iter()
        .filter(|name| match table_text(source, name) {
            None => false,
            Some(want) => table_text(current, name).is_none_or(|have| normalise(&have) != normalise(&want)),
        })
        .cloned()
        .collect()
}

/// How an app file stands against its entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inspected {
    /// `ok`, `missing` or `differs`.
    pub state: &'static str,
    /// The text `sync --write` writes.
    pub desired: String,
    /// What differs.
    pub detail: String,
}

fn inspected(state: &'static str, desired: String, detail: &str) -> Inspected {
    Inspected {
        state,
        desired,
        detail: detail.to_string(),
    }
}

/// Inspects one manifest entry against the app's file text (`None` when absent).
pub fn inspect_file(entry: &Entry, current: Option<&str>, config: &Config) -> Result<Inspected, String> {
    let want = fill(&entry.text, config);
    let Some(current) = current else {
        if entry.mode == Mode::Extends {
            // The template must parse before the file is named missing, as the JavaScript host read it first.
            serde_json::from_str::<Value>(&want).map_err(|e| format!("{}: {e}", entry.path))?;
        }
        return Ok(inspected("missing", want, "the file is missing"));
    };
    match &entry.mode {
        Mode::Exact => Ok(if normalise(current) == normalise(&want) {
            inspected("ok", current.to_string(), "")
        } else {
            inspected("differs", want, "it differs from the template")
        }),
        Mode::Sections(sections) => {
            let bad = section_diffs(current, &want, sections);
            Ok(if bad.is_empty() {
                inspected("ok", current.to_string(), "")
            } else {
                let names: Vec<String> = bad.iter().map(|n| format!("[{n}]")).collect();
                inspected(
                    "differs",
                    apply_sections(current, &want, sections),
                    &format!("table(s) {} differ from the template", names.join(", ")),
                )
            })
        }
        Mode::Extends => {
            let template: Value = serde_json::from_str(&want).map_err(|e| format!("{}: {e}", entry.path))?;
            let preset = template["extends"].get(0).cloned().unwrap_or(Value::Null);
            let mut json: Value = match serde_json::from_str(current) {
                Ok(v) => v,
                Err(e) => return Ok(inspected("differs", want, &format!("it is not valid JSON ({e})"))),
            };
            let list: Vec<Value> = json["extends"].as_array().cloned().unwrap_or_default();
            if list.contains(&preset) {
                return Ok(inspected("ok", current.to_string(), ""));
            }
            let shown = match &preset {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let mut fixed = vec![preset];
            fixed.extend(list);
            if let Some(obj) = json.as_object_mut() {
                obj.insert("extends".into(), Value::Array(fixed));
            }
            let text = serde_json::to_string_pretty(&json).map_err(|e| e.to_string())?;
            Ok(inspected("differs", format!("{text}\n"), &format!("\"extends\" lacks {shown}")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_string_replacement_reads_dollar_signs_as_javascript_does() {
        assert_eq!(js_replace_first("a X b X", "X", "[$&|$$|$`|$']"), "a [X|$|a | b X] b X");
        assert_eq!(js_replace_first("abc", "z", "q"), "abc");
        assert_eq!(js_replace_first("abc", "b", "$1"), "a$1c");
    }

    #[test]
    fn tables_end_at_the_next_header_and_the_header_drops_its_comment() {
        let t = "head\n[a] # note\nx = 1\n\n[[b]]\ny = 2\n";
        let got = tables(t);
        assert_eq!(got.iter().map(|t| t.header.as_str()).collect::<Vec<_>>(), ["[a]", "[[b]]"]);
        assert_eq!(table_text(t, "a").as_deref(), Some("[a] # note\nx = 1"));
        assert_eq!(table_text(t, "c"), None);
    }
}
