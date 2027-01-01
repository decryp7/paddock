//! What the loaded logs say about a text that may leave the computer: which of their names (hosts, users, files) stand
//! in it, and whether a piece of it stands in an event. The guard that asks (`crate::browser::leak`) and the half that
//! takes names out ([`super::compose_query`]) use the same functions.
//!
//! "Couldn't look" is an answer of its own: [`InLogs::NotKnown`] and [`NamesInText::not_checked`] carry the reason.

use debrief_core::api::FacetRequest;
use debrief_core::ports::{ReadQuery, Store, StoreActivity, StoreResult};
use debrief_core::query::Query;
use std::collections::BTreeSet;
use std::ops::Range;

/// Shortest name that is looked for, and shortest word that is asked for by itself.
const MIN_NAME_CHARS: usize = 3;
/// Most words of a text that are asked for; a text with more isn't checked for names as a whole.
const MAX_WORDS: usize = 200;
/// Most names one field may answer with (the stores' own limit of a facet).
const MAX_NAMES: usize = 1000;

/// Fields whose values are names of computers and people, and of their own programs (the loggers and sources of events).
const HOSTISH: &[&str] = &[
    "machinename",
    "host",
    "hostname",
    "machine",
    "computer",
    "computername",
    "server",
    "username",
    "user",
    "userid",
    "clientip",
    "instance",
    "instanceid",
    "logger",
    "loggername",
    "sourcecontext",
    "source",
    "sourcename",
    "provider",
    "providername",
    "application",
    "app",
    "service",
    "servicename",
    "program",
];

/// Whether a piece of text stands in the loaded logs.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum InLogs {
    Found,
    /// No event holds it in its message, exception or template. The values of fields can't be searched, so this never says that a text
    /// is harmless.
    NotFound,
    /// The logs couldn't be looked at: why.
    NotKnown(String),
}

/// The names of the loaded logs that stand in a text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[must_use]
pub struct NamesInText {
    /// As the logs write them, sorted.
    pub names: Vec<String>,
    /// More names of the logs may stand in the text: why that isn't known.
    pub not_checked: Option<String>,
}

pub(crate) fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// A text with its letters made small, to find names in it whatever their case.
struct SmallText<'a> {
    text: &'a str,
    /// The small letters, each with the range of the letter it came from ("İ" becomes two).
    letters: Vec<(char, Range<usize>)>,
}

fn small_letters(c: char) -> impl Iterator<Item = char> {
    // Greek has a small sigma of its own for the end of a word.
    c.to_lowercase().map(|l| if l == 'ς' { 'σ' } else { l })
}

impl<'a> SmallText<'a> {
    fn new(text: &'a str) -> Self {
        let letters = text
            .char_indices()
            .flat_map(|(i, c)| small_letters(c).map(move |l| (l, i..i + c.len_utf8())))
            .collect();
        SmallText { text, letters }
    }

    /// Where `name` stands as a whole.
    fn find(&self, name: &str) -> Vec<Range<usize>> {
        let want: Vec<char> = name.chars().flat_map(small_letters).collect();
        let mut out = Vec::new();
        if want.is_empty() {
            return out;
        }
        let mut at = 0;
        while let Some(here) = self.letters.get(at..at + want.len()) {
            let (start, last) = (here[0].1.start, &here[want.len() - 1].1);
            let hit = here.iter().zip(&want).all(|((c, _), w)| c == w)
                // Not in the middle of a letter that became several.
                && (at == 0 || self.letters[at - 1].1.start != start)
                && self.letters.get(at + want.len()).is_none_or(|(_, next)| next != last)
                && !self.text[..start].chars().next_back().is_some_and(is_word)
                && !self.text[last.end..].chars().next().is_some_and(is_word);
            if hit {
                out.push(start..last.end);
                at += want.len();
            } else {
                at += 1;
            }
        }
        out
    }
}

/// Where `name` stands in `text` as a whole word, whatever its case (byte ranges, in order).
pub fn find_name(text: &str, name: &str) -> Vec<Range<usize>> {
    SmallText::new(text).find(name)
}

