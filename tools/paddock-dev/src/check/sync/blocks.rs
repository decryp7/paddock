//! The shared doc blocks as text. A block is a section of Markdown that `docs/blocks` or `docs/rules.md` owns and an app's document holds
//! as a copy between two markers:
//!
//! ```text
//! <!-- paddock:block where-logic-lives rev=1a2b3c4d -->
//! ## Where logic lives ...
//! <!-- /paddock:block where-logic-lives -->
//! ```
//!
//! `rev` is the first 8 hex digits of the SHA-256 of the source, so an outdated copy and a hand edit are told apart. The app keeps its own
//! sections outside the markers. This module only decides; [`super`] reads and writes. `conformance/src/sync/blocks.mjs` is the same in
//! JavaScript until roadmap 1705 (docs/known-copies.toml, mechanism `doc-blocks`).

use crate::check::jsre;
use crate::ci_server::{REAL, REPO};
use regex::Regex;
use sha2::{Digest, Sha256};
use std::sync::LazyLock;

/// Where the rules' own links lead from an app's document: `docs/` of main on the server.
static DOCS_URL: LazyLock<String> = LazyLock::new(|| format!("{REAL}/{REPO}/src/branch/main/docs/"));

/// One block, its source text loaded.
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

/// An app as the texts name it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppNames {
    /// The id, `{{app}}`.
    pub id: String,
    /// The name people see, `{{AppName}}`.
    pub shown: String,
}

impl AppNames {
    /// `text` with the placeholders filled; an unknown `{{x}}` is left alone so it shows up in a diff.
    fn fill(&self, text: &str) -> String {
        text.replace("{{AppName}}", &self.shown).replace("{{app}}", &self.id)
    }
}

fn without_last_newlines(text: &str) -> &str {
    text.trim_end_matches('\n')
}

/// Text with LF line endings, no blanks at the ends of lines and one final newline: what is compared.
pub fn normalise(text: &str) -> String {
    let lf = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = lf.split('\n').map(|l| l.trim_end_matches([' ', '\t'])).collect();
    format!("{}\n", without_last_newlines(&lines.join("\n")))
}

static LINK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"\]\(([^){}]+)\)", jsre::WS)).unwrap_or_else(|e| panic!("the link pattern: {e}")));

/// How many `#` a heading line begins with; 0 for a line that is no heading.
fn level(line: &str) -> usize {
    let hashes = line.bytes().take_while(|b| *b == b'#').count();
    if line.as_bytes().get(hashes) == Some(&b' ') { hashes } else { 0 }
}

/// The block `rules` made from docs/rules.md: its sections, each one level down, with links that also work from an app's folder.
pub fn from_rules(rules: &str) -> Result<String, String> {
    let text = normalise(rules);
    let lines: Vec<&str> = text.split('\n').collect();
    let first = lines
        .iter()
        .position(|l| l.starts_with("## "))
        .ok_or("docs/rules.md has no \"## \" section")?;
    let mut fence = false;
    let mut body = Vec::with_capacity(lines.len());
    for line in &lines[first..] {
        if line.starts_with("```") {
            fence = !fence;
        }
        let deeper = if !fence && level(line) >= 2 { "#" } else { "" };
        let line = LINK.replace_all(line, |c: &regex::Captures<'_>| {
            let to = &c[1];
            let stays = ["http:", "https:", "#", "mailto:"].iter().any(|p| to.starts_with(p));
            if stays { c[0].to_string() } else { format!("]({}{to})", *DOCS_URL) }
        });
        body.push(format!("{deeper}{line}"));
    }
    Ok(format!(
        "## Paddock rules (binding)\n\nThe family's binding rules, copied from [paddock/docs/rules.md]({}rules.md) (the source; update there first). Where an older rule in this file disagrees, these win.\n\n{}\n",
        *DOCS_URL,
        without_last_newlines(&body.join("\n"))
    ))
}

/// The first 8 hex digits of the SHA-256 of a block's source text.
pub fn rev_of(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().take(4).map(|b| format!("{b:02x}")).collect()
}

fn end_line(name: &str) -> String {
    format!("<!-- /paddock:block {name} -->")
}

/// The `rev` of `line` when it is the begin marker of block `name`.
fn begins<'l>(line: &'l str, name: &str) -> Option<&'l str> {
    let rev = line
        .strip_prefix("<!-- paddock:block ")?
        .strip_prefix(name)?
        .strip_prefix(" rev=")?
        .strip_suffix(" -->")?;
    (rev.len() == 8 && rev.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))).then_some(rev)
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
    /// The source changed since the copy.
    Outdated,
    /// Edited by hand inside its markers.
    Edited,
    /// A marker has no partner, so nobody can say where the block ends: a person repairs it.
    Broken,
}

impl State {
    /// The word that the command prints.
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

/// The lines `[from, to)` of the section that starts at the `heading` line: to the next heading of the same or a higher level outside a
/// code fence, or the next block, without the blank lines at its end.
fn section(lines: &[&str], heading: &str) -> Option<(usize, usize)> {
    let from = lines.iter().position(|l| l.trim_end_matches(jsre::is_js_space) == heading)?;
    let mut fence = false;
    let mut to = lines.len();
    for (i, line) in lines.iter().enumerate().skip(from + 1) {
        if line.starts_with("```") {
            fence = !fence;
        }
        if !fence && ((1..=level(heading)).contains(&level(line)) || line.starts_with("<!-- paddock:block ")) {
            to = i;
            break;
        }
    }
    while to > from && jsre::trim(lines[to - 1]).is_empty() {
        to -= 1;
    }
    Some((from, to))
}

/// How `text` stands against `block`, and the whole text with the block in place.
pub fn inspect(text: &str, block: &Block, app: &AppNames) -> (State, String) {
    let rev = rev_of(&block.text);
    let filled = app.fill(&block.text);
    let body = without_last_newlines(&filled);
    let end = end_line(&block.name);
    let wanted = format!("<!-- paddock:block {} rev={rev} -->\n{body}\n{end}", block.name);
    let lines: Vec<&str> = text.split('\n').collect();
    let instead_of = |from: usize, to: usize| [&lines[..from], &[wanted.as_str()], &lines[to..]].concat().join("\n");

    let begin = lines
        .iter()
        .enumerate()
        .find_map(|(i, l)| begins(l, &block.name).map(|rev| (i, rev)));
    if let Some((from, marked)) = begin {
        let Some(len) = lines[from + 1..].iter().position(|l| *l == end) else {
            return (State::Broken, text.to_string());
        };
        let to = from + 1 + len;
        let state = match (lines[from + 1..to].join("\n") == body, marked == rev) {
            (true, true) => State::Ok,
            (false, true) => State::Edited,
            (_, false) => State::Outdated,
        };
        return (state, instead_of(from, to + 1));
    }
    if lines.iter().any(|l| l.contains(&end)) {
        return (State::Broken, text.to_string());
    }
    // A whole-file block goes on top and the app's own text stays below it: nothing that this did not write is taken away.
    if block.whole {
        return if jsre::trim(text).is_empty() {
            (State::Missing, format!("{wanted}\n"))
        } else {
            (State::Unmarked, format!("{wanted}\n\n{}", text.trim_start_matches('\n')))
        };
    }
    if let Some((from, to)) = block.heading.as_deref().and_then(|h| section(&lines, h)) {
        return (State::Unmarked, instead_of(from, to));
    }
    let own = without_last_newlines(text);
    let gap = if own.is_empty() { "" } else { "\n\n" };
    (State::Missing, format!("{own}{gap}{wanted}\n"))
}
