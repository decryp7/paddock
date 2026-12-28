//! The overview: what runs, what waits and what is wrong, on one page.

use crate::entry::{Entry, State};
use crate::roadmap::{Roadmap, counts};
use crate::settings::Settings;
use crate::sight::Sight;
use crate::time::{Now, length, seconds};
use crate::watch::{some, watch};
use crate::ways::{Stand, to_clear, to_next};
use serde_json::{Value, json};

/// The most warnings the page prints; the rest is a count.
const MOST_WARNINGS: usize = 10;
/// The most entries of a list on the page; the rest is a count.
const MOST_IN_A_LIST: usize = 5;

/// Something that needs a hand. It never stops a landing or a push.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    /// The rule: `limit`, `cleared`, `worktree`, `branch`, `date`, `age`, `record` or `file`.
    pub rule: &'static str,
    /// What is wrong and what to do.
    pub text: String,
}

/// Which entries the page shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    /// Only entries with this tag.
    pub tag: Option<String>,
    /// Only entries about a decision record, as a list.
    pub adrs: bool,
}

impl Filter {
    pub(crate) fn takes(&self, e: &Entry) -> bool {
        self.tag.as_ref().is_none_or(|t| e.tags.contains(t))
    }
}

/// The page, for a person and for a program.
#[derive(Debug, Clone, PartialEq)]
pub struct Overview {
    /// The page.
    pub text: String,
    /// The same as data.
    pub json: Value,
    /// Its warnings, all of them.
    pub warnings: Vec<Warning>,
}

/// What is wrong now, the oldest of a rule first, and what could not be measured.
pub fn warnings(
    map: &Roadmap,
    settings: &Settings,
    sight: &dyn Sight,
    now: &Now,
) -> (Vec<Warning>, Vec<String>) {
    let all = look(map, settings, sight, now);
    (all.found, all.unread)
}

/// All of it, for the page and for the board.
pub(crate) fn look(
    map: &Roadmap,
    settings: &Settings,
    sight: &dyn Sight,
    now: &Now,
) -> crate::watch::Watch {
    let (mut found, mut unread) = work(map, settings, sight);
    let (lying, blind) = idle(map, sight);
    let mut all = watch(map, settings, sight, now);
    found.extend(lying);
    unread.extend(blind);
    found.append(&mut all.found);
    unread.append(&mut all.unread);
    unread.extend(sight.unread());
    all.found = found;
    all.unread = unread;
    all
}

/// The limits, and work that nobody has checked out.
fn work(map: &Roadmap, settings: &Settings, sight: &dyn Sight) -> (Vec<Warning>, Vec<String>) {
    let (mut found, mut unread) = (Vec::new(), Vec::new());
    for state in [State::Building, State::Review] {
        let limit = settings.limits.of(state).unwrap_or(usize::MAX);
        let held = map.holding(state).len();
        if held > limit {
            found.push(Warning {
                rule: "limit",
                text: format!(
                    "{} {held} of {limit}: finish one first",
                    settings.name(state)
                ),
            });
        }
    }
    // A start as urgent is refused then; a return from review is not.
    let urgent = map.urgent_in(State::Building).len();
    if urgent > 1 {
        found.push(Warning {
            rule: "limit",
            text: format!(
                "{urgent} urgent entries in {}, and there is one place: finish one first",
                settings.name(State::Building)
            ),
        });
    }
    let cards = cards(map);
    let building: Vec<&&Entry> = cards
        .iter()
        .filter(|e| e.state == State::Building && !e.ready)
        .collect();
    if !building.is_empty() {
        match sight.worktrees() {
            Ok(live) => found.extend(
                building
                    .iter()
                    .filter(|e| !e.branch.iter().any(|b| live.contains(b)))
                    .map(|e| Warning {
                        rule: "worktree",
                        text: format!(
                            "{} is in {} and no worktree has {}: {} or {}",
                            e.id,
                            settings.name(State::Building),
                            e.branch.join(" or "),
                            map.stand(e).command(e.id),
                            to_next(e.id)
                        ),
                    }),
            ),
            Err(why) => unread.push(format!("worktrees ({why})")),
        }
    }
    (found, unread)
}

