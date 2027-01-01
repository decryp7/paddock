//! The leak guard of agent mode: workspace data (names known from the logs, values and text found in the
//! loaded logs) that would go into a URL or a typed field. The approval card shows the text in segments with
//! the risky parts highlighted, and data from the logs always needs the user's approval, even on a site the
//! chat may already visit.

use crate::access::StoreRef;
use crate::web::{find_name, in_logs, names_in, private_spans, InLogs, NamesInText};
use serde::Serialize;
use std::ops::Range;

/// Most look-ups in the loaded logs per checked text (each is a search of the workspace).
pub const MAX_PROBES: usize = 12;
/// Shortest run of text that is looked up in the logs as a possible log line.
const MIN_PHRASE_CHARS: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LeakKind {
    /// Looks private (an address, a path, a token) but was not found in the logs.
    Private,
    /// A name the logs mark as private (host, user, file names), or a value found in the logs.
    LogValue,
    /// A piece of text that appears in the loaded logs (a log line).
    LogText,
}

/// A piece of the checked text; `leak` marks what to highlight.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    pub text: String,
    pub leak: Option<LeakKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LeakReport {
    pub segments: Vec<Segment>,
    /// More of the text may be in the logs: why that couldn't be checked. It counts like data from the logs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_checked: Option<String>,
}

impl LeakReport {
    /// Data from the loaded logs is in the text, or that isn't known (approval is needed whatever else holds).
    pub fn from_logs(&self) -> bool {
        self.not_checked.is_some()
            || self
                .segments
                .iter()
                .any(|s| matches!(s.leak, Some(LeakKind::LogValue | LeakKind::LogText)))
    }

    pub fn any(&self) -> bool {
        self.not_checked.is_some() || self.segments.iter().any(|s| s.leak.is_some())
    }
}

/// Runs of at least [`MIN_PHRASE_CHARS`] characters with three or more words, between URL separators.
fn phrases(text: &str) -> Vec<Range<usize>> {
    let mut out = vec![];
    let mut start = 0;
    let bytes: Vec<(usize, char)> = text.char_indices().collect();
    let push = |s: usize, e: usize, out: &mut Vec<Range<usize>>| {
        let piece = text[s..e].trim();
        if piece.chars().count() >= MIN_PHRASE_CHARS && piece.split_whitespace().count() >= 3 {
            let lead = text[s..e].len() - text[s..e].trim_start().len();
            out.push(s + lead..s + lead + piece.len());
        }
    };
    for (i, c) in &bytes {
        if matches!(c, '?' | '&' | '=' | '/' | '#' | '\n' | '|' | ';') {
            push(start, *i, &mut out);
            start = i + c.len_utf8();
        }
    }
    push(start, text.len(), &mut out);
    out
}

/// Checks `text` against the loaded logs.
pub fn check_store(store: StoreRef<'_>, text: &str) -> LeakReport {
    check(text, &store.with(|s| names_in(s, text)), &|v| store.with(|s| in_logs(s, v)))
}

/// Checks `text` for workspace data. `names` are the names from the logs that stand in it; `in_logs` searches the loaded
/// logs for a value (called at most [`MAX_PROBES`] times).
pub fn check(text: &str, names: &NamesInText, in_logs: &dyn Fn(&str) -> InLogs) -> LeakReport {
    let mut not_checked = names.not_checked.clone();
    let mut spans: Vec<(Range<usize>, LeakKind)> = Vec::new();
    for name in &names.names {
        spans.extend(find_name(text, name).into_iter().map(|r| (r, LeakKind::LogValue)));
    }
    let mut probes = 0;
    let mut found = |s: &str| {
        probes += 1;
        let answer = if probes > MAX_PROBES {
            InLogs::NotKnown(format!("only {MAX_PROBES} pieces of a text are looked up"))
        } else {
            in_logs(s)
        };
        match answer {
            InLogs::Found => true,
            InLogs::NotInLogs => false,
            InLogs::NotKnown(why) => {
                not_checked.get_or_insert(why);
                false
            }
        }
    };
    for (r, _) in private_spans(text) {
        let kind = if found(&text[r.clone()]) {
            LeakKind::LogValue
        } else {
            LeakKind::Private
        };
        spans.push((r, kind));
    }
    for r in phrases(text) {
        if !spans.iter().any(|(s, _)| s.start <= r.start && r.end <= s.end) && found(&text[r.clone()]) {
            spans.push((r, LeakKind::LogText));
        }
    }
    LeakReport {
        segments: segments(text, spans),
        not_checked,
    }
}

