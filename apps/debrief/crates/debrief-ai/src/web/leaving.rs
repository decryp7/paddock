//! What may leave the computer: the one reading of every text that goes to the web, whoever wrote it. A text is cut into parts and every
//! part gets a [`Verdict`]; what leaves is put together from the harmless parts ([`LeakReport::leaving`]), never from the text itself.
//!
//! The rules, in this order:
//! 1. A part that [`super::privacy`] recognises (an address, a path, a key, a user name) is taken out.
//! 2. So is a name that the loaded logs know, whatever it looks like, and a run of words that stands in an event and not in its template.
//! 3. Of the rest, these are harmless: the ordinary words that Debrief knows, type names made of them, known error codes, and plain numbers
//!    of up to three digits. A word that merely looks like one is not: it may be a name.
//!    A sign that makes a name of a word (`@` and the like) belongs to it, so neither of them is harmless.
//!
//!    What stands between two spaces leaves or stays as a whole ([`whole_pieces`]): no half of it goes because that half looks harmless.
//! 4. Everything else is [`Verdict::NotKnown`]: it stays here, and the user sees it and can let it go.

use super::privacy::private_ranges;
use super::terms::{find_name, InLogs, NamesInText};
use debrief_core::names::segment::{split_raw, Vocabulary};
use serde::Serialize;
use std::collections::HashSet;
use std::ops::Range;
use std::sync::OnceLock;

/// Words of a run that is looked up in the logs at once.
const SENTENCE_WORDS: usize = 5;
/// The same for writing without spaces between words: letters.
const SENTENCE_LETTERS: usize = 10;
/// Most runs that are looked up for one text (each is a search of the logs).
pub const MAX_LOOKUPS: usize = 40;
/// A number of up to so many digits is harmless.
const SMALL_NUMBER_DIGITS: usize = 3;
/// A text holds at most so many harmless numbers; of more, none is.
const MAX_SMALL_NUMBERS: usize = 2;

/// Why a part is harmless.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Harmless {
    /// Spaces and ASCII punctuation between parts.
    Between,
    /// Words of the lists that Debrief brings, alone or put together (`FileNotFoundException`).
    KnownWord,
    /// An error code of the list that Debrief brings.
    KnownCode,
    SmallNumber,
    /// Debrief's own text, or an address on a page that this chat has loaded.
    FromTheWeb,
}

/// What is known about one part of a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "is", content = "what")]
pub enum Verdict {
    Harmless(Harmless),
    /// Recognised as private by its form: what it is ("file paths").
    Private(&'static str),
    /// A name that the logs know (a computer, a person, a source, a file).
    LogName,
    /// Words that stand in an event of the logs.
    LogText,
    NotKnown,
}

/// How a text is cut into parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// Words for a search or a text field.
    Text,
    /// An address, in which every separator parts two words. Its first `host` bytes name the site, which the user is asked about before the
    /// first visit: of them only a name that the logs know stays.
    Address { host: usize },
}

/// A part of a read text, with its verdict. It can't be made without one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    text: String,
    verdict: Verdict,
}

impl Segment {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn verdict(&self) -> Verdict {
        self.verdict
    }

    pub fn is_harmless(&self) -> bool {
        matches!(self.verdict, Verdict::Harmless(_))
    }
}

/// A read text: all its parts in order, and why more of it may be from the logs.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LeakReport {
    segments: Vec<Segment>,
    /// The parts when the sentences of the logs in it go too; `None` when it holds none.
    #[serde(skip)]
    with_sentences: Option<Vec<Segment>>,
    /// Not everything could be looked up in the logs: why.
    #[serde(skip_serializing_if = "Option::is_none")]
    not_checked: Option<String>,
}

impl LeakReport {
    /// A text that holds nothing of the user: Debrief made it, or the web did.
    pub(crate) fn from_the_web(text: &str) -> LeakReport {
        LeakReport {
            segments: vec![Segment {
                text: text.to_string(),
                verdict: Verdict::Harmless(Harmless::FromTheWeb),
            }],
            with_sentences: None,
            not_checked: None,
        }
    }

    /// This report, and why more of the text may be from the logs.
    pub(crate) fn because(mut self, not_checked: Option<String>) -> LeakReport {
        self.not_checked = not_checked;
        self
    }