/// The entries with a branch, the one that moved longest ago first.
fn cards(map: &Roadmap) -> Vec<&Entry> {
    let mut cards: Vec<&Entry> = map.open().iter().filter(|e| !e.branch.is_empty()).collect();
    cards.sort_by_key(|e| e.moved.and_then(|m| seconds(&m, 0)).unwrap_or(i64::MIN));
    cards
}

/// Cleared work that lies still or was changed after its review, and what could not be measured. Cheap enough to follow every write.
pub fn idle(map: &Roadmap, sight: &dyn Sight) -> (Vec<Warning>, Vec<String>) {
    let (mut found, mut unread) = (Vec::new(), Vec::new());
    let cards = cards(map);
    let landing: Vec<&&Entry> = cards.iter().filter(|e| e.state == State::Landing).collect();
    if !landing.is_empty() {
        let runs = sight.landing();
        if let Err(why) = &runs {
            unread.push(format!("the landing ({why})"));
        }
        for e in landing {
            let Some(cleared) = &e.cleared else { continue };
            let holds: Vec<_> = e
                .branch
                .iter()
                .map(|b| (b, sight.holds(b, &cleared.head)))
                .collect();
            let unknown = holds
                .iter()
                .find_map(|(b, h)| Some((*b, h.as_ref().err()?)));
            if let Some((branch, why)) = unknown {
                unread.push(format!("{branch} against its cleared commit ({why})"));
            }
            let good = holds.iter().find(|(_, h)| *h == Ok(true)).map(|(b, _)| *b);
            // A clearance that could not be compared may still hold, so work that lies still is named all the same.
            if let Some(branch) = good.or(unknown.map(|(b, _)| b)) {
                if runs == Ok(None) {
                    found.push(Warning {
                        rule: "cleared",
                        text: format!(
                            "{} is cleared and no landing runs: {}",
                            e.id,
                            sight.land_command(branch)
                        ),
                    });
                }
            } else if !e.branch.is_empty() {
                found.push(Warning {
                    rule: "cleared",
                    text: format!(
                        "{} is cleared for an older commit ({}): review again, then {}",
                        e.id,
                        cleared.head,
                        to_clear(e.id)
                    ),
                });
            }
        }
    }
    (found, unread)
}

/// The page. `head` is what the store knows: changes that are not on the server and files that are not committed; `broken` is what is
/// wrong with the files themselves.
pub fn overview(
    map: &Roadmap,
    settings: &Settings,
    sight: &dyn Sight,
    now: &Now,
    filter: &Filter,
    head: &[String],
    broken: Option<&str>,
) -> Overview {
    let all = look(map, settings, sight, now);
    let (mut found, unread) = (all.found, all.unread);
    if let Some(broken) = broken {
        found.insert(
            0,
            Warning {
                rule: "file",
                text: format!("{broken} The page shows the last committed version."),
            },
        );
    }
    let open: Vec<&Entry> = map.open().iter().filter(|e| filter.takes(e)).collect();
    let mut page = Page::default();
    let mut first = vec![minute(now)];
    first.extend(sight.facts());
    first.extend(head.iter().cloned());
    page.line(&first.join("; "));
    if filter.adrs {
        records(&mut page, map, settings, filter);
    } else {
        runs(&mut page, map, settings, &open, now);
        waits(&mut page, map, settings, &open, &all.proposed);
        to_close(&mut page, map, &open);
        next(&mut page, map, &open);
        dates(&mut page, settings, &open, now);
        numbers_of_today(&mut page, map, filter, now);
        left(&mut page, map, settings, &open, all.old_branches);
    }
    let shown: Vec<String> = found
        .iter()
        .take(MOST_WARNINGS)
        .map(|w| format!("{:<9} {}", w.rule, w.text))
        .chain(
            (found.len() > MOST_WARNINGS)
                .then(|| format!("and {} more", found.len() - MOST_WARNINGS)),
        )
        .collect();
    page.block(&format!("WARNINGS ({})", found.len()), &shown);
    if !unread.is_empty() {
        page.line(&format!("not measured: {}", unread.join(", ")));
    }
    let used =
        |state| json!({"used": map.holding(state).len(), "limit": settings.limits.of(state)});
    let data = json!({
        "format": crate::FORMAT,
        "now": now.at.to_string(),
        "building": used(State::Building),
        "review": used(State::Review),
        "open": open
            .iter()
            .filter(|e| !filter.adrs || !e.adr.is_empty())
            .map(|e| e.json())
            .collect::<Vec<_>>(),
        "finished": map.finished().iter().filter(|e| filter.takes(e)).count(),
        "judge": map.to_judge().iter().map(|e| e.id).collect::<Vec<_>>(),
        "warnings": found.iter().map(|w| json!({"rule": w.rule, "text": w.text})).collect::<Vec<_>>(),
        "not_measured": unread,
        "old_branches": all.old_branches,
        "proposed": all.proposed,
        "head": head,
    });
    Overview {
        text: page.0,
        json: data,
        warnings: found,
    }
}

