//! The search before a question: what is written down already in the entries, the decision records and the notes.

use crate::entry::{Entry, Kind, State};
use crate::roadmap::{Refusal, Roadmap};
use crate::settings::Settings;
use crate::sight::{Sight, Text};
use std::collections::BTreeSet;

/// Shorter words say nothing about what a text is about.
const SHORTEST: usize = 4;
/// Words that stand in most questions and say nothing about what one is about.
const EMPTY: [&str; 34] = [
    "about", "after", "also", "away", "before", "been", "both", "could", "does", "every", "first",
    "from", "have", "into", "later", "more", "next", "only", "other", "should", "than", "that",
    "their", "them", "then", "there", "this", "until", "what", "when", "where", "which", "with",
    "would",
];
/// The most hits that are shown.
const MOST_HITS: usize = 10;
/// The most characters of a hit's wording.
const MOST_WORDING: usize = 160;

/// A place that has at least half of the words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// The number of an entry, or a file and its line.
    pub place: String,
    /// The day of the entry, or the first one written in the hit or in the file's name.
    pub day: Option<String>,
    /// How many of the words it has.
    pub has: usize,
    /// What it says.
    pub wording: String,
}

/// What a search found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The words that were looked for.
    pub words: Vec<String>,
    /// The best hits, the best first.
    pub hits: Vec<Hit>,
    /// How many more there are.
    pub more: usize,
    /// Whether an entry is among all of them; the best one is then among `hits`. A note alone decides nothing.
    pub in_an_entry: bool,
}

/// Searches the entries, open and finished, and `texts` for the words of `question`. A hit has at least half of them; words under four
/// letters and the ones every question has do not count.
///
/// # Errors
///
/// No word is long enough.
pub fn find(map: &Roadmap, texts: &[Text], question: &str) -> Result<Found, Refusal> {
    let mut words: Vec<String> = Vec::new();
    for word in words_of(question).filter(|w| w.chars().count() >= SHORTEST) {
        if !EMPTY.contains(&word.as_str()) && !words.contains(&word) {
            words.push(word);
        }
    }
    if words.is_empty() {
        return Err(Refusal::new(
            "There is no word in it to look for",
            "Say what it is about.",
        ));
    }
    let enough = words.len().div_ceil(2);
    // Beside each hit how much its place says: a decision, other work, a text.
    let mut hits: Vec<(u8, Hit)> = Vec::new();
    for e in map.all() {
        let has = count(&words, &all_of(e));
        if has >= enough {
            let hit = Hit {
                place: format!("{} ({})", e.id, e.state.word()),
                day: Some(e.added.to_string()),
                has,
                wording: cut(&wording(e, &words)),
            };
            hits.push((if e.kind == Kind::Decision { 2 } else { 1 }, hit));
        }
    }
    for t in texts {
        for (line, part) in parts(&t.text) {
            let has = count(&words, &part.join("\n"));
            if has < enough {
                continue;
            }
            // The line of it that says most, the first of them when several do.
            let at = (0..part.len())
                .rev()
                .max_by_key(|at| count(&words, part[*at]))
                .unwrap_or_default();
            let hit = Hit {
                place: format!("{}:{}", t.file, line + at),
                day: part
                    .iter()
                    .copied()
                    .chain([t.file.as_str()])
                    .find_map(crate::ends::first_day),
                has,
                wording: cut(part[at].trim()),
            };
            hits.push((0, hit));
        }
    }
    hits.sort_by(|(a_says, a), (b_says, b)| {
        (b.has, b_says, &b.day)
            .cmp(&(a.has, a_says, &a.day))
            .then_with(|| a.place.cmp(&b.place))
    });
    let more = hits.len().saturating_sub(MOST_HITS);
    let entry = hits.iter().position(|(says, _)| *says > 0);
    if let Some(at) = entry.filter(|at| *at >= MOST_HITS) {
        hits.swap(at, MOST_HITS - 1);
    }
    hits.truncate(MOST_HITS);
    Ok(Found {
        words,
        hits: hits.into_iter().map(|(_, h)| h).collect(),
        more,
        in_an_entry: entry.is_some(),
    })
}

impl Found {
    /// The hits as lines, or that nothing was found with these words. That is never "not decided yet".
    pub fn text(&self) -> String {
        let of = self.words.len();
        if self.hits.is_empty() {
            return format!("nothing found with these words: {}", self.words.join(", "));
        }
        let mut lines: Vec<String> = self
            .hits
            .iter()
            .map(|h| {
                let day = h.day.as_deref().unwrap_or("-");
                format!("{}/{of}  {day:<10}  {}  {}", h.has, h.place, h.wording)
            })
            .collect();
        if self.more > 0 {
            lines.push(format!("and {} more", self.more));
        }
        lines.join("\n")
    }
}

fn words_of(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
}

/// A word without the ending of a verb or of a plural: `pausing`, `paused` and `pause` are `paus`. What would leave less than a word
/// (`string`, `need`) stays whole.
fn stem(word: &str) -> &str {
    for ending in ["ing", "ed", "es", "s", "e"] {
        let Some(rest) = word.strip_suffix(ending) else {
            continue;
        };
        if rest.chars().count() < 3 || !rest.contains(['a', 'e', 'i', 'o', 'u', 'y']) {
            continue;
        }
        // `running`: the letter doubled before the ending belongs to it.
        let mut last = rest.chars().rev();
        let twice =
            matches!((last.next(), last.next()), (Some(a), Some(b)) if a == b && a.is_ascii());
        let doubled = twice && matches!(ending, "ing" | "ed") && rest.len() > 3;
        return if doubled {
            &rest[..rest.len() - 1]
        } else {
            rest
        };
    }
    word
}

