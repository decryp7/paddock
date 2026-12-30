//! The board: every entry as a card in one HTML file, readable on a phone. It is a picture of the moment it was written: it loads nothing
//! and changes nothing, and it is complete without its script.
//!
//! What the board could not find out stands on it with the reason, where it is missing and once more at the end; the head counts it.

use crate::beside::{Beside, Main, MainState, Mask, Repository};
use crate::cards::{Card, Link, LongNote, Place};
use crate::entry::{Entry, Kind, State};
use crate::page::{Attribute, Frame, Html, folded, jump, list};
use crate::roadmap::{Refusal, Roadmap, counts};
use crate::settings::Settings;
use crate::sight::Sight;
use crate::time::{Now, length};
use crate::view::{Filter, how_much, look, why_given_up};
use crate::ways::Stand;
use std::collections::BTreeSet;

/// The first line of every board, by which a file is known to be one.
pub const BOARD_MARK: &str = "<!doctype html><!-- roadmap board -->";

const FRAME: Frame = Frame {
    mark: BOARD_MARK,
    title: "Roadmap board",
    look: include_str!("board.css"),
    script: None,
};

/// Where the page says what it does not know.
const UNKNOWN: &str = "not-known";
/// How many cards [`Board::parts`] names one by one.
const LARGEST: usize = 10;

impl Roadmap {
    /// What only the person of the settings can do or answer now, in the order of work.
    pub fn for_you(&self, settings: &Settings) -> Vec<&Entry> {
        self.open()
            .iter()
            .filter(|e| self.is_for_you(settings, e))
            .collect()
    }

    pub(crate) fn is_for_you(&self, settings: &Settings, e: &Entry) -> bool {
        let stand = self.stand(e);
        let question =
            stand == Stand::Question && e.owner.is_none() && self.waits_for(e).is_empty();
        matches!(e.state, State::Inbox | State::Next)
            && !matches!(stand, Stand::Judge | Stand::WorkDropped)
            && (self.is_yours(settings, e) || question)
    }
}

/// A board that was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Board {
    html: String,
    masked: bool,
    /// What takes the most room in it: its lists and its largest cards, each with its bytes, the largest first.
    pub parts: Vec<(String, usize)>,
}

impl Board {
    /// The file, for the machine it was made on.
    pub fn on_this_machine(&self) -> &str {
        &self.html
    }

    /// The file, to send it somewhere.
    ///
    /// # Errors
    ///
    /// It was made with [`Mask::OnThisMachine`]: a secret in a text would go out with it.
    pub fn to_send(&self) -> Result<&str, Refusal> {
        if self.masked {
            return Ok(&self.html);
        }
        Err(Refusal::new(
            "This board was made for this machine only, without a look for secrets",
            "Make one with `Mask::With` and send that.",
        ))
    }
}

/// The way of every text into the page. Nothing else in this file writes a text that isn't a word of the code.
struct Say<'a> {
    mask: Mask<'a>,
}

impl Say<'_> {
    fn text(&self, text: &str) -> Html {
        match self.mask {
            Mask::OnThisMachine => Html::text(text),
            Mask::With(mask) => Html::text(&mask(text)),
        }
    }

    /// An element with a class of the look around `text`.
    fn with(&self, name: &'static str, look: &str, text: &str) -> Html {
        with(name, look, self.text(text))
    }

    /// That something is not known, and why.
    fn not_known(&self, why: &str) -> Html {
        [
            Html::fixed("<b>not known</b>, because: "),
            self.text(why.trim()),
        ]
        .into()
    }
}

fn with(name: &'static str, look: &str, inner: impl Into<Html>) -> Html {
    Html::element(name, &[(Attribute::Class, look)], inner)
}

/// What every part of the page needs.
struct Page<'a> {
    map: &'a Roadmap,
    settings: &'a Settings,
    now: &'a Now,
    say: Say<'a>,
    /// The entries that have a card here; `--tag` leaves some out.
    shown: BTreeSet<u32>,
    /// What is not known, each with its reason.
    unknown: Vec<String>,
}