/// What a name that stands in `text` holds at least one of. A word of three letters or more stands for itself. A
/// shorter one goes with what is next to it ("x-1": "x-", "-1"; "Al Bo": "al bo"), because alone it is in too many names.
fn needles(text: &str) -> BTreeSet<String> {
    let mut words: Vec<Range<usize>> = Vec::new();
    for (i, c) in text.char_indices().filter(|(_, c)| is_word(*c)) {
        match words.last_mut() {
            Some(w) if w.end == i => w.end += c.len_utf8(),
            _ => words.push(i..i + c.len_utf8()),
        }
    }
    let short = |w: &Range<usize>| text[w.clone()].chars().count() < MIN_NAME_CHARS;
    let mut out = BTreeSet::new();
    for (n, w) in words.iter().enumerate() {
        if !short(w) {
            out.insert(text[w.clone()].to_lowercase());
            continue;
        }
        if let Some(c) = text[..w.start].chars().next_back().filter(|c| !c.is_whitespace()) {
            out.insert(text[w.start - c.len_utf8()..w.end].to_lowercase());
        }
        match text[w.end..].chars().next() {
            Some(c) if c.is_whitespace() => {
                if let Some(next) = words.get(n + 1).filter(|next| short(next)) {
                    out.insert(text[w.start..next.end].to_lowercase());
                }
            }
            Some(c) => {
                out.insert(text[w.start..w.end + c.len_utf8()].to_lowercase());
            }
            None => {}
        }
    }
    out
}

/// Whether both stores make the same small letters of `word` (they use different libraries).
fn same_small_letters_everywhere(word: &str) -> bool {
    word.chars()
        .all(|c| !matches!(c, 'Σ' | 'ς') && c.to_lowercase().map(char::len_utf8).eq([c.len_utf8()]))
}

fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Keeps the first reason.
fn because(reason: &mut Option<String>, why: impl Into<String>) {
    reason.get_or_insert_with(|| why.into());
}

/// Why the logs can't be known completely now, if they can't.
fn reading_in(store: &dyn Store) -> Option<String> {
    match store.store_overview() {
        Ok(o) if o.activity == StoreActivity::Importing => Some("logs are still being read in".into()),
        Ok(_) => None,
        Err(e) => Some(format!("the store doesn't say whether logs are still being read in: {e}")),
    }
}

/// The names of host and user fields, and of files and folders, that stand in `text`. Of a path only the parts count
/// that look like a name (with digits, hyphens or underscores); plain words are not private.
pub fn names_in(store: &dyn Store, text: &str) -> NamesInText {
    let needles = needles(text);
    if needles.is_empty() {
        return NamesInText::default();
    }
    let mut not_checked = reading_in(store);
    if !text.split(|c| !is_word(c)).all(same_small_letters_everywhere) {
        because(
            &mut not_checked,
            "a word in it has a letter whose small form isn't the same everywhere",
        );
    }
    let small = SmallText::new(text);
    let mut names = BTreeSet::new();
    let mut keep = |name: &str| {
        if name.chars().count() >= MIN_NAME_CHARS && !small.find(name).is_empty() {
            names.insert(name.to_string());
        }
    };
    match store.summary() {
        Err(e) => because(&mut not_checked, format!("the names in your logs can't be read: {e}")),
        Ok(summary) => {
            for s in &summary.sources {
                for seg in s.path.split(['/', '\\']) {
                    let stem = seg.split('.').next().unwrap_or(seg);
                    for part in [seg, stem] {
                        if part.len() >= 4 && part.chars().any(|c| c.is_ascii_digit() || c == '-' || c == '_') {
                            keep(part);
                        }
                    }
                }
            }
            let hostish = summary
                .fields
                .result()
                .iter()
                .filter(|f| HOSTISH.contains(&f.name.to_lowercase().as_str()));
            if !summary.fields.is_complete() {
                because(
                    &mut not_checked,
                    "your logs have more fields than Debrief can list, and names in the others can't be read",
                );
            }
            if needles.len() > MAX_WORDS {
                because(&mut not_checked, format!("it has more than {MAX_WORDS} different words"));
            } else {
                for field in hostish {
                    match names_of(store, &field.name, &needles) {
                        Ok((values, all)) => {
                            values.iter().for_each(|v| {
                                keep(v);
                                own_parts(v).for_each(&mut keep);
                            });
                            if !all {
                                because(
                                    &mut not_checked,
                                    format!("more than {MAX_NAMES} names in \"{}\" look like a word in it", field.name),
                                );
                            }
                        }
                        Err(e) => because(&mut not_checked, format!("the names in \"{}\" can't be read: {e}", field.name)),
                    }
                }
            }
        }
    }
    NamesInText {
        names: names.into_iter().collect(),
        not_checked,
    }
}

