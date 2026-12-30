//! Which words of a text name something that has a place: another entry, a run, a file, a decision record. Only what is really there is
//! named; everything else stays a word. An address in a text is never one: a page of ours leads nobody to a place that a text chose.

use crate::beside::Links;
use crate::settings::Settings;
use crate::sight::Seen;
use std::collections::BTreeSet;

/// The fewest digits of a run's number. "run 2 of 3" and "run 100 times" name no run.
const RUN_DIGITS: usize = 4;

/// Where a word leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum To {
    /// Nowhere.
    Nothing,
    /// The entry with this number.
    Entry(u32),
    /// One of so many files that have its number: which one is meant, nobody can say.
    Several(usize),
    /// The run with the number that the word is.
    Run,
    /// The file at this path beside the entries.
    RoadmapFile(String),
    /// The file at this path of the project.
    ProjectFile(String),
}

/// What a text may name.
pub(crate) struct Places<'a> {
    pub links: &'a Links,
    pub settings: &'a Settings,
    /// The entries that have a card on the page.
    pub entries: &'a BTreeSet<u32>,
    /// The highest number of an entry. Runs are counted far above it, so a smaller number behind "run" is an entry or a count.
    pub last: u32,
}

/// What a number behind a word is the number of.
#[derive(Clone, Copy, PartialEq)]
enum Numbers {
    Entry,
    Run,
}

/// `text` in pieces, each with where it leads. Together they are `text` again.
pub(crate) fn pieces<'t>(text: &'t str, places: &Places<'_>) -> Vec<(&'t str, To)> {
    let mut all: Vec<(&str, To)> = Vec::new();
    let mut numbers: Option<Numbers> = None;
    for part in text.split_inclusive(char::is_whitespace) {
        if part.contains("://") {
            numbers = None;
            all.push((part, To::Nothing));
            continue;
        }
        let mut rest = part;
        while !rest.is_empty() {
            let end = rest.find(|c| !in_a_name(c)).unwrap_or(rest.len());
            if end == 0 {
                let end = rest.find(in_a_name).unwrap_or(rest.len());
                // "runs 412 and 413", "runs 412, 413" and "run #412" go on; "run 412: 7" does not.
                if !rest[..end]
                    .chars()
                    .all(|c| c.is_whitespace() || ",(#".contains(c))
                {
                    numbers = None;
                }
                all.push((&rest[..end], To::Nothing));
                rest = &rest[end..];
                continue;
            }
            // A dot or a slash at the end belongs to the sentence.
            let name = rest[..end].trim_end_matches(['.', '/', '-']);
            let behind = &rest[name.len()..end];
            if !name.is_empty() {
                let to = places.of(name, numbers);
                numbers = after(name, numbers);
                all.push((name, to));
            }
            if !behind.is_empty() {
                numbers = None;
                all.push((behind, To::Nothing));
            }
            rest = &rest[end..];
        }
    }
    all
}

fn in_a_name(c: char) -> bool {
    c.is_alphanumeric() || "._-/+".contains(c)
}

/// Which numbers may follow behind `name`.
fn after(name: &str, now: Option<Numbers>) -> Option<Numbers> {
    match name.to_ascii_lowercase().as_str() {
        "entry" | "entries" | "roadmap" | "decision" | "decisions" | "question" | "questions" => {
            Some(Numbers::Entry)
        }
        "run" | "runs" => Some(Numbers::Run),
        "and" | "or" | "to" => now,
        _ if name.bytes().all(|b| b.is_ascii_digit()) => now,
        _ => None,
    }
}

impl Places<'_> {
    fn of(&self, name: &str, numbers: Option<Numbers>) -> To {
        if name.bytes().all(|b| b.is_ascii_digit()) {
            return match numbers {
                // conformance: dropped-error — a number too large for an entry is the number of none
                Some(Numbers::Entry) => match name.parse() {
                    Ok(id) if self.entries.contains(&id) => To::Entry(id),
                    _ => To::Nothing,
                },
                // conformance: dropped-error — a number that large is above every entry
                Some(Numbers::Run)
                    if name.len() >= RUN_DIGITS && name.parse().unwrap_or(u32::MAX) > self.last =>
                {
                    To::Run
                }
                _ => To::Nothing,
            };
        }
        self.file(name)
            .or_else(|| self.record(name))
            .unwrap_or(To::Nothing)
    }

    /// The file with the path `name`, with or without its `.md`. A path that both places have names neither.
    fn file(&self, name: &str) -> Option<To> {
        let whole = |there: &BTreeSet<String>| {
            let long = format!("{name}.md");
            let of = [name, &long].into_iter().find(|p| there.contains(*p));
            of.map(String::from)
        };
        let roadmap = known(&self.links.roadmap).and_then(|s| whole(&s.there));
        let project = known(&self.links.project).and_then(|s| whole(&s.there));
        match (roadmap, project) {
            (Some(path), None) => Some(To::RoadmapFile(path)),
            (None, Some(path)) => Some(To::ProjectFile(path)),
            _ => None,
        }
    }

    /// The decision record with the id `name`: `site/0012` is `docs/adr/0012-a-title.md`.
    fn record(&self, name: &str) -> Option<To> {
        let (site, last) = name.split_once('/')?;
        let folder = self.settings.adr.get(site)?.trim_end_matches('/');
        let there = &known(&self.links.project)?.there;
        let whole = format!("{folder}/{last}.md");
        if there.contains(&whole) {
            return Some(To::ProjectFile(whole));
        }
        let begin = format!("{folder}/{last}-");
        // The amendments of a record are not the record.
        let amendments = format!("{begin}amendments.md");
        let mut found = there
            .range(begin.clone()..)
            .take_while(|p| p.starts_with(&begin))
            .filter(|p| p.ends_with(".md") && !p[begin.len()..].contains('/'))
            .filter(|p| **p != amendments);
        let first = found.next()?;
        match found.count() {
            0 => Some(To::ProjectFile(first.clone())),
            more => Some(To::Several(1 + more)),
        }
    }
}

