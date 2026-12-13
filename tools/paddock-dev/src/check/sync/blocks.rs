//! Shared doc blocks (plan X43, C23's second part). A block is a section of Markdown that Paddock owns and an app copies between two
//! markers:
//!
//! ```text
//! <!-- paddock:block design-principles rev=1a2b3c4d -->
//! ## Design principles ...
//! <!-- /paddock:block design-principles -->
//! ```
//!
//! `rev` is the first 8 hex digits of the SHA-256 of the source, so an outdated copy and a hand edit are told apart. The app keeps its
//! own sections outside the markers. Pure functions over text; C23 and `sync` do the file work. The port of
//! `conformance/src/sync/blocks.mjs`.

use super::{fill, normalise, strip_trailing_newlines};
use crate::check::config::Config;
use crate::check::jsre;
use regex::Regex;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::Path;

/// One block of the registry, its source text loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// The id in the markers.
    pub name: String,
    /// The line that starts the section in an app's file; a whole-file block has none.
    pub heading: Option<String>,
    /// The block is the whole file.
    pub whole: bool,
    /// The source, normalised.
    pub text: String,
}

/// `docs/blocks/blocks.json` with every block's text loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registry {
    /// The blocks, in the registry's order.
    pub blocks: Vec<Block>,
    /// The files and the blocks each gets when the app's config names none, in the registry's order.
    pub default_targets: Vec<(String, Vec<String>)>,
    /// Target files an app may lack.
    pub optional_targets: Vec<String>,
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// The files and their block names of a `{ file: [names] }` object, in its order.
pub fn targets_of(v: &Value) -> Vec<(String, Vec<String>)> {
    v.as_object()
        .map(|m| {
            m.iter()
                .map(|(file, names)| {
                    let names = names
                        .as_array()
                        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                        .unwrap_or_default();
                    (file.clone(), names)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Loads the registry of the Paddock checkout `paddock`.
pub fn load(paddock: &Path) -> Result<Registry, String> {
    let dir = paddock.join("docs/blocks");
    let json = dir.join("blocks.json");
    let registry: Value = serde_json::from_str(&read(&json)?).map_err(|e| format!("{}: {e}", json.display()))?;
    let mut blocks = Vec::new();
    for b in registry["blocks"].as_array().map(Vec::as_slice).unwrap_or_default() {
        let file = b["file"].as_str().unwrap_or_default();
        blocks.push(Block {
            name: b["name"].as_str().unwrap_or_default().to_string(),
            heading: b["heading"].as_str().map(str::to_string),
            whole: b["whole"].as_bool().unwrap_or(false),
            text: normalise(&read(&dir.join(file))?),
        });
    }
    Ok(Registry {
        blocks,
        default_targets: targets_of(&registry["defaultTargets"]),
        optional_targets: registry["optionalTargets"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default(),
    })
}

/// The first 8 hex digits of the SHA-256 of a block's source text.
pub fn rev_of(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().take(4).map(|b| format!("{b:02x}")).collect()
}

fn end_line(name: &str) -> String {
    format!("<!-- /paddock:block {name} -->")
}

/// A marked block in a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    /// A marker has no partner.
    Broken,
    /// The block: its marker lines (indexes, markers included), its `rev` and its body.
    At {
        /// The begin marker's line.
        start: usize,
        /// The end marker's line.
        end: usize,
        /// The `rev` of the begin marker.
        rev: String,
        /// The lines between the markers.
        body: String,
    },
}

/// The marked block `name` in `text`, if any.
pub fn find_block(text: &str, name: &str) -> Option<Found> {
    let lines: Vec<&str> = text.split('\n').collect();
    let begin = Regex::new(&format!(r"\A<!-- paddock:block {} rev=([0-9a-f]{{8}}) -->\z", regex::escape(name))).ok()?;
    let end = end_line(name);
    let Some(start) = lines.iter().position(|l| begin.is_match(l)) else {
        return lines.iter().any(|l| l.contains(&end)).then_some(Found::Broken);
    };
    let Some(stop) = lines.iter().enumerate().position(|(i, l)| i > start && *l == end) else {
        return Some(Found::Broken);
    };
    let rev = begin
        .captures(lines[start])
        .and_then(|c| c.get(1))
        .map_or("", |m| m.as_str())
        .to_string();
    Some(Found::At {
        start,
        end: stop,
        rev,
        body: lines[start + 1..stop].join("\n"),
    })
}

/// The line range `[from, to)` of the section that starts at the `heading` line, to the next heading of the same or a higher level
/// (code fences respected) or the next block marker.
pub fn find_section(text: &str, heading: &str) -> Option<(usize, usize)> {
    let lines: Vec<&str> = text.split('\n').collect();
    let level = heading.bytes().take_while(|b| *b == b'#').count();
    let from = lines.iter().position(|l| l.trim_end_matches(jsre::is_js_space) == heading)?;
    let mut fence = false;
    let mut to = lines.len();
    for (i, line) in lines.iter().enumerate().skip(from + 1) {
        if line.starts_with("```") {
            fence = !fence;
        }
        if !fence {
            let hashes = line.bytes().take_while(|b| *b == b'#').count();
            if hashes > 0 && line.as_bytes().get(hashes) == Some(&b' ') && hashes <= level {
                to = i;
                break;
            }
            if line.starts_with("<!-- paddock:block ") {
                to = i;
                break;
            }
        }
    }
    Some((from, to))
}

fn body_of(block: &Block, config: &Config) -> String {
    strip_trailing_newlines(&fill(&block.text, config)).to_string()
}

fn wrap(block: &Block, config: &Config) -> String {
    format!(
        "<!-- paddock:block {} rev={} -->\n{}\n{}",
        block.name,
        rev_of(&block.text),
        body_of(block, config),
        end_line(&block.name)
    )
}

/// How a text stands against a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// In place and current.
    Ok,
    /// Not there.
    Missing,
    /// The section is there without markers (it may have drifted).
    Unmarked,
    /// Paddock's source changed since the copy.
    Outdated,
    /// Edited by hand inside its markers.
    Edited,
    /// A marker has no partner.
    Broken,
}

impl State {
    /// The name `sync` prints.
    pub fn name(self) -> &'static str {
        match self {
            State::Ok => "ok",
            State::Missing => "missing",
            State::Unmarked => "unmarked",
            State::Outdated => "outdated",
            State::Edited => "edited",
            State::Broken => "broken",
        }
    }
}

/// How `text` stands against `block`, and the whole file text with the block in place (what `sync --write` writes).
pub fn inspect(text: &str, block: &Block, config: &Config) -> (State, String) {
    let wanted = wrap(block, config);
    let body = body_of(block, config);
    let lines: Vec<&str> = text.split('\n').collect();
    match find_block(text, &block.name) {
        Some(Found::Broken) => return (State::Broken, text.to_string()),
        Some(Found::At {
            start,
            end,
            rev,
            body: found,
        }) => {
            let current = rev == rev_of(&block.text);
            let state = match (found == body, current) {
                (true, true) => State::Ok,
                (false, true) => State::Edited,
                _ => State::Outdated,
            };
            let mut out: Vec<&str> = lines[..start].to_vec();
            out.extend(wanted.split('\n'));
            out.extend(&lines[end + 1..]);
            return (state, out.join("\n"));
        }
        None => {}
    }
    // An unmarked whole-file block goes on top and the app's own text stays below it: sync never deletes what it did not write.
    if block.whole {
        return if jsre::trim(text).is_empty() {
            (State::Missing, format!("{wanted}\n"))
        } else {
            (State::Unmarked, format!("{wanted}\n\n{}", text.trim_start_matches('\n')))
        };
    }
    if let Some((from, mut to)) = block.heading.as_deref().and_then(|h| find_section(text, h)) {
        while to > from && jsre::trim(lines[to - 1]).is_empty() {
            to -= 1;
        }
        let mut out: Vec<&str> = lines[..from].to_vec();
        out.extend(wanted.split('\n'));
        out.extend(&lines[to..]);
        return (State::Unmarked, out.join("\n"));
    }
    let base = strip_trailing_newlines(text);
    let sep = if base.is_empty() { String::new() } else { format!("{base}\n\n") };
    (State::Missing, format!("{sep}{wanted}\n"))
}
