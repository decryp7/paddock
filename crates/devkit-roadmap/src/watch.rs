//! What nobody looks at by himself: branches without an entry, end dates, entries that do not move, accepted decision records that no
//! entry names. Each rule starts at zero with the setting `from`, and each warning names the command that settles it.

use crate::ends::{End, ends, search_words, start_of};
use crate::entry::{Entry, State};
use crate::roadmap::Roadmap;
use crate::settings::Settings;
use crate::sight::{Branch, Line, Sight, Text};
use crate::time::{DAY, Now, length, seconds};
use crate::view::Warning;
use crate::ways::{Stand, to_next};
use std::collections::{BTreeMap, BTreeSet};

/// The most branches whose content is compared with the main branch; that costs one call of git for each.
const MOST_COMPARED: usize = 50;
/// A pushed branch from before `from` that had no commit for so long is forgotten: finished work that nobody lands stays there.
const FORGOTTEN: i64 = 7 * DAY;
/// The most numbers or names in one line; the rest is a count.
const MOST_NAMED: usize = 5;

/// What the look around found.
#[derive(Debug, Default)]
pub(crate) struct Watch {
    /// The warnings.
    pub found: Vec<Warning>,
    /// What could not be measured.
    pub unread: Vec<String>,
    /// How many more branches without an entry are from before `from`: not on the server, or with a commit lately.
    pub old_branches: usize,
    /// The texts of the decision records, and why some could not be read.
    pub records: (Vec<Text>, Vec<String>),
    /// The decision records whose text says that they are proposed.
    pub proposed: Vec<String>,
}

impl Watch {
    fn say(&mut self, rule: &'static str, text: String) {
        self.found.push(Warning { rule, text });
    }

    /// The answer, or its reason among what was not measured.
    fn seen<T: Default>(&mut self, what: &str, answer: Result<T, String>) -> T {
        answer.unwrap_or_else(|why| {
            self.unread.push(format!("{what} ({why})"));
            T::default()
        })
    }
}

/// Looks for all of it.
pub(crate) fn watch(map: &Roadmap, settings: &Settings, sight: &dyn Sight, now: &Now) -> Watch {
    let mut w = Watch::default();
    let from = settings
        .from
        .as_ref()
        .and_then(|day| seconds(day, now.offset))
        .unwrap_or(i64::MIN);
    let branches = w.seen("branches", sight.branches());
    lost_branches(&mut w, map, settings, sight, now, from, &branches);
    overdue(&mut w, map, now);
    end_dates(&mut w, map, settings, sight, now, from);
    still(&mut w, map, settings, now, from, &branches);
    if !settings.adr.is_empty() {
        records(&mut w, map, settings, sight);
    }
    w
}

fn lost_branches(
    w: &mut Watch,
    map: &Roadmap,
    settings: &Settings,
    sight: &dyn Sight,
    now: &Now,
    from: i64,
    branches: &[Branch],
) {
    let named: BTreeSet<&str> = map
        .all()
        .flat_map(|e| e.branch.iter().map(String::as_str))
        .collect();
    let (old, new): (Vec<&Branch>, Vec<&Branch>) = branches
        .iter()
        .filter(|b| !named.contains(b.name.as_str()))
        .partition(|b| b.last < from);
    let (mut forgotten, other): (Vec<&Branch>, Vec<&Branch>) = old
        .into_iter()
        .partition(|b| b.pushed && now.secs - b.last > FORGOTTEN);
    w.old_branches = other.len();
    forgotten.sort_by_key(|b| b.last);
    if !forgotten.is_empty() {
        let oldest: Vec<&str> = forgotten.iter().take(3).map(|b| b.name.as_str()).collect();
        w.say(
            "branch",
            format!(
                "{} pushed branches have work that is not in the main branch, no entry and no commit for over {}, the oldest {}: `{}` lists all",
                forgotten.len(),
                length(FORGOTTEN),
                oldest.join(", "),
                sight.branches_command()
            ),
        );
    }
    let quiet = i64::from(settings.days.branch) * DAY;
    let mut lost: Vec<&Branch> = new
        .into_iter()
        .filter(|b| now.secs - b.last > quiet)
        .collect();
    if lost.is_empty() {
        return;
    }
    lost.sort_by_key(|b| b.last);
    let more = lost.len().saturating_sub(MOST_COMPARED);
    lost.truncate(MOST_COMPARED);
    let names: Vec<String> = lost.iter().map(|b| b.name.clone()).collect();
    let open: BTreeSet<String> = w
        .seen("the content of branches", sight.unmerged(&names))
        .into_iter()
        .collect();
    for b in lost.iter().filter(|b| open.contains(&b.name)) {
        w.say(
            "branch",
            format!(
                "{} has work that is not on the main branch, no commit for {} and no entry: `roadmap add \"<what it is>\" --branch {}`",
                b.name,
                length(now.secs - b.last),
                b.name
            ),
        );
    }
    if more > 0 {
        w.say(
            "branch",
            format!("{more} more branches have no entry; the {MOST_COMPARED} oldest were compared. `from` in settings.toml leaves old ones out"),
        );
    }
}