/// The moment of `now`, to the minute.
pub(crate) fn minute(now: &Now) -> String {
    let at = now.at.to_string().replace('T', " ");
    at.chars().take(16).collect()
}

#[derive(Default)]
struct Page(String);

/// How wide the name of a block is.
const NAME: usize = 13;

impl Page {
    fn line(&mut self, text: &str) {
        if !self.0.is_empty() {
            self.0.push('\n');
        }
        self.0.push_str(text.trim_end());
    }

    /// The block `name`: its first line beside the name, the others below it. An empty block is one line that says so.
    fn block(&mut self, name: &str, lines: &[String]) {
        let mut lines = lines.iter();
        self.line(&format!(
            "{name:<NAME$} {}",
            lines.next().map_or("-", String::as_str)
        ));
        for l in lines {
            self.line(&format!("{:<NAME$} {l}", ""));
        }
    }
}

fn some_of(mut lines: Vec<String>) -> Vec<String> {
    let more = lines.len().saturating_sub(MOST_IN_A_LIST);
    lines.truncate(MOST_IN_A_LIST);
    if more > 0 {
        lines.push(format!("and {more} more"));
    }
    lines
}

fn runs(page: &mut Page, map: &Roadmap, settings: &Settings, open: &[&Entry], now: &Now) {
    let of = |state: State| {
        let used = map.holding(state).len();
        let limit = settings.limits.of(state).unwrap_or_default();
        let over = if used > limit {
            " (OVER THE LIMIT)"
        } else {
            ""
        };
        format!("{} {used} of {limit}{over}", settings.name(state))
    };
    let landing = map
        .open()
        .iter()
        .filter(|e| e.state == State::Landing)
        .count();
    let mut lines = vec![format!(
        "{}, {}, {} {landing}",
        of(State::Building),
        of(State::Review),
        settings.name(State::Landing)
    )];
    for state in [State::Building, State::Review, State::Landing] {
        for e in open.iter().filter(|e| e.state == state) {
            let age = e
                .moved
                .as_ref()
                .and_then(|m| now.since(m))
                .map_or("-".into(), length);
            let mut marks = Vec::new();
            marks.extend(e.owner.clone());
            marks.extend(e.urgent.as_ref().map(|u| format!("urgent: {u}")));
            marks.extend(e.cleared.as_ref().map(|c| format!("cleared {}", c.head)));
            marks.extend((!counts(e) && e.urgent.is_none()).then(|| "no branch".to_string()));
            let stand = map.stand(e);
            let says = stand.way().page.filter(|_| stand != Stand::Judge);
            marks.extend(says.map(|says| format!("{says} {}", stand.command(e.id))));
            lines.push(format!(
                "{:<9} {:>4}  {}  [{}]  {age}  {}",
                settings.name(state),
                e.id,
                e.title,
                e.branch.join(", "),
                marks.join(", ")
            ));
        }
    }
    page.block("RUNS NOW", &lines);
}

