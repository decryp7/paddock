//! What the page says about the logs and the programs, without a window.

use crate::pages::parts::Tone;
use crate::pages::words::{ago, count, list, moment};
use dyno_core::health::Severity;
use dyno_core::issues::{Issue, IssueKind, IssuesOverview, SavedIssues, SourceState, SourceStatus, Stability};
use dyno_core::time::Timestamp;
use dyno_core::unusual::baseline::MAX_ITEMS;
use dyno_core::unusual::{Level, Reason, Signing, UnusualItem, UnusualOverview};
use gpui::chart::{Line, Reading, Style};
use gpui::number::Region;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::ToSpan;
use std::collections::HashSet;

/// How the person looks at the issues.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Look {
    pub search: String,
    pub app: Option<String>,
    pub kind: Option<IssueKind>,
}

impl Look {
    pub fn is_narrowed(&self) -> bool {
        *self != Self::default()
    }

    fn lets(&self, issue: &Issue) -> bool {
        let wanted = self.search.trim().to_lowercase();
        let has = |text: &str| text.to_lowercase().contains(&wanted);
        self.app.as_ref().is_none_or(|app| *app == issue.app)
            && self.kind.is_none_or(|kind| kind == issue.kind)
            && (wanted.is_empty() || [&issue.app, &issue.title, &issue.evidence].into_iter().any(|t| has(t)) || has(issue.kind.label()))
    }

    /// "Only Notes, App crash."
    pub fn words(&self) -> Option<String> {
        let kind = self.kind.map(IssueKind::label);
        let only: Vec<&str> = self.app.as_deref().into_iter().chain(kind).collect();
        (!only.is_empty()).then(|| format!("Only {}.", list(&only)))
    }
}

/// The day of an issue where the computer stands. `None`: a time beyond all calendars.
pub(super) fn day(at: Timestamp, zone: &TimeZone) -> Option<Date> {
    // conformance: dropped-error — a time beyond all calendars has no day
    let at = jiff::Timestamp::from_millisecond(at.millis()).ok()?;
    Some(at.to_zoned(zone.clone()).date())
}

/// "Today", "Yesterday", or the date.
pub(super) fn day_named(day: Option<Date>, today: Option<Date>, region: &Region) -> String {
    let Some(day) = day else {
        return "At a time that is not known".into();
    };
    let yesterday = today.and_then(|today| today.checked_sub(1.day()).ok());
    match Some(day) {
        same if same == today => "Today".into(),
        same if same == yesterday => "Yesterday".into(),
        _ => region.date(day),
    }
}

/// A row of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Row {
    /// A day, and how many of its issues match.
    Day(Option<Date>, usize),
    /// The issue at this place.
    At(usize),
}

/// The days with their issues, in the order of the issues. A folded day shows only itself.
pub(super) fn rows(issues: &[Issue], look: &Look, folded: &HashSet<Option<Date>>, zone: &TimeZone) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let mut head: Option<(usize, Option<Date>)> = None;
    for (i, issue) in issues.iter().enumerate().filter(|(_, issue)| look.lets(issue)) {
        let of = day(issue.at, zone);
        let at = match head {
            Some((at, day)) if day == of => at,
            _ => {
                rows.push(Row::Day(of, 0));
                head = Some((rows.len() - 1, of));
                rows.len() - 1
            }
        };
        if let Some(Row::Day(_, many)) = rows.get_mut(at) {
            *many += 1;
        }
        if !folded.contains(&of) {
            rows.push(Row::At(i));
        }
    }
    rows
}

/// The logs that Dyno doesn't know, each with the reason.
pub(super) fn gaps(sources: &[SourceStatus]) -> Vec<String> {
    let gap = |s: &SourceStatus| match &s.state {
        SourceState::Read(_) => None,
        SourceState::Unavailable(why) => Some(format!("{} could not be read: {why}", s.label)),
        SourceState::Pending => Some(format!("{}: not read yet.", s.label)),
    };
    sources.iter().filter_map(gap).collect()
}

/// The logs that this computer has and Dyno has read.
fn is_whole(read: &IssuesOverview) -> bool {
    !read.sources.is_empty() && gaps(&read.sources).is_empty()
}

/// How steady the computer was today.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Score {
    /// Of 100, and what that means.
    Is(String, String),
    /// Why nobody knows it.
    NotKnown(&'static str),
}