/// What is known; why something isn't stands once at the end of the page, not at each word.
fn known<T>(of: &Seen<T>) -> Option<&T> {
    // conformance: dropped-error — the board says the reason at its end
    of.as_ref().ok()
}

/// `path` as the end of an address: a sign that means something in an address, or that is not ASCII, is written as its bytes.
pub(crate) fn in_address(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::beside::Shelf;
    use std::collections::BTreeMap;

    fn shelf(paths: &[&str]) -> Seen<Shelf> {
        Ok(Shelf {
            address: "https://git.invalid/at/1/".into(),
            commit: "1".into(),
            there: paths.iter().map(|p| p.to_string()).collect(),
        })
    }

    fn named(text: &str) -> Vec<(String, To)> {
        let links = Links {
            runs: Ok("https://ci.invalid/runs/".into()),
            roadmap: shelf(&["plan-b.md", "notes/12.md", "README.md", "b-plan.sh"]),
            project: shelf(&[
                "README.md",
                "docs/adr/0012-tides.md",
                "docs/adr/0012.png",
                "docs/adr/amend/0012-b.md",
                "docs/adr/0012-amendments.md",
                "docs/adr/0013-a.md",
                "docs/adr/0013-b.md",
                "docs/adr/0014-amendments.md",
                "docs/adr/0015-a/b.md",
                "src/a.rs",
            ]),
        };
        let mut settings = Settings::default();
        settings.adr = BTreeMap::from([("site".into(), "docs/adr/".into())]);
        let entries = BTreeSet::from([1, 12, 412]);
        let places = Places {
            links: &links,
            settings: &settings,
            entries: &entries,
            last: 1700,
        };
        let all = pieces(text, &places);
        let whole: String = all.iter().map(|(t, _)| *t).collect();
        assert_eq!(whole, text, "no sign of a text is lost");
        let named = all.into_iter().filter(|(_, to)| *to != To::Nothing);
        named.map(|(t, to)| (t.to_string(), to)).collect()
    }

    #[test]
    fn only_what_is_there_is_named() {
        let entry = |id: u32| (id.to_string(), To::Entry(id));
        let run = |n: &str| (n.to_string(), To::Run);
        let beside = |t: &str, p: &str| (t.to_string(), To::RoadmapFile(p.into()));
        let project = |t: &str, p: &str| (t.to_string(), To::ProjectFile(p.into()));
        for (text, want) in [
            ("", vec![]),
            ("see entry 12.", vec![entry(12)]),
            (
                "Decisions 1, 12 and 412; 1",
                vec![entry(1), entry(12), entry(412)],
            ),
            ("entry 13 is none, 12 alone is a count", vec![]),
            ("entry 99999999999999999999", vec![]),
            ("entry 12: 1 of 412", vec![entry(12)]),
            (
                "runs 4120, #4121 (4122) to 4123",
                vec![run("4120"), run("4121"), run("4122")],
            ),
            ("run 4120, job 4121", vec![run("4120")]),
            ("run 412 times, run 2 of 3", vec![]),
            (
                "in plan-b.md, plan-b and `notes/12.md`.",
                vec![
                    beside("plan-b.md", "plan-b.md"),
                    beside("plan-b", "plan-b.md"),
                    beside("notes/12.md", "notes/12.md"),
                ],
            ),
            ("README.md is in both, plan-c.md in none", vec![]),
            (
                "src/a.rs:7 and src/a",
                vec![project("src/a.rs", "src/a.rs")],
            ),
            (
                "site/0012, site/amend/0012-b",
                vec![
                    project("site/0012", "docs/adr/0012-tides.md"),
                    project("site/amend/0012-b", "docs/adr/amend/0012-b.md"),
                ],
            ),
            ("site/0013", vec![("site/0013".to_string(), To::Several(2))]),
            ("site/0014 site/0015", vec![]),
            ("runs 1704, 1700 and 1701", vec![run("1704"), run("1701")]),
            ("site/001 site/ other/0012 site/amend", vec![]),
            ("https://evil.invalid/?at=plan-b.md&run 4120", vec![]),
            ("\u{fc}plan-b.md \u{1f600} entry\u{a0}12", vec![entry(12)]),
        ] {
            assert_eq!(named(text), want, "{text}");
        }
    }

    #[test]
    fn a_path_can_not_change_the_address_it_stands_in() {
        assert_eq!(
            in_address("a b/\u{fc}#x?y=%2F&\"'.md"),
            "a%20b/%C3%BC%23x%3Fy%3D%252F%26%22%27.md"
        );
        assert_eq!(in_address("notes/plan-b_2~.md"), "notes/plan-b_2~.md");
    }
}