/// The parts of a dotted name that may stand alone in a text: of `Contoso.Orders.PaymentService` its words that aren't everybody's.
fn own_parts(name: &str) -> impl Iterator<Item = &str> {
    let public = super::privacy::is_public_name(name);
    name.split('.')
        .filter(move |part| !public && part.len() < name.len() && part.chars().count() >= 4 && !super::leaving::is_common(part))
}

/// The values of `field` that hold one of `needles`, and whether these are all.
fn names_of(store: &dyn Store, field: &str, needles: &BTreeSet<String>) -> StoreResult<(Vec<String>, bool)> {
    let any: Vec<String> = needles.iter().map(|n| format!("`{field}` contains {}", quoted(n))).collect();
    let facet = store.facet(&FacetRequest {
        query: Query {
            ql: any.join(" or "),
            ..Query::default()
        },
        field: field.to_string(),
        limit: MAX_NAMES,
        search: String::new(),
    })?;
    let all = facet.values.is_complete();
    Ok((facet.values.into_result().into_iter().map(|v| v.value).collect(), all))
}

/// Events that are read to tell whether a text stands in their templates.
const EVENTS_OF_A_TEXT: usize = 20;

/// Whether an event of the loaded logs holds `value` in its message or exception. What stands in the template of every event that was
/// found is the program's own text and not from the logs.
pub fn in_logs(store: &dyn Store, value: &str) -> InLogs {
    let value = value.trim();
    let query = Query {
        text: value.to_string(),
        ..Query::default()
    };
    let found = store.read(&ReadQuery::first(query, EVENTS_OF_A_TEXT).rows_only());
    let small = value.to_lowercase();
    match found {
        Ok(page) => {
            let of_the_program = |template: &Option<String>| template.as_ref().is_some_and(|t| t.to_lowercase().contains(&small));
            if page.rows.iter().all(|event| of_the_program(&event.template)) {
                InLogs::NotFound
            } else {
                InLogs::Found
            }
        }
        Err(e) => InLogs::NotKnown(format!("the search in the logs failed: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_found_as_a_whole_word_whatever_the_case_of_its_letters() {
        let at = |text: &str, name: &str| find_name(text, name).into_iter().map(|r| text[r].to_string()).collect::<Vec<_>>();
        assert_eq!(at("WEB02x and xWEB02, web02 and WEB02.", "Web02"), ["web02", "WEB02"]);
        assert_eq!(at("İ WEB02", "web02"), ["WEB02"], "a letter that becomes two when small");
        assert_eq!(at("for Anna Berg.", "anna berg"), ["Anna Berg"]);
        assert!(at("at İZMİR-1", "izmir-1").is_empty(), "a dotted İ isn't a plain i");
        assert_eq!(at("at İZMİR-1", "İzmİr-1"), ["İZMİR-1"]);
        assert_eq!(at("ΟΔΟΣ", "οδος"), ["ΟΔΟΣ"]);
        assert!(at("İ", "i").is_empty() && at("abc", "").is_empty() && at("", "abc").is_empty());
    }

    #[test]
    fn every_name_in_a_text_holds_one_of_the_words_that_are_asked_for() {
        let asked = |text: &str| needles(text).into_iter().collect::<Vec<_>>();
        assert_eq!(asked("Timeout on WEB-02, x-1"), ["-02", "-1", "02,", "timeout", "web", "x-"]);
        assert_eq!(asked("is it up"), ["is it", "it up"]);
        assert!(asked("a -- !").is_empty());
        for (text, name) in [
            ("from 10.0.0.5:80", "10.0.0.5"),
            ("x-1-y", "x-1"),
            ("by Al Bo now", "Al Bo"),
            ("by ab$ now", "ab$"),
            ("by Anna Berg", "anna berg"),
        ] {
            assert!(!find_name(text, name).is_empty(), "{name} stands in {text}");
            assert!(
                needles(text).iter().any(|n| name.to_lowercase().contains(n.as_str())),
                "{name} in {text}: {:?}",
                needles(text)
            );
        }
    }

    #[test]
    fn letters_that_the_stores_may_make_small_in_two_ways_are_told_apart() {
        for same in ["WEB02", "Müller", "straße", "x"] {
            assert!(same_small_letters_everywhere(same), "{same}");
        }
        // The last one is the sign for kelvin.
        for not in ["İzmir", "ΟΔΟΣ", "\u{212a}"] {
            assert!(!same_small_letters_everywhere(not), "{not}");
        }
    }
}
