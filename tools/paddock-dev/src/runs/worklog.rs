//! What a job did when, read from its log: a line that a pattern matches begins a kind of work, which lasts until the next such line.
//! Pure: the lines come with their times, the patterns from the settings, and no project, host or server is named.

use super::model::Micros;
use regex::Regex;
use std::collections::BTreeMap;

/// The kind of the time that no pattern explains.
pub const REST: &str = "rest";
/// How the caller writes a step's beginning into the lines, with the step's name after it: it ends the kind before it.
pub const STEP: &str = "::step::";

/// The patterns, by kind.
pub struct Kinds(Vec<(String, Regex)>);

impl Kinds {
    /// The patterns of the settings. An unreadable one is left out: the settings' reader has refused it already.
    pub fn new(patterns: &[(String, String)]) -> Kinds {
        Kinds(
            patterns
                .iter()
                .filter_map(|(k, p)| Some((k.clone(), Regex::new(p).ok()?)))
                .collect(),
        )
    }

    /// The kind a line begins: that of the longest match, so a narrow pattern wins over a wide one whatever their order.
    fn of(&self, line: &str) -> Option<&str> {
        let longest = self.0.iter().filter_map(|(k, p)| Some((p.find(line)?.len(), k.as_str()))).max();
        longest.map(|(_, k)| k).or_else(|| line.starts_with(STEP).then_some(REST))
    }
}

/// A piece of a job's time with one kind of work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    /// The kind: a name of the settings, or [`REST`].
    pub kind: String,
    /// When it began.
    pub from: Micros,
    /// When it was over.
    pub to: Micros,
}

/// The lines with each step's beginning put in, by time.
pub fn with_steps(lines: &[(Micros, String)], steps: &[(Micros, String)]) -> Vec<(Micros, String)> {
    let begun = steps.iter().map(|(at, name)| (*at, format!("{}{name}", STEP)));
    let mut out: Vec<(Micros, String)> = begun.chain(lines.iter().cloned()).collect();
    out.sort_by_key(|(at, _)| *at);
    out
}

/// The time each kind of work took in a job that ran from `start` to `end`.
pub fn split(lines: &[(Micros, String)], kinds: &Kinds, start: Micros, end: Micros) -> BTreeMap<String, Micros> {
    let mut out: BTreeMap<String, Micros> = BTreeMap::new();
    for s in spans(lines, kinds, start, end) {
        *out.entry(s.kind).or_default() += s.to - s.from;
    }
    out
}

/// The pieces of work of a job that ran from `start` to `end`, one after the other and without a gap. The time before the first matching
/// line is [`REST`].
pub fn spans(lines: &[(Micros, String)], kinds: &Kinds, start: Micros, end: Micros) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    let mut add = |kind: &str, from: Micros, to: Micros| {
        if to > from {
            out.push(Span {
                kind: kind.into(),
                from,
                to,
            });
        }
    };
    let (mut kind, mut from) = (REST, start);
    for (at, line) in lines {
        if let Some(next) = kinds.of(line).filter(|k| *k != kind) {
            // A log may lag behind the job's own times, and lines may be out of order by a moment.
            let at = (*at).clamp(from, end.max(from));
            add(kind, from, at);
            (kind, from) = (next, at);
        }
    }
    add(kind, from, end);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds() -> Kinds {
        let k = [
            ("save", "^::step::get .*save"),
            ("setup", "^::step::get"),
            ("build", r"^\s+Building"),
        ];
        Kinds::new(&k.map(|(a, b)| (a.to_string(), b.to_string())))
    }

    #[test]
    fn a_kind_lasts_until_the_next_line_that_begins_one() {
        let lines: Vec<(Micros, String)> = [
            (12, "::step::get tools"),
            (20, "  Building a"),
            (25, "  Building b"),
            (26, "a line that begins nothing"),
            (60, "::step::something else"),
            (70, "::step::get and save"),
            (69, "  Building late"),
        ]
        .map(|(t, l)| (t, l.to_string()))
        .into();
        let s = split(&lines, &kinds(), 10, 100);
        let want = [("build", 70), ("rest", 12), ("setup", 8)].map(|(k, t)| (k.to_string(), t));
        assert_eq!(s, BTreeMap::from(want), "a line out of order moves no time backwards");
        assert_eq!(s.values().sum::<Micros>(), 90, "no time is lost");
    }

    #[test]
    fn the_narrow_pattern_wins_and_a_log_with_no_known_line_is_all_rest() {
        assert_eq!(kinds().of("::step::get and save"), Some("save"));
        assert_eq!(split(&[], &kinds(), 10, 30), BTreeMap::from([(REST.to_string(), 20)]));
    }
}