pub(super) fn score(read: &IssuesOverview) -> Score {
    let Some((score, rating)) = read.score.zip(read.rating) else {
        let waits = read.sources.iter().any(|s| s.state == SourceState::Pending);
        return Score::NotKnown(match (read.sources.is_empty(), waits) {
            (true, _) => "There is no log on this system that Dyno can read.",
            (_, true) => "The system logs have not been read yet.",
            _ => "No system log could be read.",
        });
    };
    // A log that nobody read can only make it worse.
    if is_whole(read) {
        Score::Is(format!("{score} of 100"), rating.label().into())
    } else if rating == Stability::Unstable {
        Score::Is(format!("At most {score} of 100"), rating.label().into())
    } else {
        let words = format!("{}, as far as the logs could be read", rating.label());
        Score::Is(format!("At most {score} of 100"), words)
    }
}

/// How many issues there were, and against the same time before.
pub(super) fn trend(read: &IssuesOverview, region: &Region) -> String {
    let (days, now, before) = (read.days, read.trend.current, read.trend.previous);
    let many = count(now.into(), "issue", "issues", region);
    if !is_whole(read) {
        return match now {
            0 => format!("No issue in {days} days in what could be read"),
            _ => format!("At least {many} in {days} days"),
        };
    }
    let against = match (now, before) {
        (0, 0) => return format!("No issues in {days} days"),
        (now, before) if now == before => "the same as".into(),
        (now, before) if now > before => format!("{} more than", region.number((now - before).into(), 0)),
        (now, before) => format!("{} fewer than", region.number((before - now).into(), 0)),
    };
    let many = if now == 0 { "No issues".into() } else { many };
    format!("{many} in {days} days, {against} the {days} before")
}

/// "2 of 3 logs read, 5 minutes ago".
pub(super) fn logs(read: &IssuesOverview, now: Timestamp, region: &Region) -> String {
    let all = read.sources.len();
    if all == 0 {
        return "There is no log to read on this system.".into();
    }
    let Some(at) = read.scanned_at else {
        return "The system logs have not been read yet. Dyno reads them soon after it starts, and then every 15 minutes.".into();
    };
    let known = read.sources.iter().filter(|s| s.is_readable()).count();
    let number = |n: usize| region.number(n as f64, 0);
    let logs = if all == 1 { "log" } else { "logs" };
    format!("{} of {} {logs} read, {}", number(known), number(all), ago(at, now))
}

/// What stands in the place of a list without a row.
pub(super) fn empty(read: &IssuesOverview, look: &Look) -> (&'static str, String, &'static str) {
    if !read.issues.is_empty() || look.is_narrowed() {
        let more = "Clear the search or the filter to see all of them.";
        ("nothing-matches", "Nothing matches this filter".into(), more)
    } else if is_whole(read) {
        let title = format!("No issues in the last {} days", read.days);
        ("no-issues", title, "The system logged no crash and no other problem.")
    } else {
        let title = format!("No issue in the last {} days in what could be read", read.days);
        ("no-readable-issues", title, "There may be others: not every log could be read.")
    }
}

/// How many of the issues the list has when it has not all of them.
pub(super) fn cut(read: &IssuesOverview, region: &Region) -> Option<String> {
    let number = |n: usize| region.number(n as f64, 0);
    let (shown, all) = (read.issues.len(), read.total as usize);
    (shown < all).then(|| format!("The newest {} of {} issues are listed.", number(shown), number(all)))
}

/// What a read of the logs found.
pub(super) fn was_read(read: &IssuesOverview, region: &Region) -> (Tone, String) {
    let days = read.days;
    let many = |none: &str| match read.total {
        0 => none.to_owned(),
        n => count(n.into(), "issue", "issues", region),
    };
    if read.sources.is_empty() {
        (Tone::Warning, "There is no log to read on this system.".into())
    } else if is_whole(read) {
        let many = many("no issues");
        (Tone::Good, format!("Read the system logs: {many} in the last {days} days."))
    } else if read.score.is_none() {
        (Tone::Warning, "No system log could be read.".into())
    } else {
        let many = many("no issue");
        let words = format!("Not every system log could be read. The others tell of {many} in the last {days} days.");
        (Tone::Warning, words)
    }
}

pub(super) fn was_saved(file: &SavedIssues, region: &Region) -> String {
    let many = count(file.count.into(), "issue", "issues", region);
    format!("Saved {many} to {}", file.path)
}

/// A column for each day.
pub(super) fn columns(read: &IssuesOverview) -> Vec<Line> {
    let days = read.daily.clone();
    let whole = is_whole(read);
    let readings = days.iter().map(|d| Reading::new(d.day.millis(), f64::from(d.score))).collect();
    let says = move |reading: &Reading, region: &Region| {
        let of = days.iter().find(|d| d.day.millis() == reading.at);
        of.map(|d| said_of_a_day(d.score, d.issues, whole, region))
            .unwrap_or_default()
            .into()
    };
    vec![Line::new("Stability", readings)
        .style(Style::Columns)
        .gap_after(2 * dyno_core::time::DAY)
        .says(says)]
}