    /// An address of a page that was loaded: the web's own text but for the names that the logs know.
    pub(crate) fn linked(text: &str, names: &NamesInText) -> LeakReport {
        let known = names
            .names
            .iter()
            .flat_map(|name| find_name(text, name))
            .map(|range| (range, Verdict::LogName))
            .collect();
        LeakReport {
            segments: covering(text, merged(known), Harmless::FromTheWeb),
            with_sentences: None,
            not_checked: names.not_checked.clone(),
        }
    }

    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }

    pub fn not_checked(&self) -> Option<&str> {
        self.not_checked.as_deref()
    }

    /// The parts that stay here.
    pub fn staying(&self) -> impl Iterator<Item = &Segment> {
        self.segments.iter().filter(|s| !s.is_harmless())
    }

    /// The user has to see the text before it may leave as it is.
    pub fn any(&self) -> bool {
        self.not_checked.is_some() || self.staying().next().is_some()
    }

    /// The harmless parts, with one space for each gap; what stands between two parts goes with them only when words are left beside it.
    pub fn leaving(&self) -> String {
        harmless_parts(&self.segments)
    }

    /// What would leave with the sentences that stand in the logs, for the user to let go this once: names, private parts and what isn't
    /// known still stay. `None` when the text holds no such sentence.
    pub fn leaving_with_sentences(&self) -> Option<String> {
        self.with_sentences.as_deref().map(harmless_parts).filter(|text| !text.is_empty())
    }

    /// What [`Self::leaving`] leaves out, for the user: how many of each kind, and by itself every sentence of the logs and every part that
    /// isn't known.
    pub fn left_out(&self) -> Vec<String> {
        let mut counts: Vec<(&'static str, usize)> = Vec::new();
        let mut shown: Vec<String> = Vec::new();
        for part in self.staying() {
            let by_itself = match part.verdict {
                Verdict::Private(kind) => Err(kind),
                Verdict::LogName => Err("names from your logs"),
                Verdict::LogText => Ok(format!("from your logs: {}", part.text.trim())),
                // A sign that nobody can see is named by its number.
                Verdict::NotKnown | Verdict::Harmless(_) if !part.text.chars().any(char::is_alphanumeric) => {
                    Ok(format!("not known: {}", part.text.trim().escape_debug()))
                }
                Verdict::NotKnown | Verdict::Harmless(_) => Ok(format!("not known: {}", part.text.trim())),
            };
            let kind = match by_itself {
                Err(kind) => kind,
                Ok(text) => {
                    if !shown.contains(&text) {
                        shown.push(text);
                    }
                    continue;
                }
            };
            match counts.iter_mut().find(|(k, _)| *k == kind) {
                Some((_, n)) => *n += 1,
                None => counts.push((kind, 1)),
            }
        }
        counts.into_iter().map(|(kind, n)| format!("{n} {kind}")).chain(shown).collect()
    }
}

/// The harmless ones of `segments`, with one space for each gap.
fn harmless_parts(segments: &[Segment]) -> String {
    let text: String = segments
        .iter()
        .map(|s| if s.is_harmless() { s.text.as_str() } else { " " })
        .collect();
    text.split_whitespace()
        .filter(|word| word.chars().any(char::is_alphanumeric))
        .collect::<Vec<_>>()
        .join(" ")
        .trim_matches(|c: char| matches!(c, ',' | ';' | ':' | '=' | '-'))
        .to_string()
}

/// The words and codes of `known.txt`, in small letters.
fn known() -> &'static HashSet<String> {
    static KNOWN: OnceLock<HashSet<String>> = OnceLock::new();
    KNOWN.get_or_init(|| {
        include_str!("known.txt")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .flat_map(str::split_whitespace)
            .map(str::to_lowercase)
            .collect()
    })
}

/// Whether `word` is one of everybody's words, so that it names nothing by itself.
pub(super) fn is_common(word: &str) -> bool {
    is_known_word(&word.to_lowercase())
}

/// Words of debrief-core's list that can name a person, a place or a firm. Left in the list: words that are everyday words or months too
/// ("young", "art", "june").
const NAMES: [&str; 15] = [
    "america",
    "australia",
    "california",
    "canada",
    "china",
    "ebay",
    "john",
    "london",
    "san",
    "texas",
    "uk",
    "usa",
    "washington",
    "yahoo",
    "york",
];

fn is_known_word(small: &str) -> bool {
    static WORDS: OnceLock<Vocabulary> = OnceLock::new();
    if NAMES.contains(&small) {
        return false;
    }
    WORDS.get_or_init(Vocabulary::builtin).is_common(small) || known().contains(small)
}

/// The verdict of one part that no rule recognises and no log knows. `core` holds no space and no punctuation at its ends.
fn verdict_of(core: &str) -> Verdict {
    let small = core.to_lowercase();
    if known().contains(&small) {
        return Verdict::Harmless(if small.chars().any(|c| c.is_ascii_digit() || c == '_') {
            Harmless::KnownCode
        } else {
            Harmless::KnownWord
        });
    }
    if core.chars().all(|c| c.is_ascii_digit()) {
        return if core.len() <= SMALL_NUMBER_DIGITS {
            Verdict::Harmless(Harmless::SmallNumber)
        } else {
            Verdict::NotKnown
        };
    }
    let pieces = split_raw(core);
    // `split_raw` reads the start of a long part only, and a part of signs alone has no piece.
    let read: usize = pieces.iter().map(|p| p.chars().count()).sum();
    let whole = read > 0 && read >= core.chars().filter(|c| c.is_alphanumeric()).count();
    // `FileNotFoundException` and `System.Net` are made of words; what has other signs in it is a name of its own.
    let letters = core.chars().all(|c| c.is_alphabetic() || matches!(c, '.' | '\'' | '’'));
    if letters && whole && pieces.iter().all(|p| is_known_word(p)) {
        return Verdict::Harmless(Harmless::KnownWord);
    }
    Verdict::NotKnown
}