/// The most entries past their date that are named.
const MOST_LATE: usize = 5;

/// The entries whose own end has passed.
fn overdue(w: &mut Watch, map: &Roadmap, now: &Now) {
    let mut late: Vec<(i64, &Entry)> = map
        .open()
        .iter()
        .filter(|e| e.state != State::Parked)
        .filter_map(|e| Some((now.day_of(seconds(e.due.as_ref()?, now.offset)?), e)))
        .filter(|(day, _)| *day < now.day_of(now.secs))
        .collect();
    late.sort_by_key(|(day, _)| *day);
    let due = |e: &Entry| e.due.map_or(String::new(), |d| d.to_string());
    match late.as_slice() {
        [] => {}
        [(_, e)] => w.say(
            "date",
            format!(
                "{} was due {}: finish it, or `roadmap edit {} --due <day>`",
                e.id,
                due(e),
                e.id
            ),
        ),
        // One line however many they are: the others must not be pushed off the page.
        many => {
            let first: Vec<String> = many
                .iter()
                .take(MOST_LATE)
                .map(|(_, e)| format!("{} ({})", e.id, due(e)))
                .collect();
            let more = match many.len() - first.len() {
                0 => String::new(),
                more => format!(" and {more} more"),
            };
            w.say(
                "date",
                format!(
                    "{} entries are past their date: {}{more}: finish each, or `roadmap edit <number> --due <day>`",
                    many.len(),
                    first.join(", ")
                ),
            );
        }
    }
}

/// Ends that are written in a file or in an entry and that no entry holds as its `due`.
fn end_dates(
    w: &mut Watch,
    map: &Roadmap,
    settings: &Settings,
    sight: &dyn Sight,
    now: &Now,
    from: i64,
) {
    let words = &settings.dates.words;
    let last = now.day_of(now.secs) + i64::from(settings.days.date);
    let near = |end: &End| {
        start_of(&end.day, now.offset).filter(|at| *at >= from && now.day_of(*at) <= last)
    };
    let holders: Vec<&Entry> = map
        .open()
        .iter()
        .filter(|e| e.due.is_some() && e.state != State::Parked)
        .collect();
    let mut open: BTreeMap<(i64, String), String> = BTreeMap::new();
    for e in map
        .open()
        .iter()
        .filter(|e| e.due.is_none() && e.state != State::Parked)
    {
        let mine = |end: &End| {
            holders
                .iter()
                .any(|h| h.serves.contains(&e.id) || holds(h, &e.id.to_string(), &end.day))
        };
        for text in texts(e) {
            for end in ends(text, words).into_iter().filter(|end| !mine(end)) {
                if let Some(at) = near(&end) {
                    open.entry((at, e.id.to_string())).or_insert_with(|| {
                        format!(
                            "{} names an end, {} ({}), and has no date: `roadmap edit {} --due {}`",
                            e.id, end.day, end.how, e.id, end.day
                        )
                    });
                }
            }
        }
    }
    let lines: Vec<Line> = w.seen(
        "end dates in the files",
        sight.lines_with(&search_words(words), &settings.dates.not_in),
    );
    for line in lines {
        for end in ends(&line.text, words) {
            let Some(at) = near(&end) else { continue };
            if holders.iter().any(|h| holds(h, &line.file, &end.day)) {
                continue;
            }
            let Line { file, line, .. } = &line;
            open.entry((at, file.clone())).or_insert_with(|| {
                format!(
                    "{file}:{line} ends {day} ({how}): settle it there, or `roadmap add \"{file} ends {day}\" --source {file} --due {day} \
                     --next`",
                    day = end.day,
                    how = end.how
                )
            });
        }
    }
    for text in open.into_values() {
        w.say("date", text);
    }
}