fn waits(
    page: &mut Page,
    map: &Roadmap,
    settings: &Settings,
    open: &[&Entry],
    proposed: &[String],
) {
    let me = settings.me.as_ref();
    let own = |e: &Entry| me.is_some() && e.owner.as_ref() == me;
    let mut waiting: Vec<(bool, String)> = Vec::new();
    let mut blocked = 0;
    for e in open {
        if !map.waits_for(e).is_empty() {
            let question = map.stand(e) == Stand::Question;
            blocked += usize::from(question || (own(e) && e.state != State::Parked));
            continue;
        }
        match map.stand(e) {
            Stand::Question => {
                let says = Stand::Question.way().page.unwrap_or_default();
                let whom = e.owner.as_ref().filter(|_| !own(e));
                let whom = whom.map_or(String::new(), |o| format!(" ({o})"));
                let command = Stand::Question.command(e.id);
                waiting.push((
                    own(e),
                    format!("question {}{whom}: {}  {says} {command}", e.id, e.title),
                ));
            }
            Stand::Parked | Stand::Judge => {}
            _ if own(e) => waiting.push((true, format!("{} {}", e.id, e.title))),
            _ => {}
        }
    }
    // The person's own come first: the page shows only the first of a long list.
    waiting.sort_by_key(|(own, _)| !own);
    let lines: Vec<String> = waiting.into_iter().map(|(_, line)| line).collect();
    let count = lines.len();
    let mut shown = some_of(lines);
    if blocked > 0 {
        shown.push(format!("{blocked} more wait for other entries first"));
    }
    if !proposed.is_empty() {
        shown.push(format!(
            "{} decision records say Proposed: {}",
            proposed.len(),
            some(proposed)
        ));
    }
    page.block(&format!("FOR YOU ({count})"), &shown);
}

/// The entries whose work is all finished. Nobody has to decide anything about them, so they wait for no one: whoever keeps the roadmap
/// closes them.
fn to_close(page: &mut Page, map: &Roadmap, open: &[&Entry]) {
    let lines: Vec<String> = open
        .iter()
        .filter(|e| map.stand(e) == Stand::Judge)
        .map(|e| {
            let command = Stand::Judge.command(e.id);
            format!("{} {}  {command}", e.id, e.title)
        })
        .collect();
    if !lines.is_empty() {
        page.block(&format!("TO CLOSE ({})", lines.len()), &some_of(lines));
    }
}

fn next(page: &mut Page, map: &Roadmap, open: &[&Entry]) {
    let lines: Vec<String> = open
        .iter()
        .filter(|e| map.stand(e) == Stand::Next)
        .map(|e| {
            let needs = map.waits_for(e);
            let after: Vec<String> = needs.iter().map(u32::to_string).collect();
            let after = if after.is_empty() {
                String::new()
            } else {
                format!("  (after {})", after.join(", "))
            };
            format!("{} {}{after}", e.id, e.title)
        })
        .collect();
    page.block("NEXT", &some_of(lines));
}

fn dates(page: &mut Page, settings: &Settings, open: &[&Entry], now: &Now) {
    let mut dated: Vec<(i64, &Entry)> = open
        .iter()
        .filter(|e| e.state != State::Parked)
        .filter_map(|e| Some((now.day_of(seconds(e.due.as_ref()?, now.offset)?), *e)))
        .filter(|(day, _)| *day <= now.day_of(now.secs) + i64::from(settings.days.date))
        .collect();
    dated.sort_by_key(|(day, _)| *day);
    let lines = dated
        .iter()
        .map(|(day, e)| {
            let late = if *day < now.day_of(now.secs) {
                " OVERDUE"
            } else {
                ""
            };
            let due = e.due.map_or(String::new(), |d| d.to_string());
            format!("{due}{late}  {} {}", e.id, e.title)
        })
        .collect();
    page.block("DATES", &some_of(lines));
}