fn said_of_a_day(score: u32, issues: u32, whole: bool, region: &Region) -> String {
    let many = match (issues, whole) {
        (0, true) => "no issues".into(),
        (0, false) => "no issue in what could be read".into(),
        (n, true) => count(n.into(), "issue", "issues", region),
        (n, false) => format!("at least {}", count(n.into(), "issue", "issues", region)),
    };
    let most = if whole { "" } else { "at most " };
    format!("{most}{score} of 100, {many}")
}

pub(super) fn severity(severity: Severity) -> &'static str {
    match severity {
        Severity::Critical => "Critical",
        Severity::Warning => "Warning",
        Severity::Info => "Information",
    }
}

/// What it is about: the program, or without one the event.
pub(super) fn about(issue: &Issue) -> &str {
    if issue.app.is_empty() {
        &issue.title
    } else {
        &issue.app
    }
}

/// An issue as it is copied.
pub(super) fn copied(issue: &Issue, now: Timestamp, zone: &TimeZone, region: &Region) -> String {
    let at = moment(issue.at, now, zone, region);
    let mut words = format!("{}: {}\n{at}", issue.kind.label(), issue.title);
    if !issue.evidence.is_empty() {
        words += &format!("\n{}", issue.evidence);
    }
    words
}

/// What the person may search the web for. They can change it before anything is sent.
pub(super) fn searched(issue: &Issue) -> String {
    let name = if issue.app.is_empty() || issue.title.contains(&issue.app) {
        String::new()
    } else {
        format!("{} ", issue.app)
    };
    format!("{name}{}", issue.title)
}

/// Why the program is listed, without what the word "new" says already.
fn odd(item: &UnusualItem) -> Vec<&str> {
    let new = Reason::FirstSeen.text();
    item.reasons.iter().filter(|r| **r != new).map(String::as_str).collect()
}

/// "Unusual because it runs from a temporary folder and is not signed by any publisher".
pub(super) fn why(item: &UnusualItem) -> String {
    let odd = list(&odd(item));
    match (item.level, odd.is_empty()) {
        (Level::Unusual, false) => format!("Unusual because it {odd}"),
        (Level::New, false) => format!("New on this computer; it {odd}"),
        (_, true) => "New on this computer".into(),
    }
}

/// Each reason as a sentence.
pub(super) fn reasons(item: &UnusualItem) -> Vec<String> {
    item.reasons.iter().map(|r| format!("It {r}.")).collect()
}

pub(super) fn publisher(signing: &Signing) -> String {
    match signing {
        Signing::Signed(name) => name.clone(),
        Signing::Unsigned => "Not signed".into(),
        Signing::Invalid => "The signature does not check out".into(),
        Signing::Unchecked => "Not checked yet".into(),
        Signing::Unknown => "Not known: the system could not tell".into(),
    }
}

pub(super) fn runs(item: &UnusualItem) -> &'static str {
    if item.running {
        "Running"
    } else {
        "Not running"
    }
}

/// "3 new or unusual programs"; nothing while there is none, or while Dyno doesn't look.
pub(super) fn how_many(read: &UnusualOverview, region: &Region) -> Option<String> {
    let many = read.items.len();
    if many == 0 || !read.enabled {
        return None;
    }
    let words = count(many as u64, "new or unusual program", "new or unusual programs", region);
    Some(if many >= MAX_ITEMS { format!("At least {words}") } else { words })
}

/// How far Dyno knows what is normal here.
pub(super) fn learns(read: &UnusualOverview, zone: &TimeZone, region: &Region) -> String {
    match (read.learning.until, read.learning.active) {
        (None, _) => "Dyno is about to start learning what is normal here.".into(),
        (Some(until), true) => format!("Learning what is normal here until {}.", moment(until, read.at, zone, region)),
        (Some(_), false) => format!("Watching {}.", count(read.known.into(), "known program", "known programs", region)),
    }
}

/// What stands in the place of an empty list. Off, learning and "nothing new" are three things.
pub(super) fn no_programs(read: &UnusualOverview) -> (&'static str, &'static str, &'static str) {
    if !read.enabled {
        return (
            "programs-off",
            "Watching for new programs is off",
            "Turn it on in the settings, and Dyno notes which programs run here and lists new ones. It never ends or removes one.",
        );
    }
    if read.learning.active || read.learning.until.is_none() {
        return (
            "programs-learning",
            "Dyno is learning what is normal here",
            "It lists nothing until then. After that, a program that it hasn't seen before stands here, with the reasons to look at it.",
        );
    }
    (
        "no-programs",
        "Nothing new",
        "Every program that Dyno saw here is one that it knows. A new one stands here for a while, with the reasons to look at it.",
    )
}
