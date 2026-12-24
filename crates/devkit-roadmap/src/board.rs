//! The board: the entries as cards in one HTML file that a browser opens from the disk. It is a picture of the moment it was written: it
//! has no script, loads nothing and changes nothing.

use crate::entry::{Entry, Kind, State};
use crate::roadmap::{Roadmap, counts};
use crate::settings::Settings;
use crate::sight::Sight;
use crate::time::{Now, length, seconds};
use crate::view::{Filter, look};
use crate::ways::Stand;

/// The first line of every board, by which a file is known to be one.
pub const BOARD_MARK: &str = "<!doctype html><!-- roadmap board -->";

const STYLE: &str = include_str!("board.css");
/// The cards of a column that are open to see; the others are one click away, and the browser's own search finds them.
const MOST_OPEN: usize = 25;

/// A word on a card, with the look it has beside it.
type Mark = (&'static str, String);

/// The board. `head` and `broken` are as for [`crate::overview`].
pub fn board(
    map: &Roadmap,
    settings: &Settings,
    sight: &dyn Sight,
    now: &Now,
    filter: &Filter,
    head: &[String],
    broken: Option<&str>,
) -> String {
    let seen = look(map, settings, sight, now);
    let open: Vec<&Entry> = map.open().iter().filter(|e| filter.takes(e)).collect();
    // What only the person can do or answer has a column of its own.
    let yours = |e: &Entry| {
        let question =
            map.stand(e) == Stand::Question && e.owner.is_none() && map.waits_for(e).is_empty();
        matches!(e.state, State::Inbox | State::Next)
            && map.stand(e) != Stand::Judge
            && (map.is_yours(settings, e) || question)
    };
    // A decision, and work that others do, is a heading and no work of its own until someone works on it itself.
    let heading = |e: &Entry| {
        matches!(e.state, State::Inbox | State::Next)
            && !yours(e)
            && (e.kind == Kind::Decision || matches!(map.stand(e), Stand::Heading | Stand::Judge))
    };
    let mut page = String::from(BOARD_MARK);
    page.push_str(
        "\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>Roadmap board</title>\n<style>\n",
    );
    page.push_str(STYLE);
    page.push_str("</style>\n</head>\n<body>\n<header>\n<h1>Roadmap board</h1>\n");
    let mut facts = vec![format!("As of {}", crate::view::minute(now))];
    facts.extend(
        filter
            .tag
            .iter()
            .map(|t| format!("only entries tagged {t}")),
    );
    facts.extend(sight.facts());
    facts.extend(head.iter().cloned());
    page.push_str(&format!("<p>{}</p>\n", safe(&facts.join("; "))));
    if let Some(broken) = broken {
        page.push_str(&format!(
            "<p><span class=\"mark bad\">broken file</span> {} The board shows the last committed version.</p>\n",
            safe(broken)
        ));
    }
    if !seen.found.is_empty() {
        let warnings: String = seen
            .found
            .iter()
            .map(|w| format!("<li>{}: {}</li>\n", safe(w.rule), safe(&w.text)))
            .collect();
        page.push_str(&format!(
            "<details><summary><span class=\"mark you\">{} warning{}</span></summary>\n<ul tabindex=\"0\">\n{warnings}</ul>\n</details>\n",
            seen.found.len(),
            if seen.found.len() == 1 { "" } else { "s" }
        ));
    }
    page.push_str("</header>\n<main>\n");
    let cards: Vec<String> = open
        .iter()
        .filter(|e| yours(e))
        .map(|e| card(e, &marks(map, settings, e), now))
        .collect();
    let count = cards.len().to_string();
    let yours_first = Column {
        name: "waits for you",
        count,
        ..Column::default()
    };
    column(&mut page, &yours_first, &cards);
    for state in [
        State::Inbox,
        State::Next,
        State::Building,
        State::Review,
        State::Landing,
    ] {
        let cards: Vec<String> = open
            .iter()
            .filter(|e| e.state == state && !yours(e) && !heading(e))
            .map(|e| card(e, &marks(map, settings, e), now))
            .collect();
        // A limit counts what holds a place in the whole roadmap, whatever the filter shows.
        let (count, over) = match settings.limits.of(state) {
            Some(limit) => {
                let used = map.holding(state).len();
                (format!("{used} of {limit}"), used > limit)
            }
            None => (cards.len().to_string(), false),
        };
        let of = Column {
            name: settings.name(state),
            count,
            over,
            cut: true,
        };
        column(&mut page, &of, &cards);
    }
    let today = |e: &&Entry| {
        let at = e.moved.as_ref().and_then(|m| seconds(m, now.offset));
        at.is_some_and(|s| now.day_of(s) == now.day_of(now.secs))
    };
    let done: Vec<String> = map
        .finished()
        .iter()
        .filter(|e| e.state == State::Done && filter.takes(e))
        .filter(today)
        .map(|e| card(e, &[], now))
        .rev()
        .collect();
    let name = format!("{} today", settings.name(State::Done));
    let of = Column {
        name: &name,
        count: done.len().to_string(),
        over: false,
        cut: true,
    };
    column(&mut page, &of, &done);
    let parked = open.iter().filter(|e| e.state == State::Parked).count();
    let mut foot = format!("{} {parked}, not shown.", settings.name(State::Parked));
    let headings: Vec<&&Entry> = open.iter().filter(|e| heading(e)).collect();
    if !headings.is_empty() {
        foot.push_str(&format!(
            " {} decisions and headings are not cards: `roadmap find <words>` finds them.",
            headings.len()
        ));
    }
    let finished = headings.iter().filter(|e| map.stand(e) == Stand::Judge);
    let finished = finished.count();
    if finished > 0 {
        foot.push_str(&format!(
            " The parts of {finished} are all finished: `roadmap` names what to close."
        ));
    }
    let mut unread = seen.unread;
    unread.dedup();
    if !unread.is_empty() {
        foot.push_str(&format!(" Not measured: {}.", unread.join(", ")));
    }
    page.push_str(&format!(
        "</main>\n<footer>{}</footer>\n</body>\n</html>\n",
        safe(&foot)
    ));
    page
}

/// What a card says beside its title.
fn marks(map: &Roadmap, settings: &Settings, e: &Entry) -> Vec<Mark> {
    let stand = map.stand(e);
    let mut marks: Vec<Mark> = Vec::new();
    marks.extend(
        e.urgent
            .as_ref()
            .map(|why| ("bad", format!("urgent: {why}"))),
    );
    // The limit above the column does not count this card; without the word the number looks wrong.
    if settings.limits.of(e.state).is_some() && !counts(e) {
        let why = if e.branch.is_empty() {
            "no branch, not counted"
        } else {
            "not counted"
        };
        marks.push(("plain", why.into()));
    }
    if map.is_yours(settings, e) && e.state.active() {
        marks.push(("you", "waits for you".into()));
    }
    marks.extend((stand == Stand::Question).then(|| ("plain", "question".into())));
    marks.extend((stand == Stand::Judge).then(|| ("plain", "all its work is finished".into())));
    let needs = map.waits_for(e);
    if !needs.is_empty() {
        let needs: Vec<String> = needs.iter().map(u32::to_string).collect();
        marks.push(("bad", format!("blocked by {}", needs.join(", "))));
    }
    marks.extend(e.ready.then(|| ("good", "ready for review".into())));
    marks.extend(e.cleared.as_ref().map(|_| ("good", "cleared".into())));
    marks
}

fn card(e: &Entry, marks: &[Mark], now: &Now) -> String {
    let mut foot = vec![e.id.to_string()];
    let since = e.moved.as_ref().unwrap_or(&e.added);
    foot.extend(now.since(since).map(length));
    foot.extend(e.owner.clone());
    let marks: String = marks
        .iter()
        .map(|(look, says)| format!("<span class=\"mark {look}\">{}</span>", safe(says)))
        .collect();
    // In most columns the style shows the first lines of a long title; the whole of it is what the pointer shows.
    let title = safe(&e.title);
    format!(
        "<li><p class=\"title\" title=\"{title}\">{title}</p>{marks}<p class=\"foot\">{}</p></li>\n",
        safe(&foot.join(" \u{b7} "))
    )
}

/// The head of a column.
#[derive(Default)]
struct Column<'a> {
    name: &'a str,
    count: String,
    /// Whether the count is over the limit.
    over: bool,
    /// Whether a long title is cut to its first lines. What waits for the person is read whole.
    cut: bool,
}