fn texts(e: &Entry) -> impl Iterator<Item = &str> {
    [
        Some(&e.title),
        e.note.as_ref(),
        e.done_when.as_ref(),
        e.source.as_ref(),
    ]
    .into_iter()
    .flatten()
    .map(String::as_str)
}

/// Whether `e` says that it holds the end `day` of `what`: it names both, or it names `what` and is due that day.
fn holds(e: &Entry, what: &str, day: &str) -> bool {
    let all: Vec<&str> = texts(e).collect();
    let says = |word: &str| all.iter().any(|t| names(t, word));
    says(what) && (says(day) || e.due.is_some_and(|d| d.to_string().starts_with(day)))
}

/// `word` stands in `text` with nothing before or behind it that would make it another path or number.
fn names(text: &str, word: &str) -> bool {
    let part = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '/');
    text.match_indices(word).any(|(at, _)| {
        !part(text[..at].chars().next_back()) && !part(text[at + word.len()..].chars().next())
    })
}

/// Entries that stay where they are for too long. Work is named one by one, what waits as one line for its state.
fn still(
    w: &mut Watch,
    map: &Roadmap,
    settings: &Settings,
    now: &Now,
    from: i64,
    branches: &[Branch],
) {
    let quiet = |e: &Entry| {
        let mut last = [e.moved.as_ref(), Some(&e.added)]
            .into_iter()
            .flatten()
            .find_map(|at| seconds(at, now.offset))
            .unwrap_or(now.secs)
            .max(from);
        if e.state == State::Building {
            let commits = branches.iter().filter(|b| e.branch.contains(&b.name));
            last = last.max(commits.map(|b| b.last).max().unwrap_or(last));
        }
        now.secs - last
    };
    let days = &settings.days;
    for (state, most) in [
        (State::Building, days.building),
        (State::Review, days.review),
    ] {
        let mut slow: Vec<(i64, &Entry)> = map
            .open()
            .iter()
            .filter(|e| e.state == state && !e.ready && map.stand(e) != Stand::Judge)
            .map(|e| (quiet(e), e))
            .filter(|(age, _)| *age > i64::from(most) * DAY)
            .collect();
        slow.sort_by_key(|(age, _)| -age);
        for (age, e) in slow {
            let text = format!(
                "{} has not moved in {} for {}: {}",
                e.id,
                settings.name(state),
                length(age),
                map.stand(e).command(e.id)
            );
            w.say("age", text);
        }
    }
    for (stand, state, most, else_) in [
        (Stand::Inbox, State::Inbox, days.inbox, "dropped"),
        (Stand::Next, State::Next, days.next, "parked"),
    ] {
        let mut slow: Vec<(i64, u32)> = map
            .open()
            .iter()
            .filter(|e| map.stand(e) == stand)
            // In whole days: the day an entry was written down has no hour.
            .map(|e| (now.day_of(now.secs) - now.day_of(now.secs - quiet(e)), e.id))
            .filter(|(age, _)| *age > i64::from(most))
            .collect();
        slow.sort_by_key(|(age, id)| (-age, *id));
        if let Some((_, first)) = slow.first() {
            let ids: Vec<String> = slow.iter().map(|(_, id)| id.to_string()).collect();
            let text = format!(
                "{} in {} for over {most} days: {}. Still wanted: {}; else `roadmap edit {first} --state {else_}`",
                ids.len(),
                settings.name(state),
                some(&ids),
                to_next(first)
            );
            w.say("age", text);
        }
    }
}