fn numbers_of_today(page: &mut Page, map: &Roadmap, filter: &Filter, now: &Now) {
    let today = |at: Option<&toml::value::Datetime>| {
        at.and_then(|a| seconds(a, now.offset))
            .is_some_and(|s| now.day_of(s) == now.day_of(now.secs))
    };
    let finished = map
        .finished()
        .iter()
        .filter(|e| filter.takes(e) && e.state == State::Done && today(e.moved.as_ref()))
        .count();
    let added = map
        .all()
        .filter(|e| filter.takes(e) && today(Some(&e.added)))
        .count();
    page.block("TODAY", &[format!("finished {finished}, added {added}")]);
}

fn left(page: &mut Page, map: &Roadmap, settings: &Settings, open: &[&Entry], old_branches: usize) {
    // The hours of a heading are those of the open entries that serve it.
    let work: Vec<&&Entry> = open
        .iter()
        .filter(|e| map.serving(e.id).all(|s| s.state.finished()))
        .collect();
    let with: Vec<f64> = work.iter().filter_map(|e| e.hours).collect();
    // The sum of nothing is -0 for the standard library, and would be printed that way.
    let hours = with.iter().fold(0.0, |sum, h| sum + h);
    page.block(
        "LEFT",
        &[format!(
            "{} open, {} with hours ({hours} h); no hours for the others",
            work.len(),
            with.len()
        )],
    );
    let aside = |state: State| {
        let n = open.iter().filter(|e| e.state == state).count();
        format!("{} {n}", settings.name(state))
    };
    let mut lines = vec![format!(
        "{}, {}: {} takes one in",
        aside(State::Inbox),
        aside(State::Parked),
        to_next("<number>")
    )];
    if let Some(from) = settings.from.as_ref().filter(|_| old_branches > 0) {
        lines.push(format!(
            "{old_branches} more branches without an entry are from before {from}; a new commit brings one back"
        ));
    }
    page.block("ASIDE", &lines);
}

/// The entries about decision records, the open ones first.
fn records(page: &mut Page, map: &Roadmap, settings: &Settings, filter: &Filter) {
    let lines: Vec<String> = map
        .all()
        .filter(|e| filter.takes(e) && !e.adr.is_empty())
        .map(|e| {
            format!(
                "{}  {:<9} {} {}",
                e.adr.join(", "),
                settings.name(e.state),
                e.id,
                e.title
            )
        })
        .collect();
    page.block(&format!("RECORDS ({})", lines.len()), &lines);
}

/// Everything about one entry. `long` is the text of its file in the notes folder.
pub fn show(
    map: &Roadmap,
    settings: &Settings,
    now: &Now,
    entry: &Entry,
    long: Option<&str>,
) -> String {
    let mut lines = vec![format!("{} {}", entry.id, entry.title)];
    for (key, value) in entry.fields() {
        let value = match &value {
            toml::Value::String(s) if key == "state" => {
                let shown = settings.name(entry.state);
                let age = entry.moved.as_ref().and_then(|m| now.since(m));
                match age {
                    Some(age) if shown == s => format!("{s}, for {}", length(age)),
                    Some(age) => format!("{shown} ({s}), for {}", length(age)),
                    None => shown.to_string(),
                }
            }
            toml::Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        if !matches!(key, "id" | "title") {
            lines.push(format!("  {key:<10} {value}"));
        }
    }
    let stand = map.stand(entry);
    lines.push(format!(
        "  {:<10} {}; else {}",
        "goes on",
        stand.way().by,
        stand.command(entry.id)
    ));
    let line = |e: &Entry| format!("    {} {:<9} {}", e.id, settings.name(e.state), e.title);
    let work: Vec<&Entry> = map.serving(entry.id).collect();
    if !work.is_empty() {
        let finished = work.iter().filter(|e| e.state.finished()).count();
        lines.push(format!("  {finished} of {} finished:", work.len()));
        lines.extend(work.iter().map(|e| line(e)));
    }
    let linked: Vec<&Entry> = entry
        .serves
        .iter()
        .chain(&entry.needs)
        .filter_map(|id| map.get(*id))
        .collect();
    if !linked.is_empty() {
        lines.push("  linked:".into());
        lines.extend(linked.iter().map(|e| line(e)));
    }
    if let Some(long) = long {
        lines.push(String::new());
        lines.push(long.trim_end().to_string());
    }
    lines.join("\n")
}