/// Signs that make a name or a path of the word beside them: an account, a share, a home folder. Such a sign that touches its word is
/// judged with it, so no list of words knows the two. One between spaces says nothing. In an address `/` only parts two words.
fn makes_a_name(c: char, exit: Exit) -> bool {
    matches!(c, '@' | '\\' | '$' | '~') || (c == '/' && exit == Exit::Text)
}

/// Whether `c` belongs to a word, also at its ends.
fn of_word(c: char, exit: Exit) -> bool {
    c.is_alphanumeric() || makes_a_name(c, exit)
}

/// Whether `c` parts two words: a space in a text, every separator in an address.
fn parts_words(c: char, exit: Exit) -> bool {
    match exit {
        Exit::Text => c.is_whitespace(),
        Exit::Address { .. } => !of_word(c, exit),
    }
}

/// The ranges of `text` that are words (`Text`: between spaces, without the punctuation at their ends; `Address`: between separators).
fn words(text: &str, exit: Exit) -> Vec<Range<usize>> {
    words_between(text, |c| parts_words(c, exit), |c| of_word(c, exit))
}

/// The ranges of `text` between what `ends_word`, from the first to the last sign that is `of_word`.
fn words_between(text: &str, ends_word: impl Fn(char) -> bool, of_word: impl Fn(char) -> bool) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices().chain([(text.len(), ' ')]) {
        match (start, ends_word(c)) {
            (None, false) => start = Some(i),
            (Some(s), true) => {
                let word = &text[s..i];
                let inner = word.trim_matches(|c: char| !of_word(c));
                if inner.contains(char::is_alphanumeric) {
                    let at = s + word.len() - word.trim_start_matches(|c: char| !of_word(c)).len();
                    out.push(at..at + inner.len());
                }
                start = None;
            }
            _ => {}
        }
    }
    out
}

/// Writing that puts no spaces between its words.
fn without_spaces(c: char) -> bool {
    matches!(c, '\u{0E00}'..='\u{0EFF}' | '\u{1000}'..='\u{109F}' | '\u{1780}'..='\u{17FF}' | '\u{3040}'..='\u{30FF}'
        | '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{3134F}')
}

/// A piece of a text that is looked up in the logs.
struct Run {
    at: Range<usize>,
    /// How the logs may write it: with single spaces between its words, and as it stands.
    spellings: Vec<String>,
}

/// The runs of `text` that are looked up in the logs: every five words of letters in a row, whatever stands between them, and every ten
/// letters of a writing without spaces. Runs overlap, so a sentence of the logs is found wherever it begins.
fn runs(text: &str, exit: Exit) -> Vec<Run> {
    let mut out = Vec::new();
    // The signs that a word may hold: in an address every sign parts two words.
    let in_word = |c: char| exit == Exit::Text && matches!(c, '\'' | '’' | '-');
    let all = words_between(text, |c| !c.is_alphanumeric() && !in_word(c), char::is_alphanumeric);
    let plain = |r: &Range<usize>| text[r.clone()].chars().all(|c| c.is_alphabetic() || in_word(c));
    for five in all.windows(SENTENCE_WORDS) {
        if five.iter().all(plain) {
            let at = five[0].start..five[SENTENCE_WORDS - 1].end;
            let words: Vec<&str> = five.iter().map(|r| &text[r.clone()]).collect();
            let mut spellings = vec![words.join(" "), text[at.clone()].to_string()];
            spellings.dedup();
            out.push(Run { at, spellings });
        }
    }
    let letters: Vec<(usize, char)> = text.char_indices().collect();
    let mut from = 0;
    while let Some(ten) = letters.get(from..from + SENTENCE_LETTERS) {
        match ten.iter().rposition(|(_, c)| !without_spaces(*c)) {
            Some(other) => from += other + 1,
            None => {
                let (last, c) = ten[SENTENCE_LETTERS - 1];
                let at = ten[0].0..last + c.len_utf8();
                let spellings = vec![text[at.clone()].to_string()];
                out.push(Run { at, spellings });
                from += SENTENCE_LETTERS / 2;
            }
        }
    }
    out
}