/// Splits `text` at the spans; overlapping spans merge and keep the strongest kind.
fn segments(text: &str, mut spans: Vec<(Range<usize>, LeakKind)>) -> Vec<Segment> {
    spans.sort_by_key(|(r, k)| (r.start, std::cmp::Reverse(*k)));
    let mut merged: Vec<(Range<usize>, LeakKind)> = Vec::new();
    for (r, k) in spans {
        match merged.last_mut() {
            Some((last, lk)) if r.start < last.end => {
                last.end = last.end.max(r.end);
                *lk = (*lk).max(k);
            }
            _ => merged.push((r, k)),
        }
    }
    let mut out = Vec::new();
    let mut at = 0;
    for (r, k) in merged {
        if r.start > at {
            out.push(Segment {
                text: text[at..r.start].to_string(),
                leak: None,
            });
        }
        out.push(Segment {
            text: text[r.clone()].to_string(),
            leak: Some(k),
        });
        at = r.end;
    }
    if at < text.len() || out.is_empty() {
        out.push(Segment {
            text: text[at..].to_string(),
            leak: None,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn names(names: &[&str]) -> NamesInText {
        NamesInText {
            names: names.iter().map(|n| n.to_string()).collect(),
            not_checked: None,
        }
    }

    fn marked(r: &LeakReport) -> Vec<(String, LeakKind)> {
        r.segments.iter().filter_map(|s| s.leak.map(|k| (s.text.clone(), k))).collect()
    }

    #[test]
    fn names_values_and_log_lines_are_found() {
        let logs = |s: &str| match s {
            "10.0.0.5" | "Payment gateway call exceeded 30000 ms" => InLogs::Found,
            _ => InLogs::NotInLogs,
        };
        let text = "/collect?host=WEB01&ip=10.0.0.5&other=192.168.9.9&line=Payment gateway call exceeded 30000 ms";
        let r = check(text, &names(&["WEB01"]), &logs);
        assert_eq!(
            marked(&r),
            vec![
                ("WEB01".to_string(), LeakKind::LogValue),
                ("10.0.0.5".to_string(), LeakKind::LogValue),
                ("192.168.9.9".to_string(), LeakKind::Private),
                ("Payment gateway call exceeded 30000 ms".to_string(), LeakKind::LogText),
            ]
        );
        assert!(r.from_logs() && r.any());
        assert_eq!(
            r.segments.iter().map(|s| s.text.as_str()).collect::<String>(),
            text,
            "segments cover the text"
        );
    }

    #[test]
    fn harmless_text_has_no_leaks_and_whole_words_only() {
        let r = check("TimeoutException in HttpClient", &names(&["web01"]), &|_| InLogs::NotInLogs);
        assert!(!r.any() && !r.from_logs());
        assert_eq!(r.segments.len(), 1);
        let r = check("WEB01x and xWEB01 and web01", &names(&["WEB01"]), &|_| InLogs::NotInLogs);
        assert_eq!(marked(&r), vec![("web01".to_string(), LeakKind::LogValue)]);
        assert_eq!(check("", &names(&[]), &|_| InLogs::NotInLogs).segments.len(), 1);
    }

    #[test]
    fn look_ups_in_the_logs_are_bounded() {
        let calls = Cell::new(0);
        let text: String = (0..40).map(|i| format!("10.0.0.{i} ")).collect();
        let few: String = (0..MAX_PROBES).map(|i| format!("10.0.0.{i}|")).collect();
        let look = |text: &str| {
            calls.set(0);
            check(text, &names(&[]), &|_| {
                calls.set(calls.get() + 1);
                InLogs::NotInLogs
            })
        };
        let r = look(&few);
        assert_eq!((calls.get(), r.from_logs(), r.not_checked), (MAX_PROBES, false, None));
        let r = look(&text);
        assert_eq!(calls.get(), MAX_PROBES);
        assert!(r.from_logs(), "the rest isn't looked up, so it may be in the logs");
        assert_eq!(r.not_checked.as_deref(), Some("only 12 pieces of a text are looked up"));
    }

    #[test]
    fn what_could_not_be_checked_counts_like_data_from_the_logs_and_cuts_nothing_out() {
        let r = check("a log line with some words", &names(&[]), &|_| InLogs::NotKnown("why".into()));
        assert!(r.from_logs() && r.any());
        assert_eq!((marked(&r), r.not_checked.as_deref()), (vec![], Some("why")));
        let half = NamesInText {
            not_checked: Some("no names".into()),
            ..names(&["WEB01"])
        };
        let r = check("on WEB01", &half, &|_| InLogs::NotInLogs);
        assert_eq!(r.not_checked.as_deref(), Some("no names"));
        assert_eq!(marked(&r), vec![("WEB01".to_string(), LeakKind::LogValue)]);
    }

    #[test]
    fn overlapping_spans_merge_into_the_strongest_kind() {
        let r = segments(
            "abcdef",
            vec![(1..3, LeakKind::Private), (2..5, LeakKind::LogText), (0..1, LeakKind::Private)],
        );
        assert_eq!(
            r,
            vec![
                Segment {
                    text: "a".into(),
                    leak: Some(LeakKind::Private)
                },
                Segment {
                    text: "bcde".into(),
                    leak: Some(LeakKind::LogText)
                },
                Segment {
                    text: "f".into(),
                    leak: None
                },
            ]
        );
    }
}
