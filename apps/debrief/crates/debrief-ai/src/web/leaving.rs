//! What may leave the computer: the one reading of every text that goes to the web, whoever wrote it. A text is cut into parts and every
//! part gets a [`Verdict`]; what leaves is put together from the harmless parts ([`LeakReport::leaving`]), never from the text itself.
//!
//! The rules, in this order:
//! 1. A part that [`super::privacy`] recognises (an address, a path, a key, a user name) is taken out.
//! 2. So is a name that the loaded logs know, whatever it looks like, and a run of words that stands in an event and not in its template.
//! 3. Of the rest, only what the short list in [`RULES`] names is harmless.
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

/// Why a part is harmless.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Harmless {
    /// Spaces and punctuation between parts.
    Between,
    /// Words of the lists that Debrief brings, alone or put together (`FileNotFoundException`).
    KnownWord,
    /// An error code of the list that Debrief brings.
    KnownCode,
    SmallNumber,
    /// Letters only.
    Letters,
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

/// What the rules for harmless parts allow. One entry can be changed without touching the others.
#[derive(Debug, Clone, Copy)]
pub struct Rules {
    /// Any word of letters only is harmless, in every language. Off: only the words that Debrief knows.
    pub any_letters: bool,
}

/// The rules that hold.
pub const RULES: Rules = Rules { any_letters: false };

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
        let text: String = self
            .segments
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

    /// What [`Self::leaving`] leaves out, for the user: how many of each kind, and every part that isn't known by itself.
    pub fn left_out(&self) -> Vec<String> {
        let mut counts: Vec<(&'static str, usize)> = Vec::new();
        let mut not_known: Vec<String> = Vec::new();
        for part in self.staying() {
            let kind = match part.verdict {
                Verdict::Private(kind) => kind,
                Verdict::LogName => "names from your logs",
                Verdict::LogText => "texts from your logs",
                Verdict::NotKnown | Verdict::Harmless(_) => {
                    let text = format!("not known: {}", part.text.trim());
                    if !not_known.contains(&text) {
                        not_known.push(text);
                    }
                    continue;
                }
            };
            match counts.iter_mut().find(|(k, _)| *k == kind) {
                Some((_, n)) => *n += 1,
                None => counts.push((kind, 1)),
            }
        }
        counts.into_iter().map(|(kind, n)| format!("{n} {kind}")).chain(not_known).collect()
    }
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

fn is_known_word(small: &str) -> bool {
    static WORDS: OnceLock<Vocabulary> = OnceLock::new();
    WORDS.get_or_init(Vocabulary::builtin).is_common(small) || known().contains(small)
}

/// The verdict of one part that no rule recognises and no log knows. `core` holds no space and no punctuation at its ends.
fn verdict_of(core: &str, rules: Rules) -> Verdict {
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
    if rules.any_letters && core.chars().all(|c| c.is_alphabetic() || c == '.') {
        return Verdict::Harmless(Harmless::Letters);
    }
    Verdict::NotKnown
}

/// The ranges of `text` that are words (`Text`: between spaces, without the punctuation at their ends; `Address`: between separators).
fn words(text: &str, exit: Exit) -> Vec<Range<usize>> {
    let ends_word = |c: char| match exit {
        Exit::Text => c.is_whitespace(),
        Exit::Address { .. } => !c.is_alphanumeric(),
    };
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices().chain([(text.len(), ' ')]) {
        match (start, ends_word(c)) {
            (None, false) => start = Some(i),
            (Some(s), true) => {
                let word = &text[s..i];
                let inner = word.trim_matches(|c: char| !c.is_alphanumeric());
                if !inner.is_empty() {
                    let at = s + word.len() - word.trim_start_matches(|c: char| !c.is_alphanumeric()).len();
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

/// The runs of `text` that are looked up in the logs: every five words of letters in a row, and every ten letters of a writing without
/// spaces. Runs overlap, so a sentence of the logs is found wherever it begins.
fn runs(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let all = words(text, Exit::Text);
    let plain = |r: &Range<usize>| text[r.clone()].chars().all(|c| c.is_alphabetic() || matches!(c, '\'' | '’' | '-'));
    for five in all.windows(SENTENCE_WORDS) {
        if five.iter().all(plain) {
            out.push(five[0].start..five[SENTENCE_WORDS - 1].end);
        }
    }
    let letters: Vec<(usize, char)> = text.char_indices().collect();
    let mut from = 0;
    while let Some(ten) = letters.get(from..from + SENTENCE_LETTERS) {
        match ten.iter().rposition(|(_, c)| !without_spaces(*c)) {
            Some(other) => from += other + 1,
            None => {
                let (last, c) = ten[SENTENCE_LETTERS - 1];
                out.push(ten[0].0..last + c.len_utf8());
                from += SENTENCE_LETTERS / 2;
            }
        }
    }
    out
}

/// Reads `text`: `names` are the names of the logs that stand in it, and `in_logs` looks a run of words up in the logs.
pub fn read(text: &str, exit: Exit, names: &NamesInText, in_logs: &dyn Fn(&str) -> InLogs, rules: Rules) -> LeakReport {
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
    let runs = runs(text);
    if runs.len() > MAX_LOOKUPS {
        not_checked.get_or_insert_with(|| format!("only {MAX_LOOKUPS} runs of words of one text are looked up"));
    }
    // per-item: a text for a search has some twenty runs, at most MAX_LOOKUPS are looked up
    for run in runs.into_iter().take(MAX_LOOKUPS) {
        match in_logs(&text[run.clone()]) {
            InLogs::Found => staying.push((run, Verdict::LogText)),
            InLogs::NotFound => {}
            InLogs::NotKnown(why) => {
                not_checked.get_or_insert(why);
            }
        }
    }
    LeakReport {
        segments: segments(text, exit, merged(staying), rules),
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

/// Every letter of `text` in a part with a verdict: `staying` as it is, and what is between judged word by word.
fn segments(text: &str, exit: Exit, staying: Vec<(Range<usize>, Verdict)>, rules: Rules) -> Vec<Segment> {
    let mut parts: Vec<(Range<usize>, Verdict)> = Vec::new();
    let mut at = 0;
    let end = text.len();
    for (range, verdict) in staying.into_iter().chain([(end..end, Verdict::Harmless(Harmless::Between))]) {
        let gap = &text[at..range.start];
        let mut number_before = false;
        for word in words(gap, exit) {
            let core = &gap[word.clone()];
            let mut verdict = verdict_of(core, rules);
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
    covering(text, parts, Harmless::Between)
}

/// All of `text` in parts: `parts`, which stand in order, and `between` for what is between them.
fn covering(text: &str, parts: Vec<(Range<usize>, Verdict)>, between: Harmless) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    let mut at = 0;
    let mut push = |piece: &str, verdict| {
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
        read(text, Exit::Text, &names, &|_| InLogs::NotFound, RULES)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn read_with(text: &str, exit: Exit, known: &[&str], any_letters: bool) -> LeakReport {
        let names = NamesInText {
            names: known.iter().map(|n| n.to_string()).collect(),
            not_checked: None,
        };
        read(text, exit, &names, &|_| InLogs::NotFound, Rules { any_letters })
    }

    /// The parts that stay, with their verdicts.
    fn staying(report: &LeakReport) -> Vec<(&str, Verdict)> {
        report.staying().map(|s| (s.text(), s.verdict())).collect()
    }

    #[test]
    fn what_no_list_knows_stays() {
        use Harmless::*;
        for (part, strict, any_letters) in [
            ("timeout", Verdict::Harmless(KnownWord), Verdict::Harmless(KnownWord)),
            ("FileNotFoundException", Verdict::Harmless(KnownWord), Verdict::Harmless(KnownWord)),
            ("0x80070005", Verdict::Harmless(KnownCode), Verdict::Harmless(KnownCode)),
            ("0X80070005", Verdict::Harmless(KnownCode), Verdict::Harmless(KnownCode)),
            ("error_access_denied", Verdict::Harmless(KnownCode), Verdict::Harmless(KnownCode)),
            ("404", Verdict::Harmless(SmallNumber), Verdict::Harmless(SmallNumber)),
            ("4711", Verdict::NotKnown, Verdict::NotKnown),
            ("0x80071234", Verdict::NotKnown, Verdict::NotKnown),
            ("SRV1234", Verdict::NotKnown, Verdict::NotKnown),
            ("ERROR_BLUE_TEAM", Verdict::NotKnown, Verdict::NotKnown),
            ("blue-team", Verdict::NotKnown, Verdict::NotKnown),
            ("read-only", Verdict::Harmless(KnownWord), Verdict::Harmless(KnownWord)),
            ("order-4711", Verdict::NotKnown, Verdict::NotKnown),
            ("zürichberg", Verdict::NotKnown, Verdict::Harmless(Letters)),
            ("Contoso.Ledger", Verdict::NotKnown, Verdict::Harmless(Letters)),
            ("タイムアウト", Verdict::NotKnown, Verdict::Harmless(Letters)),
        ] {
            for (rule, expected) in [(false, strict), (true, any_letters)] {
                let report = read_with(part, Exit::Text, &[], rule);
                assert_eq!(report.segments().len(), 1, "{part}");
                assert_eq!(report.segments()[0].verdict(), expected, "{part}, any letters: {rule}");
            }
        }
    }

    #[test]
    fn a_name_of_the_logs_stays_whatever_it_looks_like() {
        for name in ["SRV1234", "ERROR_ACCESS_DENIED", "404", "timeout", "0x80070005", "ECONNRESET"] {
            for any_letters in [false, true] {
                let report = read_with(&format!("error {name} on start"), Exit::Text, &[name], any_letters);
                assert_eq!(staying(&report), [(name, Verdict::LogName)]);
                assert_eq!(report.leaving(), "error on start");
                assert_eq!(report.left_out(), ["1 names from your logs"]);
            }
        }
    }

    #[test]
    fn what_is_left_out_is_named() {
        let report = read_with("error 4711 at SRV1234, SRV1234 (alice@contoso.com)", Exit::Text, &[], false);
        assert_eq!(report.leaving(), "error at");
        assert_eq!(report.left_out(), ["1 e-mail addresses", "not known: 4711", "not known: SRV1234"]);
        assert!(report.any());
        let clean = read_with("error at start", Exit::Text, &[], false);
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
                false,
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
                false,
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
        let report = read(
            "why has the blue team closed the ledger",
            Exit::Text,
            &names,
            &in_logs,
            Rules { any_letters: true },
        );
        assert_eq!(staying(&report), [("the blue team closed the ledger", Verdict::LogText)]);
        assert_eq!(report.leaving(), "why has");
        // Writing without spaces: ten letters.
        let asked = looked.borrow().len();
        let text = "台帳は青いチームによって早く閉じられました";
        let report = read(text, Exit::Text, &names, &|_| InLogs::Found, Rules { any_letters: true });
        assert!(report.leaving().chars().count() < 5, "{report:?}");
        // Four words are no sentence.
        read("the blue team closed", Exit::Text, &names, &in_logs, RULES);
        assert_eq!(looked.borrow().len(), asked);
    }

    #[test]
    fn a_look_up_that_fails_and_one_too_many_are_said() {
        let names = NamesInText::default();
        let report = read(
            "the error is in the system",
            Exit::Text,
            &names,
            &|_| InLogs::NotKnown("the disk is gone".into()),
            RULES,
        );
        assert_eq!(report.not_checked(), Some("the disk is gone"));
        assert!(report.any());
        let long = "error ".repeat(MAX_LOOKUPS + 10);
        let report = read(&long, Exit::Text, &names, &|_| InLogs::NotFound, RULES);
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
            any_letters in any::<bool>(),
        ) {
            let name = ["WEB02", "404", "ERROR_ACCESS_DENIED", "0x80070005", "anna berg", "timeout"];
            let secret = ["alice@contoso.com", "10.20.30.40", "password=hunter22"];
            let planted = name.iter().chain(&secret).nth(which).copied().unwrap_or_default();
            let text = format!("{before} {planted} {after}");
            let exit = if address { Exit::Address { host: 0 } } else { Exit::Text };
            let report = read_with(&text, exit, &name, any_letters);
            let whole: String = report.segments().iter().map(Segment::text).collect();
            prop_assert_eq!(&whole, &text);
            let leaving = report.leaving();
            prop_assert!(find_name(&leaving, planted).is_empty(), "{:?} leaves in {:?}", planted, leaving);
            for part in report.staying() {
                prop_assert!(!part.is_harmless());
            }
        }

        /// Any text: no panic, every letter in a part, and only what stands in harmless parts leaves.
        #[test]
        fn only_harmless_parts_leave(text in "\\PC{0,120}", address in any::<bool>()) {
            let exit = if address { Exit::Address { host: 0 } } else { Exit::Text };
            let report = read_with(&text, exit, &[], false);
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