/// The board of everything in `map`, with what the caller knows `beside` it.
pub fn board(
    map: &Roadmap,
    settings: &Settings,
    sight: &dyn Sight,
    now: &Now,
    filter: &Filter,
    beside: &Beside<'_>,
) -> Board {
    let seen = look(map, settings, sight, now);
    let cards = map.cards(settings, filter, &beside.long_notes);
    let mut page = Page {
        map,
        settings,
        now,
        say: Say { mask: beside.mask },
        shown: cards.iter().map(|c| c.entry.id).collect(),
        unknown: Vec::new(),
    };
    match &beside.long_notes {
        Err(why) => page.unknown.push(format!("the long notes ({why})")),
        Ok(notes) => {
            let bad = notes
                .iter()
                .filter_map(|(id, n)| Some((id, n.as_ref().err()?)));
            let bad = bad.map(|(id, why)| format!("the long note of {id} ({why})"));
            page.unknown.extend(bad);
        }
    }
    let mut parts: Vec<(String, usize)> = Vec::new();
    let mut lists = Vec::new();
    for place in Place::ALL {
        let of: Vec<&Card<'_>> = cards.iter().filter(|c| c.place == place).collect();
        let drawn: Vec<Html> = of.iter().map(|c| page.card(c)).collect();
        for (card, html) in of.iter().zip(&drawn) {
            parts.push((format!("entry {}", card.entry.id), html.len()));
        }
        lists.push(page.list_of(place, drawn));
    }
    parts.sort_by_key(|(_, size)| std::cmp::Reverse(*size));
    parts.truncate(LARGEST);
    parts.extend(lists.iter().map(|l| (l.name.clone(), l.html.len())));
    parts.sort_by_key(|(_, size)| std::cmp::Reverse(*size));

    let now_lines = page.now_lines(beside);
    page.unknown.extend(seen.unread.iter().cloned());
    let mut said = BTreeSet::new();
    page.unknown.retain(|what| said.insert(what.clone()));

    let mut header = with("ul", "now", now_lines);
    header.push(page.jumps(&lists));
    if let Some(broken) = beside.broken {
        header.push([
            Html::fixed("<p><span class=\"mark bad\">broken file</span> "),
            page.say.text(broken),
            Html::fixed(" The board shows the last committed version.</p>\n"),
        ]);
    }
    header.push(page.facts(sight, filter, beside));
    if !seen.found.is_empty() {
        let lines = seen.found.iter();
        let lines = lines.map(|w| page.say.text(&format!("{}: {}", w.rule, w.text)));
        header.push(folded(some(seen.found.len(), "warning"), list(lines)));
    }
    header.push(page.to_close(&cards));
    let main: Html = lists.into_iter().map(|l| l.html).collect();
    Board {
        html: FRAME.page(&header, &main, &page.not_known_here()),
        masked: matches!(beside.mask, Mask::With(_)),
        parts,
    }
}