/// Reads `text`: `names` are the names of the logs that stand in it, and `in_logs` looks a run of words up in the logs.
pub fn read(text: &str, exit: Exit, names: &NamesInText, in_logs: &dyn Fn(&str) -> InLogs) -> LeakReport {
    let mut not_checked = names.not_checked.clone();
    let host = match exit {
        Exit::Text => 0,
        Exit::Address { host } => host.min(text.len()),
    };
    let mut staying: Vec<(Range<usize>, Verdict)> = private_ranges(text)
        .into_iter()
        .map(|(range, kind)| (range.start.max(host)..range.end.max(host), Verdict::Private(kind)))
        .collect();
    staying.push((0..host, Verdict::Harmless(Harmless::FromTheWeb)));
    for name in &names.names {
        staying.extend(find_name(text, name).into_iter().map(|range| (range, Verdict::LogName)));
    }
    let runs = runs(text, exit);
    if runs.len() > MAX_LOOKUPS {
        not_checked.get_or_insert_with(|| format!("only {MAX_LOOKUPS} runs of words of one text are looked up"));
    }
    let mut sentences = Vec::new();
    // per-item: a text for a search has some twenty runs, at most MAX_LOOKUPS are looked up, each in one or two spellings
    for run in runs.into_iter().take(MAX_LOOKUPS) {
        for spelling in &run.spellings {
            match in_logs(spelling) {
                InLogs::Found => {
                    sentences.push((run.at, Verdict::LogText));
                    break;
                }
                InLogs::NotFound => {}
                InLogs::NotKnown(why) => {
                    not_checked.get_or_insert(why);
                }
            }
        }
    }
    let with_sentences = (!sentences.is_empty()).then(|| segments(text, exit, merged(staying.clone())));
    staying.extend(sentences);
    LeakReport {
        segments: segments(text, exit, merged(staying)),
        with_sentences,
        not_checked,
    }
}

/// Of two verdicts for the same letters, the one that says more.
fn stronger(a: Verdict, b: Verdict) -> Verdict {
    let rank = |v: Verdict| match v {
        Verdict::LogText => 3,
        Verdict::LogName => 2,
        Verdict::Private(_) => 1,
        Verdict::NotKnown | Verdict::Harmless(_) => 0,
    };
    if rank(b) > rank(a) {
        b
    } else {
        a
    }
}

/// Ranges that overlap become one.
fn merged(mut ranges: Vec<(Range<usize>, Verdict)>) -> Vec<(Range<usize>, Verdict)> {
    ranges.retain(|(r, _)| !r.is_empty());
    ranges.sort_by_key(|(r, _)| (r.start, r.end));
    let mut out: Vec<(Range<usize>, Verdict)> = Vec::new();
    for (range, verdict) in ranges {
        match out.last_mut() {
            Some((last, v)) if range.start < last.end => {
                last.end = last.end.max(range.end);
                *v = stronger(*v, verdict);
            }
            _ => out.push((range, verdict)),
        }
    }
    out
}

/// The rule: **what stands between two spaces leaves or stays as a whole**, in an address what stands between two separators. So a part that
/// stays takes along whatever touches it, and nobody has to ask which word a sign belongs to. Only punctuation at the ends of a piece is
/// not meant: it says nothing by itself.
fn whole_pieces(text: &str, exit: Exit, staying: Vec<(Range<usize>, Verdict)>) -> Vec<(Range<usize>, Verdict)> {
    let widened = staying.into_iter().map(|(mut range, verdict)| {
        // The site of an address is harmless by itself, and says nothing about the words behind it.
        if !matches!(verdict, Verdict::Harmless(_)) {
            let before = text[..range.start].rsplit(|c| parts_words(c, exit)).next().unwrap_or_default();
            let after = text[range.end..].split(|c| parts_words(c, exit)).next().unwrap_or_default();
            range.start -= before.trim_start_matches(|c| !of_word(c, exit)).len();
            range.end += after.trim_end_matches(|c| !of_word(c, exit)).len();
        }
        (range, verdict)
    });
    merged(widened.collect())
}

/// Every letter of `text` in a part with a verdict: `staying` in whole pieces, and what is between judged word by word.
fn segments(text: &str, exit: Exit, staying: Vec<(Range<usize>, Verdict)>) -> Vec<Segment> {
    let staying = whole_pieces(text, exit, staying);
    let mut parts: Vec<(Range<usize>, Verdict)> = Vec::new();
    let mut at = 0;
    let end = text.len();
    for (range, verdict) in staying.into_iter().chain([(end..end, Verdict::Harmless(Harmless::Between))]) {
        let gap = &text[at..range.start];
        let mut number_before = false;
        for word in words(gap, exit) {
            let core = &gap[word.clone()];
            let mut verdict = verdict_of(core);
            // A long number in pieces is a long number.
            let number = core.chars().all(|c| c.is_ascii_digit());
            if matches!(exit, Exit::Address { .. }) && number && number_before {
                verdict = Verdict::NotKnown;
            }
            number_before = number;
            parts.push((at + word.start..at + word.end, verdict));
        }
        at = range.end;
        parts.push((range, verdict));
    }
    let mut numbers: Vec<&mut Verdict> = parts
        .iter_mut()
        .filter(|(range, verdict)| {
            matches!(verdict, Verdict::Harmless(_)) && !range.is_empty() && text[range.clone()].chars().all(|c| c.is_ascii_digit())
        })
        .map(|(_, verdict)| verdict)
        .collect();
    if numbers.len() > MAX_SMALL_NUMBERS {
        // So many of them can be a long number in pieces, whatever stands between.
        numbers.iter_mut().for_each(|verdict| **verdict = Verdict::NotKnown);
    }
    covering(text, parts, Harmless::Between)
}