fn column(page: &mut String, of: &Column<'_>, cards: &[String]) {
    let over = if of.over {
        "<span class=\"mark bad\">over the limit</span>"
    } else {
        ""
    };
    let (name, count) = (safe(of.name), &of.count);
    let cut = if of.cut { " class=\"cut\"" } else { "" };
    // The region takes the focus so that the keyboard can scroll it.
    page.push_str(&format!(
        "<section{cut} tabindex=\"0\" aria-label=\"{name}\">\n<h2><span class=\"name\">{name}</span> <span class=\"count\">{count}</span>{over}</h2>\n"
    ));
    let (first, rest) = cards.split_at(cards.len().min(MOST_OPEN));
    if first.is_empty() {
        page.push_str("<p class=\"none\">nothing here</p>\n");
    } else {
        page.push_str(&format!("<ol>\n{}</ol>\n", first.concat()));
    }
    if !rest.is_empty() {
        page.push_str(&format!(
            "<details><summary>{} more</summary>\n<ol start=\"{}\">\n{}</ol>\n</details>\n",
            rest.len(),
            first.len() + 1,
            rest.concat()
        ));
    }
    page.push_str("</section>\n");
}

/// `text` as it is read, whatever signs it holds: the only way a text gets onto the board.
fn safe(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}
