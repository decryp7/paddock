//! The board: the entries as cards in one HTML file that a browser opens from the disk. It is a picture of the moment it was written: it
//! has no script, loads nothing and changes nothing.

use crate::entry::{Entry, Kind, State};
use crate::page::{Attribute, Frame, Html};
use crate::roadmap::{Roadmap, counts};
use crate::settings::Settings;
use crate::sight::Sight;
use crate::time::{Now, length, seconds};
use crate::view::{Filter, look};
use crate::ways::Stand;

/// The first line of every board, by which a file is known to be one.
pub const BOARD_MARK: &str = "<!doctype html><!-- roadmap board -->";

const FRAME: Frame = Frame {
    mark: BOARD_MARK,
    title: "Roadmap board",
    look: include_str!("board.css"),
    script: None,
};
/// The cards of a column that are open to see; the others are one click away, and the browser's own search finds them.
const MOST_OPEN: usize = 25;

/// A word on a card, with the look it has beside it.
type Mark = (&'static str, String);

impl Roadmap {
    /// What only the person of the settings can do or answer now, in the order of work.
    pub fn for_you(&self, settings: &Settings) -> Vec<&Entry> {
        self.open()
            .iter()
            .filter(|e| self.is_for_you(settings, e))
            .collect()
    }

    fn is_for_you(&self, settings: &Settings, e: &Entry) -> bool {
        let stand = self.stand(e);
        let question =
            stand == Stand::Question && e.owner.is_none() && self.waits_for(e).is_empty();
        matches!(e.state, State::Inbox | State::Next)
            && stand != Stand::Judge
            && (self.is_yours(settings, e) || question)
    }
}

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
    let yours = |e: &Entry| map.is_for_you(settings, e);
    // A decision, and work that others do, is a heading and no work of its own until someone works on it itself.
    let heading = |e: &Entry| {
        matches!(e.state, State::Inbox | State::Next)
            && !yours(e)
            && (e.kind == Kind::Decision || matches!(map.stand(e), Stand::Heading | Stand::Judge))
    };
    let mut header = Html::fixed("<h1>Roadmap board</h1>\n");
    let mut facts = vec![format!("As of {}", crate::view::minute(now))];
    facts.extend(
        filter
            .tag
            .iter()
            .map(|t| format!("only entries tagged {t}")),
    );
    facts.extend(sight.facts());
    facts.extend(head.iter().cloned());
    header.push([
        Html::element("p", &[], Html::text(&facts.join("; "))),
        Html::fixed("\n"),
    ]);
    if let Some(broken) = broken {
        header.push([
            Html::fixed("<p><span class=\"mark bad\">broken file</span> "),
            Html::text(broken),
            Html::fixed(" The board shows the last committed version.</p>\n"),
        ]);
    }
    if !seen.found.is_empty() {
        let many = if seen.found.len() == 1 { "" } else { "s" };
        let count = format!("{} warning{many}", seen.found.len());
        header.push([
            Html::fixed("<details><summary>"),
            Html::element(
                "span",
                &[(Attribute::Class, "mark you")],
                Html::text(&count),
            ),
            Html::fixed("</summary>\n<ul tabindex=\"0\">\n"),
        ]);
        header.push(
            seen.found
                .iter()
                .map(|w| row(Html::text(&format!("{}: {}", w.rule, w.text))))
                .collect::<Html>(),
        );
        header.push(Html::fixed("</ul>\n</details>\n"));
    }
    let mut main = Html::new();
    let cards: Vec<Html> = open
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
    column(&mut main, &yours_first, &cards);
    for state in [
        State::Inbox,
        State::Next,
        State::Building,
        State::Review,
        State::Landing,
    ] {
        let cards: Vec<Html> = open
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
        column(&mut main, &of, &cards);
    }
    let today = |e: &&Entry| {
        let at = e.moved.as_ref().and_then(|m| seconds(m, now.offset));
        at.is_some_and(|s| now.day_of(s) == now.day_of(now.secs))
    };
    let done: Vec<Html> = map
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
    column(&mut main, &of, &done);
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
    FRAME.page(&header, &main, &Html::text(&foot))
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

/// A line of a list.
fn row(inner: impl Into<Html>) -> Html {
    [Html::element("li", &[], inner), Html::fixed("\n")].into()
}

fn card(e: &Entry, marks: &[Mark], now: &Now) -> Html {
    let mut foot = vec![e.id.to_string()];
    let since = e.moved.as_ref().unwrap_or(&e.added);
    foot.extend(now.since(since).map(length));
    foot.extend(e.owner.clone());
    let marks: Html = marks
        .iter()
        .map(|(look, says)| {
            let class = format!("mark {look}");
            Html::element("span", &[(Attribute::Class, &class)], Html::text(says))
        })
        .collect();
    // In most columns the style shows the first lines of a long title; the whole of it is what the pointer shows.
    let title = [(Attribute::Class, "title"), (Attribute::Title, &e.title)];
    row([
        Html::element("p", &title, Html::text(&e.title)),
        marks,
        Html::element(
            "p",
            &[(Attribute::Class, "foot")],
            Html::text(&foot.join(" \u{b7} ")),
        ),
    ])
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

fn column(page: &mut Html, of: &Column<'_>, cards: &[Html]) {
    let mut head: Html = [
        Html::element("span", &[(Attribute::Class, "name")], Html::text(of.name)),
        Html::fixed(" "),
        Html::element(
            "span",
            &[(Attribute::Class, "count")],
            Html::text(&of.count),
        ),
    ]
    .into();
    if of.over {
        head.push(Html::fixed(
            "<span class=\"mark bad\">over the limit</span>",
        ));
    }
    let mut inner: Html = [
        Html::fixed("\n"),
        Html::element("h2", &[], head),
        Html::fixed("\n"),
    ]
    .into();
    let (first, rest) = cards.split_at(cards.len().min(MOST_OPEN));
    if first.is_empty() {
        inner.push(Html::fixed("<p class=\"none\">nothing here</p>\n"));
    } else {
        inner.push([
            Html::fixed("<ol>\n"),
            first.iter().cloned().collect(),
            Html::fixed("</ol>\n"),
        ]);
    }
    if !rest.is_empty() {
        let list: Html = [Html::fixed("\n"), rest.iter().cloned().collect()].into();
        let start = (first.len() + 1).to_string();
        inner.push([
            Html::fixed("<details>"),
            Html::element("summary", &[], Html::text(&format!("{} more", rest.len()))),
            Html::fixed("\n"),
            Html::element("ol", &[(Attribute::Start, &start)], list),
            Html::fixed("\n</details>\n"),
        ]);
    }
    // The region takes the focus so that the keyboard can scroll it.
    let region = [(Attribute::TabIndex, "0"), (Attribute::AriaLabel, of.name)];
    let cut = [(Attribute::Class, "cut"), region[0], region[1]];
    let attributes: &[(Attribute, &str)] = if of.cut { &cut } else { &region };
    page.push([
        Html::element("section", attributes, inner),
        Html::fixed("\n"),
    ]);
}