/// The first of `names`, and how many more there are.
pub(crate) fn some(names: &[String]) -> String {
    let shown = names.len().min(MOST_NAMED);
    let more = names.len() - shown;
    let list = names[..shown].join(", ");
    if more > 0 {
        format!("{list} and {more} more")
    } else {
        list
    }
}

/// The decision records against the entries.
fn records(w: &mut Watch, map: &Roadmap, settings: &Settings, sight: &dyn Sight) {
    let folders: Vec<String> = settings.adr.values().cloned().collect();
    let (texts, unread) = sight.records(&folders);
    let why = unread.iter().map(|why| format!("decision records ({why})"));
    w.unread.extend(why);
    let named: Vec<(&str, &str)> = map
        .all()
        .flat_map(|e| &e.adr)
        .filter_map(|id| parts(id))
        .collect();
    for text in &texts {
        let Some((id, name, last)) = id_of(settings, &text.file) else {
            continue;
        };
        let status = status(&text.text);
        if status.starts_with("proposed") || status.starts_with("draft") {
            w.proposed.push(id);
        } else if status.starts_with("accepted") && !named.contains(&(name.as_str(), last.as_str()))
        {
            w.say(
                "record",
                format!("{id} is accepted and no entry names it: `roadmap add \"<what is left of it>\" --adr {id}`"),
            );
        }
    }
    w.records = (texts, unread);
}

/// The name of an id and its last part: `site/amend/0012-b` is `site` and `0012-b`.
fn parts(id: &str) -> Option<(&str, &str)> {
    Some((id.split_once('/')?.0, id.rsplit_once('/')?.1))
}

/// The id of the record in `file`, with its name and its last part. A record itself is known by its number, a text in a folder below
/// (an amendment) by its whole name.
fn id_of(settings: &Settings, file: &str) -> Option<(String, String, String)> {
    let (name, inside) = settings.adr.iter().find_map(|(name, folder)| {
        let inside = file.strip_prefix(folder.trim_end_matches('/'))?;
        Some((name, inside.strip_prefix('/')?))
    })?;
    let inside = inside.rsplit_once('.').map_or(inside, |(stem, _)| stem);
    let last = match inside.rsplit_once('/') {
        Some((_, last)) => last,
        None => key(inside),
    };
    let id = match inside.rsplit_once('/') {
        Some((folder, _)) => format!("{name}/{folder}/{last}"),
        None => format!("{name}/{last}"),
    };
    Some((id, name.clone(), last.to_string()))
}

/// What the texts about one record have in common: its number, or its name when it has none yet.
pub(crate) fn key(last: &str) -> &str {
    let digits = last.bytes().take_while(u8::is_ascii_digit).count();
    let whole = last.as_bytes().get(digits).is_none_or(|b| *b == b'-');
    if digits > 0 && whole {
        &last[..digits]
    } else {
        last
    }
}

/// What a record says of its status, in small letters: behind `Status:`, or in the first line below a heading `Status`. Empty when it
/// says nothing; such a text is no record.
fn status(text: &str) -> String {
    let plain = |line: &str| {
        let line = line.to_lowercase();
        let start = line.trim_start_matches(|c: char| !c.is_alphanumeric());
        start.to_string()
    };
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let start = plain(line);
        let Some(rest) = start.strip_prefix("status") else {
            continue;
        };
        let rest = rest.trim_start_matches(['*', '_', ' ']);
        if let Some(said) = rest.strip_prefix(':') {
            return plain(said);
        }
        if rest.is_empty() && line.starts_with('#') {
            return lines.map(plain).find(|l| !l.is_empty()).unwrap_or_default();
        }
    }
    String::new()
}