/// Whether `c` may stand between two parts and say nothing: a space or plain punctuation.
fn says_nothing(c: char) -> bool {
    c.is_whitespace() || c.is_ascii_punctuation()
}

/// All of `text` in parts: `parts`, which stand in order, and `between` for what is between them. Of [`Harmless::Between`] only spaces and
/// plain punctuation are harmless.
fn covering(text: &str, parts: Vec<(Range<usize>, Verdict)>, between: Harmless) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    let mut at = 0;
    let mut push = |piece: &str, mut verdict| {
        if verdict == Verdict::Harmless(Harmless::Between) && !piece.chars().all(says_nothing) {
            verdict = Verdict::NotKnown;
        }
        if !piece.is_empty() {
            out.push(Segment {
                text: piece.to_string(),
                verdict,
            });
        }
    };
    for (range, verdict) in parts {
        push(&text[at..range.start], Verdict::Harmless(between));
        push(&text[range.clone()], verdict);
        at = range.end;
    }
    push(&text[at..], Verdict::Harmless(between));
    out
}

/// A reading without a store, for the tests of what uses one: those of `known` that stand in the text are names of the logs.
#[cfg(test)]
pub(crate) fn guard<const N: usize>(known: [&'static str; N]) -> impl Fn(&str) -> LeakReport {
    move |text| {
        let names = NamesInText {
            names: known
                .iter()
                .filter(|n| !find_name(text, n).is_empty())
                .map(|n| n.to_string())
                .collect(),
            not_checked: None,
        };
        read(text, Exit::Text, &names, &|_| InLogs::NotFound)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn read_with(text: &str, exit: Exit, known: &[&str]) -> LeakReport {
        let names = NamesInText {
            names: known.iter().map(|n| n.to_string()).collect(),
            not_checked: None,
        };
        read(text, exit, &names, &|_| InLogs::NotFound)
    }

    /// The parts that stay, with their verdicts.
    fn staying(report: &LeakReport) -> Vec<(&str, Verdict)> {
        report.staying().map(|s| (s.text(), s.verdict())).collect()
    }

    #[test]
    fn ordinary_words_type_names_small_numbers_and_known_codes_pass_and_nothing_else() {
        use Harmless::*;
        for (part, expected) in [
            ("timeout", Verdict::Harmless(KnownWord)),
            ("The", Verdict::Harmless(KnownWord)),
            ("FileNotFoundException", Verdict::Harmless(KnownWord)),
            ("System.Net", Verdict::Harmless(KnownWord)),
            ("read-only", Verdict::Harmless(KnownWord)),
            ("0x80070005", Verdict::Harmless(KnownCode)),
            ("0X80070005", Verdict::Harmless(KnownCode)),
            ("error_access_denied", Verdict::Harmless(KnownCode)),
            ("404", Verdict::Harmless(SmallNumber)),
            ("4711", Verdict::NotKnown),
            ("0x80071234", Verdict::NotKnown),
            ("SRV1234", Verdict::NotKnown),
            ("ERROR_BLUE_TEAM", Verdict::NotKnown),
            ("blue-team", Verdict::NotKnown),
            ("order-4711", Verdict::NotKnown),
            ("zürichberg", Verdict::NotKnown),
            ("Contoso.Ledger", Verdict::NotKnown),
            ("タイムアウト", Verdict::NotKnown),
        ] {
            let report = read_with(part, Exit::Text, &[]);
            assert_eq!(report.segments().len(), 1, "{part}");
            assert_eq!(report.segments()[0].verdict(), expected, "{part}");
        }
    }

    #[test]
    fn a_name_of_the_logs_stays_whatever_it_looks_like() {
        for name in ["SRV1234", "ERROR_ACCESS_DENIED", "404", "timeout", "0x80070005", "ECONNRESET"] {
            let report = read_with(&format!("error {name} on start"), Exit::Text, &[name]);
            assert_eq!(staying(&report), [(name, Verdict::LogName)]);
            assert_eq!(report.leaving(), "error on start");
            assert_eq!(report.left_out(), ["1 names from your logs"]);
        }
    }

    #[test]
    fn a_name_in_the_list_of_words_is_not_known() {
        for name in NAMES {
            assert!(Vocabulary::builtin().is_common(name), "{name} is in no list, so it needs no entry");
            let report = read_with(&format!("error {name} timeout"), Exit::Text, &[]);
            assert_eq!(report.leaving(), "error timeout");
        }
    }

    #[test]
    fn what_is_left_out_is_named() {
        let report = read_with("error 4711 at SRV1234, SRV1234 (alice@contoso.com)", Exit::Text, &[]);
        assert_eq!(report.leaving(), "error at");
        assert_eq!(report.left_out(), ["1 e-mail addresses", "not known: 4711", "not known: SRV1234"]);
        assert!(report.any());
        let clean = read_with("error at start", Exit::Text, &[]);
        assert!(!clean.any() && clean.left_out().is_empty());
    }

    #[test]
    fn every_part_of_an_address_is_read_by_itself() {
        let report = |text: &str| {
            read_with(
                text,
                Exit::Address {
                    host: text.find('/').unwrap_or(0),
                },
                &[],
            )
        };
        assert!(!report("learn.microsoft.com/en-us/dotnet/api/system").any());
        for (address, stays) in [
            ("github.com/search?q=SRV1234", "SRV1234"),
            ("github.com/search/b/l/u/e", "b"),
            ("github.com/search/47/11", "11"),
            ("github.com/search?ledger-of-zuerich", "ledger"),
        ] {
            assert_eq!(staying(&report(address)).first(), Some(&(stays, Verdict::NotKnown)), "{address}");
        }
    }

    #[test]
    fn the_site_of_an_address_is_harmless_but_for_a_name_of_the_logs() {
        let address = |known: &[&str]| {
            read_with(
                "web07.contoso.example/errors",
                Exit::Address {
                    host: "web07.contoso.example".len(),
                },
                known,
            )
        };
        assert!(!address(&[]).any(), "{:?}", address(&[]));
        assert!(address(&["web07"]).staying().any(|s| s.verdict() == Verdict::LogName));
    }

    #[test]
    fn a_sentence_of_the_logs_is_found_wherever_it_begins() {
        let looked = std::cell::RefCell::new(Vec::new());
        let log = "the blue team closed the ledger early";
        let in_logs = |run: &str| {
            looked.borrow_mut().push(run.to_string());
            if log.contains(run) {
                InLogs::Found
            } else {
                InLogs::NotFound
            }
        };
        let names = NamesInText::default();
        let report = read("why has the blue team closed the ledger", Exit::Text, &names, &in_logs);
        assert_eq!(staying(&report), [("the blue team closed the ledger", Verdict::LogText)]);
        assert_eq!(report.leaving(), "why has");
        // Writing without spaces: ten letters.
        let asked = looked.borrow().len();
        let text = "台帳は青いチームによって早く閉じられました";
        let report = read(text, Exit::Text, &names, &|_| InLogs::Found);
        assert!(report.leaving().chars().count() < 5, "{report:?}");
        // Four words are no sentence.
        read("the blue team closed", Exit::Text, &names, &in_logs);
        assert_eq!(looked.borrow().len(), asked);
    }

    #[test]
    fn a_sentence_of_the_logs_is_found_whatever_stands_between_its_words() {
        let in_logs = |run: &str| match "the connection to the server was closed".contains(run) {
            true => InLogs::Found,
            false => InLogs::NotFound,
        };
        let address = Exit::Address { host: "example.org".len() };
        for (text, exit) in [
            ("example.org/the-connection-to-the-server-was-closed", address),
            ("example.org/search?q=the+connection+to+the+server+was+closed", address),
            ("the.connection.to.the.server.was.closed", Exit::Text),
            ("the connection  to, the server was closed", Exit::Text),
        ] {
            let report = read(text, exit, &NamesInText::default(), &in_logs);
            assert!(report.staying().any(|s| s.verdict() == Verdict::LogText), "{text}: {report:?}");
            assert!(!report.leaving().contains("connection"), "{text}: {report:?}");
        }
    }

    #[test]
    fn a_sentence_of_the_logs_can_be_let_go_without_the_names_in_it() {
        let names = NamesInText {
            names: vec!["WEB02".into()],
            not_checked: None,
        };
        let text = "error: the connection to the server WEB02 was closed";
        let report = read(text, Exit::Text, &names, &|_| InLogs::Found);
        assert!(!report.leaving().contains("connection"), "{report:?}");
        assert!(report
            .left_out()
            .iter()
            .any(|s| s.starts_with("from your logs: ") && s.contains("the connection to the server")));
        let all = report.leaving_with_sentences().unwrap();
        assert_eq!(all, "error: the connection to the server was closed");
        assert_eq!(read_with(text, Exit::Text, &["WEB02"]).leaving_with_sentences(), None);
    }

    #[test]
    fn a_text_holds_two_small_numbers_at_most() {
        let address = Exit::Address { host: 0 };
        for (text, exit, leaves) in [
            ("error 404 after 30 seconds", Exit::Text, "error 404 after 30 seconds"),
            ("error 404 after 30 seconds on 2", Exit::Text, "error after seconds on"),
            ("docs/404/error/30", address, "docs/404/error/30"),
            ("docs/404/error/30/net/2", address, "docs/ /error/ /net/"),
        ] {
            let report = read_with(text, exit, &[]);
            assert_eq!(report.leaving(), leaves);
        }
    }

    #[test]
    fn only_spaces_and_plain_punctuation_stand_between() {
        for sign in ['\u{200B}', '\u{2026}', '\u{1F512}', '\u{E0041}'] {
            let report = read_with(&format!("error {sign} timeout"), Exit::Text, &[]);
            assert_eq!(report.leaving(), "error timeout");
            assert!(report.any() && report.left_out()[0].starts_with("not known: "), "{report:?}");
        }
        assert!(!read_with("error: (timeout), \"server\"", Exit::Text, &[]).any());
    }

    #[test]
    fn a_sign_that_makes_a_name_stays_with_its_word() {
        let address = Exit::Address { host: 0 };
        let mut signs = 0;
        for sign in (0..128u8).map(char::from).filter(|c| !c.is_alphanumeric()) {
            for (exit, before, after) in [(Exit::Text, "error ", " timeout"), (address, "error/", "/timeout")] {
                let name = matches!(sign, '@' | '\\' | '$' | '~') || (sign == '/' && exit == Exit::Text);
                signs += usize::from(name);
                for word in [
                    format!("{sign}server"),
                    format!("server{sign}"),
                    format!("{sign}{sign}server"),
                    format!("{sign}7"),
                ] {
                    let report = read_with(&format!("{before}{word}{after}"), exit, &[]);
                    let invisible = sign.is_control() && !sign.is_whitespace();
                    assert_eq!(report.any(), name || invisible, "{word:?}: {report:?}");
                    if name {
                        let stays: String = report.staying().map(Segment::text).collect();
                        assert_eq!(stays, word, "{report:?}");
                    }
                }
                // Beside a name of the logs too, and when the sentences of the logs may go.
                if name {
                    for word in [
                        format!("{sign}SRV1234"),
                        format!("SRV1234{sign}{sign}"),
                        format!("{sign}{sign}SRV1234{sign}"),
                    ] {
                        let report = read_with(&format!("{before}{word}{after}"), exit, &["SRV1234"]);
                        // Two of these signs, a name and one more begin a network path, which stays to its end.
                        let stays = match word == r"\\SRV1234\" && exit == address {
                            true => r"\\SRV1234\/timeout",
                            false => word.as_str(),
                        };
                        assert_eq!(staying(&report), [(stays, Verdict::LogName)], "{report:?}");
                    }
                    let text = format!("{before}{sign}server the connection to the server");
                    let report = read(&text, exit, &NamesInText::default(), &|_| InLogs::Found);
                    let all = report.leaving_with_sentences().unwrap();
                    assert!(all.contains("connection") && !all.contains(sign), "{all:?}");
                    let beside = match exit {
                        Exit::Text => vec![
                            format!("SRV1234{sign}server"),
                            format!("SRV1234{sign}.server"),
                            format!("SRV1234{sign}-server"),
                            format!("server-{sign}SRV1234"),
                            format!("server{sign}-SRV1234"),
                            format!("server-{sign}{sign}SRV1234{sign}{sign}-server"),
                        ],
                        Exit::Address { .. } => vec![format!("SRV1234{sign}server")],
                    };
                    for word in beside {
                        let report = read_with(&format!("{before}{word}{after}"), exit, &["SRV1234"]);
                        let stays: String = report.staying().map(Segment::text).collect();
                        assert_eq!(stays, word, "{report:?}");
                        assert!(!report.leaving().contains("server"), "{report:?}");
                    }
                }
            }
        }
        assert_eq!(signs, 9);
    }

    #[test]
    fn a_sign_between_spaces_says_nothing() {
        for sign in ['@', '\\', '$', '~', '/'] {
            for (text, leaves, stays) in [
                (format!("timeout {sign} server"), "timeout server", vec![]),
                (format!("timeout {sign} SRV1234"), "timeout", vec![("SRV1234", Verdict::LogName)]),
                (format!("SRV1234 {sign} timeout"), "timeout", vec![("SRV1234", Verdict::LogName)]),
                (format!("{sign} timeout"), "timeout", vec![]),
                (format!("timeout {sign}"), "timeout", vec![]),
            ] {
                let report = read_with(&text, Exit::Text, &["SRV1234"]);
                assert_eq!((report.leaving().as_str(), staying(&report)), (leaves, stays), "{text}");
            }
        }
    }

    #[test]
    fn a_look_up_that_fails_and_one_too_many_are_said() {
        let names = NamesInText::default();
        let report = read("the error is in the system", Exit::Text, &names, &|_| {
            InLogs::NotKnown("the disk is gone".into())
        });
        assert_eq!(report.not_checked(), Some("the disk is gone"));
        assert!(report.any());
        let long = "error ".repeat(MAX_LOOKUPS + 10);
        let report = read(&long, Exit::Text, &names, &|_| InLogs::NotFound);
        assert!(report.not_checked().is_some_and(|why| why.contains("40 runs")), "{report:?}");
    }

    proptest! {
        /// A planted name or secret at any place never leaves, and the parts are the whole text.
        #[test]
        fn nothing_planted_leaves(
            before in "[a-zA-Z0-9 .,:;/=\\-_()<>{}'\"#%@äÄßİ台帳]{0,30}",
            after in "[a-zA-Z0-9 .,:;/=\\-_()<>{}'\"#%@äÄßİ台帳]{0,30}",
            which in 0usize..9,
            address in any::<bool>(),
        ) {
            let name = ["WEB02", "404", "ERROR_ACCESS_DENIED", "0x80070005", "anna berg", "timeout"];
            let secret = ["alice@contoso.com", "10.20.30.40", "password=hunter22"];
            let planted = name.iter().chain(&secret).nth(which).copied().unwrap_or_default();
            let text = format!("{before} {planted} {after}");
            let exit = if address { Exit::Address { host: 0 } } else { Exit::Text };
            let report = read_with(&text, exit, &name);
            let whole: String = report.segments().iter().map(Segment::text).collect();
            prop_assert_eq!(&whole, &text);
            let leaving = report.leaving();
            prop_assert!(find_name(&leaving, planted).is_empty(), "{:?} leaves in {:?}", planted, leaving);
            for part in report.staying() {
                prop_assert!(!part.is_harmless());
            }
        }

        /// The rule on made-up pieces: one that holds a name of the logs or a sign that makes a name stays as a whole, whatever else is in
        /// it, and a word of our list that stands alone in a text leaves, whatever stands beside it.
        #[test]
        fn what_stands_between_two_spaces_leaves_or_stays_as_a_whole(
            pieces in prop::collection::vec(prop::collection::vec(0usize..13, 1..6), 1..8),
            address in any::<bool>(),
        ) {
            const ATOMS: [&str; 13] =
                ["server", "timeout", "error", "SRV1234", "WEB02", "@", "\\", "$", "~", "/", ".", "-", "("];
            let (exit, part_by, signs) = match address {
                true => (Exit::Address { host: 0 }, "/.-(", "@\\$~"),
                false => (Exit::Text, " ", "@\\$~/"),
            };
            let written: Vec<String> = pieces.iter().map(|atoms| atoms.iter().map(|a| ATOMS[*a]).collect()).collect();
            let text = written.join(if address { "/" } else { " " });
            let report = read_with(&text, exit, &["SRV1234", "WEB02"]);
            let mut harmless = Vec::new();
            for part in report.segments() {
                harmless.extend(part.text().bytes().map(|_| part.is_harmless()));
            }
            let mut at = 0;
            for piece in text.split(|c: char| part_by.contains(c)) {
                let word = piece.trim_matches(|c: char| !c.is_alphanumeric() && !signs.contains(c));
                let from = at + piece.find(word).unwrap_or_default();
                let leaves = &harmless[from..from + word.len()];
                at += piece.len() + 1;
                let name = word.contains("SRV1234") || word.contains("WEB02");
                let signed = word.contains(char::is_alphanumeric) && word.contains(|c| signs.contains(c));
                // Words in an address can be a path together, or look like a key.
                if !address && ["server", "timeout", "error"].contains(&word) {
                    prop_assert!(leaves.iter().all(|l| *l), "{word} of {text}: {report:?}");
                } else if name || signed {
                    prop_assert!(!leaves.iter().any(|l| *l), "{word} of {text}: {report:?}");
                }
            }
        }

        /// Any text: no panic, every letter in a part, and only what stands in harmless parts leaves.
        #[test]
        fn only_harmless_parts_leave(text in "\\PC{0,120}", address in any::<bool>()) {
            let exit = if address { Exit::Address { host: 0 } } else { Exit::Text };
            let report = read_with(&text, exit, &[]);
            let whole: String = report.segments().iter().map(Segment::text).collect();
            prop_assert_eq!(&whole, &text);
            let harmless: String = report
                .segments()
                .iter()
                .map(|s| if s.is_harmless() { s.text() } else { " " })
                .collect();
            for word in report.leaving().split_whitespace() {
                prop_assert!(harmless.contains(word));
            }
        }
    }
}