/// How many of `words` stand in `text`, also as the beginning of a longer word or with another ending.
fn count(words: &[String], text: &str) -> usize {
    let there: BTreeSet<String> = words_of(text).collect();
    let same = |w: &str, t: &str| {
        t.starts_with(w)
            || stem(t) == stem(w)
            || (t.chars().count() >= SHORTEST && w.starts_with(t) && w.len() - t.len() <= 2)
    };
    words
        .iter()
        .filter(|w| there.iter().any(|t| same(w, t)))
        .count()
}

fn all_of(e: &Entry) -> String {
    let texts = [&e.source, &e.note, &e.done_when, &e.evidence];
    let mut all = vec![e.title.clone()];
    all.extend(texts.into_iter().flatten().cloned());
    all.extend(e.branch.iter().chain(&e.adr).chain(&e.tags).cloned());
    all.join("\n")
}

/// The title, and what else of the entry has more of the words than it.
fn wording(e: &Entry, words: &[String]) -> String {
    let in_title = count(words, &e.title);
    let better = [&e.note, &e.evidence, &e.source]
        .into_iter()
        .flatten()
        .find(|t| count(words, t) > in_title);
    match better {
        Some(text) => format!("{} | {}", e.title, text.replace('\n', " ")),
        None => e.title.clone(),
    }
}

fn cut(text: &str) -> String {
    if text.chars().count() <= MOST_WORDING {
        return text.into();
    }
    let short: String = text.chars().take(MOST_WORDING - 3).collect();
    format!("{short}...")
}

/// The parts of a text that stand for themselves (a paragraph, a list item, a heading, a table row), each with the number of its first
/// line.
fn parts(text: &str) -> Vec<(usize, Vec<&str>)> {
    let mut all: Vec<(usize, Vec<&str>)> = Vec::new();
    let mut open = false;
    for (at, line) in text.lines().enumerate() {
        let start = line.trim_start();
        let digits = start.bytes().take_while(u8::is_ascii_digit).count();
        let begins = ["#", "- ", "* ", "|", "[["]
            .iter()
            .any(|s| start.starts_with(s))
            || (digits > 0 && start[digits..].starts_with(". "));
        if start.is_empty() {
            open = false;
        } else if open && !begins {
            if let Some((_, lines)) = all.last_mut() {
                lines.push(line);
            }
        } else {
            all.push((at + 1, vec![line]));
            open = !start.starts_with('#');
        }
    }
    all
}

/// Everything about one decision record: its entries, its texts and the branches that change them. `id` is its number, or with the name
/// of its folder (`site/0012`).
///
/// # Errors
///
/// The settings have no folder of that name, or the number has signs no record has.
pub fn about_record(
    map: &Roadmap,
    settings: &Settings,
    sight: &dyn Sight,
    id: &str,
) -> Result<Vec<String>, Refusal> {
    let (name, last) = match id.split_once('/') {
        Some((name, rest)) => (Some(name), rest.rsplit('/').next().unwrap_or(rest)),
        None => (None, id),
    };
    let key = crate::watch::key(last);
    let sound = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.');
    let folders: Vec<(&String, &String)> = settings
        .adr
        .iter()
        .filter(|(n, _)| name.is_none_or(|name| name == *n))
        .collect();
    if key.is_empty() || !key.chars().all(sound) || folders.is_empty() {
        let first = settings.adr.keys().next().map_or("adr", String::as_str);
        return Err(Refusal::new(
            format!("{id} is no decision record of this project"),
            format!("Name it like {first}/0012; the folders are in `adr` of settings.toml."),
        ));
    }
    let about = |other: &str| {
        let rest = other.strip_prefix(key);
        rest.is_some_and(|r| r.is_empty() || r.starts_with('-'))
    };
    let mut lines = Vec::new();
    for (name, folder) in folders {
        let mine = |a: &String| {
            a.split_once('/').is_some_and(|(n, rest)| {
                n == name && about(rest.rsplit('/').next().unwrap_or(rest))
            })
        };
        let entries: Vec<&Entry> = map.all().filter(|e| e.adr.iter().any(mine)).collect();
        let seen = sight.record(folder, key);
        let nothing = seen
            .as_ref()
            .is_ok_and(|r| r.files.is_empty() && r.branches.is_empty());
        if entries.is_empty() && nothing {
            continue;
        }
        lines.push(format!("{name}/{key}"));
        lines.extend(entries.iter().map(|e| {
            let state = settings.name(e.state);
            format!("  entry   {} {state:<9} {}", e.id, e.title)
        }));
        match seen {
            Ok(r) => {
                lines.extend(r.files.iter().map(|f| format!("  text    {f}")));
                let branch = |(b, commit): &(String, String)| format!("  branch  {b}: {commit}");
                lines.extend(r.branches.iter().map(branch));
            }
            Err(why) => lines.push(format!("  not measured: texts and branches ({why})")),
        }
    }
    if lines.is_empty() {
        lines.push(format!("There is nothing about {id}"));
    }
    Ok(lines)
}

/// A question that waits for an answer.
pub(crate) fn is_open_question(e: &Entry) -> bool {
    e.kind == Kind::Question && matches!(e.state, State::Inbox | State::Next)
}