/// `1 warning`, `2 warnings`.
fn some(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// A list of the board that was drawn.
struct List {
    /// Its [`Attribute::Id`].
    id: &'static str,
    name: String,
    /// How many are in it, with the limit when it has one.
    count: String,
    html: Html,
}

/// How a list is drawn.
struct Shape {
    id: &'static str,
    /// Its width where there is room for several.
    width: &'static str,
    /// Whether it is open from the start.
    open: bool,
}

impl Shape {
    fn of(place: Place) -> Shape {
        let shape = |id, width, open| Shape { id, width, open };
        match place {
            Place::ForYou => shape("for-you", "", true),
            Place::Building => shape("building", "cut", true),
            Place::Review => shape("review", "cut", true),
            Place::Landing => shape("landing", "cut", true),
            Place::Next => shape("next", "cut half", true),
            Place::Inbox => shape("inbox", "cut half", true),
            Place::Decisions => shape("decisions", "cut whole", false),
            Place::Finished => shape("finished", "cut whole", false),
            Place::Aside => shape("aside", "cut whole", false),
        }
    }
}

impl Page<'_> {
    fn list_of(&self, place: Place, cards: Vec<Html>) -> List {
        let state = |s| self.settings.name(s).to_string();
        let (name, state) = match place {
            Place::ForYou => ("waits for you".to_string(), None),
            Place::Building => (state(State::Building), Some(State::Building)),
            Place::Review => (state(State::Review), Some(State::Review)),
            Place::Landing => (state(State::Landing), None),
            Place::Next => (state(State::Next), None),
            Place::Inbox => (state(State::Inbox), None),
            Place::Decisions => ("decisions".into(), None),
            Place::Finished => ("finished".into(), None),
            Place::Aside => (
                format!("{} and {}", state(State::Parked), state(State::Dropped)),
                None,
            ),
        };
        // A limit counts what holds a place in the whole roadmap, whatever the filter shows.
        let limit =
            state.and_then(|s| Some((self.map.holding(s).len(), self.settings.limits.of(s)?)));
        let (count, over) = match limit {
            Some((used, limit)) => (format!("{used} of {limit}"), used > limit),
            None => (cards.len().to_string(), false),
        };
        self.section(&Shape::of(place), name, count, over, cards)
    }

    fn section(
        &self,
        shape: &Shape,
        name: String,
        count: String,
        over: bool,
        lines: Vec<Html>,
    ) -> List {
        let over = if over {
            Html::fixed("<span class=\"mark bad\">over the limit</span>")
        } else {
            Html::new()
        };
        let title = Html::element(
            "h2",
            &[],
            [
                self.say.with("span", "name", &name),
                Html::fixed(" "),
                self.say.with("span", "count", &count),
                over,
            ],
        );
        let body = if lines.is_empty() {
            Html::fixed("<p class=\"none\">nothing here</p>\n")
        } else {
            // Where a list scrolls in itself, the keyboard has to reach it.
            let lines = [Html::fixed("\n"), lines.into_iter().collect()];
            let list = Html::element("ol", &[(Attribute::TabIndex, "0")], lines);
            [list, Html::fixed("\n")].into()
        };
        let open = if shape.open {
            "<details open>"
        } else {
            "<details>"
        };
        let inner = [
            Html::fixed(open),
            Html::element("summary", &[], title),
            Html::fixed("\n"),
            body,
            Html::fixed("</details>"),
        ];
        let class = [(Attribute::Class, shape.width)];
        let id = [(Attribute::Id, shape.id)];
        let attributes = if shape.width.is_empty() {
            id.to_vec()
        } else {
            [id, class].concat()
        };
        List {
            id: shape.id,
            name,
            count,
            html: [
                Html::element("section", &attributes, inner),
                Html::fixed("\n"),
            ]
            .into(),
        }
    }

    /// What matters most: is main good, what is being done, what comes next.
    fn now_lines(&mut self, beside: &Beside<'_>) -> Html {
        let mut lines: Vec<Html> = Vec::new();
        match &beside.repositories {
            Err(why) => {
                self.unknown.push(format!("whether main is green ({why})"));
                lines.push([Html::fixed("Main is green: "), self.say.not_known(why)].into());
            }
            Ok(all) if all.is_empty() => {
                let why = "no repository was named";
                self.unknown.push(format!("whether main is green ({why})"));
                lines.push([Html::fixed("Main is green: "), self.say.not_known(why)].into());
            }
            Ok(all) => {
                for r in all {
                    if let Err(why) = &r.main {
                        let what = format!("whether main of {} is green ({why})", r.name);
                        self.unknown.push(what);
                    }
                    lines.push(self.repository(r));
                }
            }
        }
        for state in [State::Building, State::Review, State::Landing] {
            let of = self.map.open().iter().filter(|e| e.state == state);
            let of: Vec<&Entry> = of.collect();
            // Building stands there empty too: that nobody works is worth a line.
            if of.is_empty() && state != State::Building {
                continue;
            }
            lines.push(self.now_line(self.settings.name(state), &of, "nothing"));
        }
        let next: Vec<&Entry> = self.map.ready_to_start().take(1).collect();
        let name = self.settings.name(State::Next);
        lines.push(self.now_line(name, &next, "nothing that could begin now"));
        lines
            .into_iter()
            .map(|l| [Html::element("li", &[], l), Html::fixed("\n")].into())
            .collect()
    }

    fn now_line(&self, name: &str, entries: &[&Entry], none: &'static str) -> Html {
        let mut line: Html = [self.say.with("b", "name", name), Html::fixed(": ")].into();
        for (n, e) in entries.iter().enumerate() {
            if n > 0 {
                line.push(Html::fixed("; "));
            }
            line.push(self.to_entry(e.id, &format!("{} {}", e.id, e.title)));
        }
        if entries.is_empty() {
            line.push(Html::fixed(none));
        }
        line
    }

    fn repository(&self, of: &Repository) -> Html {
        let name = [self.say.with("b", "name", &of.name), Html::fixed(" ")].into();
        let Main {
            state,
            says,
            run,
            at,
        } = match &of.main {
            Ok(main) => main,
            Err(why) => return [name, self.say.not_known(why)].into(),
        };
        let (look, word) = match state {
            MainState::Green => ("mark good", "green"),
            MainState::Red => ("mark bad", "red"),
            MainState::Running => ("mark you", "still running"),
        };
        let mut behind = Vec::new();
        if !says.trim().is_empty() {
            behind.push(self.say.text(says));
        }
        if let Some(run) = run {
            behind.push(Html::link(&run.address, self.say.text(&run.name)));
        }
        behind.push(match at {
            Some(at) => self.say.text(&self.now.minute(*at)),
            None => Html::fixed("when is not known"),
        });
        [name, self.say.with("span", look, word), joined(behind)].into()
    }

    /// The lists with their numbers, each a tap away.
    fn jumps(&self, lists: &[List]) -> Html {
        let mut jumps = Html::new();
        for l in lists {
            let to = self.say.text(&format!("{} {}", l.name, l.count));
            jumps.push([jump(l.id, to), Html::fixed(" ")]);
        }
        [with("p", "jump", jumps), Html::fixed("\n")].into()
    }

    /// Of when and of what the page is.
    fn facts(&self, sight: &dyn Sight, filter: &Filter, beside: &Beside<'_>) -> Html {
        let at = self.now.minute(self.now.secs);
        let mut facts = vec![format!(", as of {at} ({})", self.now.zone())];
        let tag = filter.tag.iter();
        facts.extend(tag.map(|t| format!("only entries tagged {t}")));
        facts.extend(sight.facts());
        facts.extend(beside.head.iter().cloned());
        let mut line: Html = [
            Html::fixed("<h1>Roadmap board</h1>"),
            self.say.text(&facts.join("; ")),
        ]
        .into();
        if matches!(beside.mask, Mask::OnThisMachine) {
            line.push(Html::fixed(
                "; not searched for secrets, so this page stays on this machine",
            ));
        }
        let unknown = self.unknown.len();
        if unknown > 0 {
            let what = format!("{} not known here", some(unknown, "thing"));
            let jump = jump(UNKNOWN, self.say.text(&what));
            line.push([Html::fixed("; "), jump]);
        }
        [with("p", "facts", line), Html::fixed("\n")].into()
    }

    /// The entries that only wait for somebody to close them, and those whose work was dropped.
    fn to_close(&self, cards: &[Card<'_>]) -> Html {
        let mut all = Html::new();
        for (stand, head) in [
            (Stand::Judge, "to close: all their work is done"),
            (
                Stand::WorkDropped,
                "to go on with, to drop or to close: work of theirs was dropped",
            ),
        ] {
            let of = cards.iter().filter(|c| c.stand == stand);
            let lines: Vec<Html> = of
                .map(|c| {
                    let (id, title) = (c.entry.id, &c.entry.title);
                    self.to_entry(id, &format!("{id} {title}"))
                })
                .collect();
            if !lines.is_empty() {
                let head = format!("{} {head}", lines.len());
                all.push(folded(head, list(lines)));
            }
        }
        all
    }

    /// `text` as a jump to the card of `id`, when it has one here.
    fn to_entry(&self, id: u32, text: &str) -> Html {
        let text = self.say.text(text);
        if self.shown.contains(&id) {
            jump(&card_id(id), text)
        } else {
            text
        }
    }

    fn not_known_here(&self) -> Html {
        if self.unknown.is_empty() {
            return Html::fixed("Everything that this page asks was answered.");
        }
        let lines = list(self.unknown.iter().map(|what| self.say.text(what)));
        [
            Html::element(
                "h2",
                &[(Attribute::Id, UNKNOWN)],
                Html::fixed("Not known on this page"),
            ),
            lines,
        ]
        .into()
    }

    /// What a card says beside its title.
    fn marks(&self, card: &Card<'_>) -> Html {
        let e = card.entry;
        let mut marks: Vec<(&'static str, String)> = Vec::new();
        let urgent = e.urgent.as_ref();
        marks.extend(urgent.map(|why| ("bad", format!("urgent: {why}"))));
        marks.extend(match (e.kind, card.place) {
            (Kind::Decision, Place::Decisions) | (Kind::Work, _) => None,
            (kind, _) => Some(("plain", kind.word().to_string())),
        });
        // In these lists the state is not the name of the list.
        if matches!(card.place, Place::Decisions | Place::Aside | Place::ForYou) {
            let look = if e.state == State::Dropped {
                "bad"
            } else {
                "plain"
            };
            marks.push((look, self.settings.name(e.state).to_string()));
        }
        // The limit above the list does not count this card; without the word the number looks wrong.
        if self.settings.limits.of(e.state).is_some() && !counts(e) {
            let why = if e.branch.is_empty() {
                "no branch, not counted"
            } else {
                "not counted"
            };
            marks.push(("plain", why.into()));
        }
        if self.map.is_yours(self.settings, e) && e.state.active() {
            marks.push(("you", "waits for you".into()));
        }
        match card.stand {
            Stand::Judge => marks.push(("plain", "all its work is done".into())),
            Stand::WorkDropped => marks.push(("you", why_given_up(self.map, e))),
            _ => {}
        }
        if !card.waits_for.is_empty() && !e.state.finished() {
            let ids: Vec<String> = card.waits_for.iter().map(u32::to_string).collect();
            marks.push(("bad", format!("waits for {}", ids.join(", "))));
        }
        marks.extend(e.ready.then(|| ("good", "ready for review".into())));
        if e.state == State::Landing && e.cleared.is_some() {
            marks.push(("good", "cleared".into()));
        }
        let marks = marks.iter();
        let mut all: Html = marks
            .map(|(look, says)| self.say.with("span", &format!("mark {look}"), says))
            .collect();
        // The script reads the topics here.
        all.push(
            e.tags
                .iter()
                .map(|t| self.say.with("span", "mark topic", t))
                .collect::<Html>(),
        );
        all
    }

    fn card(&self, card: &Card<'_>) -> Html {
        let e = card.entry;
        let mut foot = vec![e.id.to_string()];
        foot.extend(e.hours.map(|h| format!("{h} h")));
        foot.extend(e.owner.clone());
        match card.place {
            Place::Decisions => foot.push(self.now.shown(&e.added)),
            Place::Finished => foot.extend(e.moved.as_ref().map(|m| self.now.shown(m))),
            _ if e.state.active() => {
                foot.push(match e.moved.as_ref().and_then(|m| self.now.since(m)) {
                    Some(age) => format!("for {}", length(age)),
                    None => "since when is not known".into(),
                });
            }
            _ => {}
        }
        let summary = [
            self.say.with("span", "title", &e.title),
            self.marks(card),
            self.say.with("span", "foot", &foot.join(" \u{b7} ")),
        ];
        let inner = [Html::element("summary", &[], summary), self.details(card)];
        [
            Html::element(
                "li",
                &[(Attribute::Id, &card_id(e.id))],
                Html::element("details", &[], inner),
            ),
            Html::fixed("\n"),
        ]
        .into()
    }

    /// What a card shows when it is open. A field that is empty and that a reader may miss says so.
    fn details(&self, card: &Card<'_>) -> Html {
        let e = card.entry;
        let mut all = Html::new();
        let mut field = |name: &'static str, value: Html| {
            all.push([
                Html::element("dt", &[], Html::fixed(name)),
                Html::element("dd", &[], value),
            ]);
        };
        let or = |text: &Option<String>, none: &'static str| match text {
            Some(text) if !text.trim().is_empty() => self.say.text(text),
            _ => Html::fixed(none),
        };
        field("Note", or(&e.note, "none"));
        field(
            "Hours",
            match e.hours {
                Some(h) => self.say.text(&format!("{h} (estimate)")),
                None => Html::fixed("not estimated"),
            },
        );
        field("Source", or(&e.source, "no source"));
        if !card.serves.is_empty() {
            field("Serves", self.links(&card.serves));
        }
        if !card.needs.is_empty() {
            field("Needs", self.links(&card.needs));
        }
        if !card.served_by.is_empty() {
            let lines = card.served_by.iter().map(|w| self.entry_line(w));
            let much = self.say.text(&format!("{}:", how_much(&card.served_by)));
            field("Work for it", [much, lines.collect()].into());
        }
        if !e.branch.is_empty() {
            field("Branch", self.say.text(&e.branch.join(", ")));
        }
        if !e.adr.is_empty() {
            field("Decision records", self.say.text(&e.adr.join(", ")));
        }
        if let Some(c) = &e.cleared {
            let at = self.now.shown(&c.at);
            let says = format!("{} by {}, {at}", c.head, c.review);
            field("Cleared", self.say.text(&says));
        }
        if e.done_when.is_some() {
            field("Done when", or(&e.done_when, ""));
        }
        if e.evidence.is_some() || e.state == State::Done {
            field("Proof", or(&e.evidence, "none is written down"));
        }
        if !e.state.finished() {
            let way = card.stand.way();
            let says = format!("{}; else {}", way.by, card.stand.command(e.id));
            field("Goes on when", self.say.text(&says));
        }
        let mut dates = vec![format!("written down {}", self.now.shown(&e.added))];
        let when = |what: &str, at: &Option<_>| {
            at.as_ref()
                .map(|at| format!("{what} {}", self.now.shown(at)))
        };
        dates.extend(when("begun", &e.started));
        dates.extend(when("moved here", &e.moved));
        dates.extend(when("due", &e.due));
        field("Dates", self.say.text(&dates.join("; ")));
        match card.long {
            LongNote::None => {}
            LongNote::Text(text) => {
                field("Long note", with("div", "long", self.say.text(text.trim())));
            }
            LongNote::NotKnown(why) => field("Long note", self.say.not_known(why)),
        }
        [Html::element("dl", &[], all), Html::fixed("\n")].into()
    }

    fn links(&self, links: &[Link<'_>]) -> Html {
        links
            .iter()
            .map(|link| match link.to {
                Some(e) => self.entry_line(e),
                None => {
                    let line = [
                        self.say.text(&link.id.to_string()),
                        Html::fixed(": <b>not known</b>, there is no such entry"),
                    ];
                    with("span", "line", line)
                }
            })
            .collect()
    }

    /// Another entry in one line: its number, its title and its state.
    fn entry_line(&self, e: &Entry) -> Html {
        let state = self.settings.name(e.state);
        let state = self.say.text(&format!(", {state}"));
        let line = [self.to_entry(e.id, &format!("{} {}", e.id, e.title)), state];
        with("span", "line", line)
    }
}

fn card_id(id: u32) -> String {
    format!("e{id}")
}

/// The pieces with a comma between them.
fn joined(pieces: Vec<Html>) -> Html {
    let mut all = Html::new();
    for (n, piece) in pieces.into_iter().enumerate() {
        all.push(Html::fixed(if n == 0 { "" } else { ", " }));
        all.push(piece);
    }
    all
}
