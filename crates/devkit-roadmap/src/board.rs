//! The board: every entry as a card in one HTML file, readable on a phone. It is a picture of the moment it was written: it loads nothing
//! and changes nothing, and it is complete without its script.
//!
//! What the board could not find out stands on it with the reason, where it is missing and once more at the end; the head counts it.

use crate::beside::{Beside, Main, MainState, Mask, Repository, Shelf};
use crate::cards::{Card, Link, LongNote, Place};
use crate::entry::{Entry, Kind, State};
use crate::links::{Places, To, in_address, pieces};
use crate::page::{Attribute, Frame, Html, Script, folded, jump, list};
use crate::roadmap::{Refusal, Roadmap, counts};
use crate::settings::Settings;
use crate::sight::{Seen, Sight, Text};
use crate::store::{DONE_FILE, NOTES_FOLDER, OPEN_FILE, note_of};
use crate::time::{Now, length};
use crate::view::{Filter, how_much, look, why_given_up};
use crate::watch::Watch;
use crate::ways::Stand;
use std::collections::{BTreeMap, BTreeSet};

/// The first line of every board, by which a file is known to be one.
pub const BOARD_MARK: &str = "<!doctype html><!-- roadmap board -->";

const FRAME: Frame = Frame {
    mark: BOARD_MARK,
    title: "Roadmap board",
    look: include_str!("board.css"),
    script: Some(Script {
        text: include_str!("board.js"),
        sha256: "uVG8u42bfZgl4ChPQxwQPSt6KBsyhbxrpoYUGZPPuZc=",
    }),
};

/// Where the page says what it does not know.
const UNKNOWN: &str = "not-known";
/// How many cards [`Board::parts`] names one by one.
const LARGEST: usize = 10;
/// How many numbers of cards one line names.
const MOST_NAMED: usize = 20;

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
    most: usize,
    /// What takes the most room in it: its lists and its largest cards, each with its bytes, the largest first.
    pub parts: Vec<(String, usize)>,
}

impl Board {
    /// The file, to open it on the machine it was made on. It must not leave it: whoever sends a board asks [`Board::to_send`].
    pub fn only_for_this_machine(&self) -> &str {
        &self.html
    }

    /// The file, to send it somewhere.
    ///
    /// # Errors
    ///
    /// It was made with [`Mask::OnThisMachine`]: a secret in a text would go out with it. Or it is still over [`Beside::most`] with
    /// everything left out that can be.
    pub fn to_send(&self) -> Result<&str, Refusal> {
        if !self.masked {
            return Err(Refusal::new(
                "This board was made for this machine only, without a look for secrets",
                "Make one with `Mask::With` and send that.",
            ));
        }
        if self.html.len() > self.most {
            let parts = self.parts.iter().take(3);
            let parts: Vec<String> = parts.map(|(n, size)| format!("{n} ({size})")).collect();
            return Err(Refusal::new(
                format!(
                    "The board has {} bytes with everything left out that can be, and may have {}",
                    self.html.len(),
                    self.most
                ),
                format!("Its largest parts are {}. Shorten them.", parts.join(", ")),
            ));
        }
        Ok(&self.html)
    }
}

/// The way of every text and every address into the page. Nothing else in this file writes one that isn't a word of the code.
struct Say<'a> {
    mask: Mask<'a>,
}

impl Say<'_> {
    fn masked(&self, text: &str) -> String {
        match self.mask {
            Mask::OnThisMachine => text.into(),
            Mask::With(mask) => mask(text),
        }
    }

    fn text(&self, text: &str) -> Html {
        Html::text(&self.masked(text))
    }

    /// `inner` as a link to `address`. Without one when the mask changes the address: it holds a secret, or it would lead elsewhere.
    fn link(&self, address: &str, inner: Html) -> Html {
        if self.masked(address) == address {
            Html::link(address, inner)
        } else {
            inner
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
    filter: &'a Filter,
    beside: &'a Beside<'a>,
    seen: &'a Watch,
    facts: &'a [String],
    say: Say<'a>,
    /// The entries that have a card here; `--tag` leaves some out.
    shown: &'a BTreeSet<u32>,
    /// What the cards leave out because the page would be too large.
    left: &'a BTreeMap<u32, Left>,
    /// What is not known, each with its reason.
    unknown: Vec<String>,
}

/// What a page leaves out of a card when it would be larger than it may be. The card itself stays: every entry stands on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Left {
    /// Its long note.
    Note,
    /// Everything but what the closed card shows.
    Details,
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
    let facts = sight.facts();
    let cards = map.cards(settings, filter, &beside.long_notes);
    let shown: BTreeSet<u32> = cards.iter().map(|c| c.entry.id).collect();
    let mut left: BTreeMap<u32, Left> = BTreeMap::new();
    loop {
        let page = Page {
            map,
            settings,
            now,
            filter,
            beside,
            seen: &seen,
            facts: &facts,
            say: Say { mask: beside.mask },
            shown: &shown,
            left: &left,
            unknown: Vec::new(),
        };
        let (board, sizes) = page.draw(&cards);
        let over = board.html.len().saturating_sub(beside.most);
        let more = leave_out(over, &cards, &sizes, &left);
        if more.is_empty() {
            return board;
        }
        left.extend(more);
    }
}

/// The bytes that the long note and all the details of a card take.
type Sizes = BTreeMap<u32, (usize, usize)>;

/// What to leave out next so that the page loses `over` bytes: first the long notes, the largest first; then the details of what is
/// finished or dropped, the oldest first; then the other details, the largest first. Nothing when it fits, or when nothing is left.
fn leave_out(
    over: usize,
    cards: &[Card<'_>],
    sizes: &Sizes,
    left: &BTreeMap<u32, Left>,
) -> BTreeMap<u32, Left> {
    let of = |c: &&Card<'_>| sizes.get(&c.entry.id).copied().unwrap_or_default();
    let is_left = |c: &&Card<'_>, what| left.get(&c.entry.id).is_some_and(|l| *l >= what);
    let mut notes: Vec<&Card<'_>> = cards.iter().filter(|c| of(c).0 > 0).collect();
    notes.retain(|c| !is_left(c, Left::Note));
    notes.sort_by_key(|c| std::cmp::Reverse(of(c).0));
    // The lists of what is behind us begin with the newest.
    let old = cards.iter().rev().filter(|c| c.entry.state.finished());
    let mut other: Vec<&Card<'_>> = cards.iter().filter(|c| !c.entry.state.finished()).collect();
    other.sort_by_key(|c| std::cmp::Reverse(of(c).1));
    let details = old.chain(other).filter(|c| !is_left(c, Left::Details));
    let mut saved = 0;
    let mut more = BTreeMap::new();
    let notes = notes
        .into_iter()
        .map(|c| (c.entry.id, Left::Note, of(&c).0));
    let details = details.map(|c| (c.entry.id, Left::Details, of(&c).1));
    let (notes, details): (Vec<_>, Vec<_>) = (notes.collect(), details.collect());
    // A long note is a part of the details: only one of both is counted in one round.
    let steps = if notes.is_empty() { details } else { notes };
    for (id, what, size) in steps {
        if saved >= over {
            break;
        }
        saved += size;
        more.insert(id, what);
    }
    more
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
    fn draw(mut self, cards: &[Card<'_>]) -> (Board, Sizes) {
        self.gaps(cards);
        let mut sizes = Sizes::new();
        let mut parts: Vec<(String, usize)> = Vec::new();
        let mut lists = Vec::new();
        for place in Place::ALL {
            let mut drawn = Vec::new();
            for card in cards.iter().filter(|c| c.place == place) {
                let (html, note, details) = self.card(card);
                parts.push((format!("entry {}", card.entry.id), html.len()));
                sizes.insert(card.entry.id, (note, details));
                drawn.push(html);
            }
            lists.push(self.list_of(place, drawn));
        }
        lists.push(self.texts());
        parts.sort_by_key(|(_, size)| std::cmp::Reverse(*size));
        parts.truncate(LARGEST);
        parts.extend(lists.iter().map(|l| (l.name.clone(), l.html.len())));
        parts.sort_by_key(|(_, size)| std::cmp::Reverse(*size));

        let now_lines = self.now_lines();
        self.unknown.extend(self.seen.unread.iter().cloned());
        let mut said = BTreeSet::new();
        self.unknown.retain(|what| said.insert(what.clone()));

        let mut header = with("ul", "now", now_lines);
        header.push(self.jumps(&lists));
        if let Some(broken) = self.beside.broken {
            header.push([
                Html::fixed("<p><span class=\"mark bad\">broken file</span> "),
                self.say.text(broken),
                Html::fixed(" The board shows the last committed version.</p>\n"),
            ]);
        }
        header.push(self.facts());
        header.push(self.left_out());
        let found = &self.seen.found;
        if !found.is_empty() {
            let lines = found.iter();
            let lines = lines.map(|w| self.say.text(&format!("{}: {}", w.rule, w.text)));
            header.push(folded(some(found.len(), "warning"), list(lines)));
        }
        header.push(self.to_close(cards));
        let main: Html = lists.into_iter().map(|l| l.html).collect();
        let board = Board {
            html: FRAME.page(&header, &main, &self.not_known_here()),
            masked: matches!(self.beside.mask, Mask::With(_)),
            most: self.beside.most,
            parts,
        };
        (board, sizes)
    }

    /// What the entries and the sources leave open, for the end of the page.
    fn gaps(&mut self, cards: &[Card<'_>]) {
        let mut gaps = Vec::new();
        match &self.beside.long_notes {
            Err(why) => gaps.push(format!("the long notes ({why})")),
            Ok(notes) => {
                let bad = notes
                    .iter()
                    .filter_map(|(id, n)| Some((id, n.as_ref().err()?)));
                gaps.extend(bad.map(|(id, why)| format!("the long note of {id} ({why})")));
            }
        }
        for card in cards {
            let e = card.entry;
            for link in card.serves.iter().chain(&card.needs) {
                if link.to.is_none() {
                    let (id, of) = (link.id, e.id);
                    gaps.push(format!("the entry {id} that {of} names (there is none)"));
                }
            }
            if e.state.active() && self.age(e).is_none() {
                let state = self.settings.name(e.state);
                let why = "its `moved` is no moment, or missing";
                gaps.push(format!("since when {} is in {state} ({why})", e.id));
            }
        }
        let links = &self.beside.links;
        for (what, why) in [
            ("runs", links.runs.as_ref().err()),
            ("notes and plans", links.roadmap.as_ref().err()),
            ("files of the project", links.project.as_ref().err()),
        ] {
            let why = why.map(|why| format!("where {what} can be opened ({why})"));
            gaps.extend(why);
        }
        self.unknown.extend(gaps);
    }

    /// For how long an entry is where it is.
    fn age(&self, e: &Entry) -> Option<i64> {
        e.moved.as_ref().and_then(|m| self.now.since(m))
    }

    /// What the page left out to stay as small as it may be, in one line.
    fn left_out(&self) -> Html {
        let of = |what| self.left.iter().filter(move |(_, l)| **l == what);
        let mut lines = Vec::new();
        for (what, name) in [(Left::Note, "long note"), (Left::Details, "card")] {
            let ids: Vec<u32> = of(what).map(|(id, _)| *id).collect();
            if ids.is_empty() {
                continue;
            }
            let mut line: Html = self.say.text(&format!("{} of ", some(ids.len(), name)));
            for (n, id) in ids.iter().take(MOST_NAMED).enumerate() {
                line.push(Html::fixed(if n == 0 { "" } else { ", " }));
                line.push(self.to_entry(*id, &id.to_string()));
            }
            if let Some(more) = ids.len().checked_sub(MOST_NAMED).filter(|n| *n > 0) {
                line.push(self.say.text(&format!(" and {more} more")));
            }
            lines.push(line);
        }
        if lines.is_empty() {
            return Html::new();
        }
        let head = format!(
            "Left out here, because this page may have {} KB",
            self.beside.most / 1000
        );
        [
            Html::fixed("<div class=\"facts\"><span class=\"mark bad\">not whole</span> "),
            self.say.text(&head),
            Html::fixed(", each with a link to its file:"),
            list(lines),
            Html::fixed("</div>\n"),
        ]
        .into()
    }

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
    fn now_lines(&mut self) -> Html {
        let mut lines: Vec<Html> = Vec::new();
        match &self.beside.repositories {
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
                    let what = match &r.main {
                        Err(why) => format!("whether main of {} is green ({why})", r.name),
                        Ok(Main { at: None, .. }) => {
                            format!("when main of {} was tested (no time was given)", r.name)
                        }
                        Ok(_) => String::new(),
                    };
                    self.unknown.extend((!what.is_empty()).then_some(what));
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
            behind.push(self.say.link(&run.address, self.say.text(&run.name)));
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
    fn facts(&self) -> Html {
        let at = self.now.minute(self.now.secs);
        let mut facts = vec![format!(", as of {at} ({})", self.now.zone())];
        let tag = self.filter.tag.iter();
        facts.extend(tag.map(|t| format!("only entries tagged {t}")));
        facts.extend(self.facts.iter().cloned());
        facts.extend(self.beside.head.iter().cloned());
        let mut line: Html = [
            Html::fixed("<h1>Roadmap board</h1>"),
            self.say.text(&facts.join("; ")),
        ]
        .into();
        if matches!(self.beside.mask, Mask::OnThisMachine) {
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
        [with("div", "facts", line), Html::fixed("\n")].into()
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

    /// A longer text: what it names and what is there becomes a link. The mask comes first, so a link never shows what it took out.
    fn prose(&self, text: &str) -> Html {
        let text = self.say.masked(text);
        let places = Places {
            links: &self.beside.links,
            settings: self.settings,
            entries: self.shown,
        };
        let pieces = pieces(&text, &places).into_iter();
        pieces
            .map(|(word, to)| {
                let inner = Html::text(word);
                match to {
                    To::Nothing => inner,
                    To::Entry(id) => jump(&card_id(id), inner),
                    To::Run => match &self.beside.links.runs {
                        Ok(runs) => self.say.link(&format!("{runs}{word}"), inner),
                        // conformance: dropped-error — the reason stands once at the end of the page
                        Err(_) => inner,
                    },
                    To::RoadmapFile(path) => self.to_file(&self.beside.links.roadmap, &path, inner),
                    To::ProjectFile(path) => self.to_file(&self.beside.links.project, &path, inner),
                }
            })
            .collect()
    }

    /// `inner` as a link to the file `path`, when the server has it.
    fn to_file(&self, shelf: &Seen<Shelf>, path: &str, inner: Html) -> Html {
        match shelf {
            Ok(shelf) if shelf.there.contains(path) => {
                // The mask looks at the path as it is read too: written as bytes, a secret in it looks different.
                let to = format!("{}{}", shelf.address, in_address(path));
                if self.say.masked(path) == path {
                    self.say.link(&to, inner)
                } else {
                    inner
                }
            }
            _ => inner,
        }
    }

    /// The plans, notes and records beside the entries, each by its title. A long note of an entry is on its card.
    fn texts(&mut self) -> List {
        let (beside, records) = (&self.beside.texts, &self.seen.records.0);
        let mut lines = Vec::new();
        let mut count = None;
        match beside {
            Err(why) => {
                self.unknown.push(format!("the notes and plans ({why})"));
                let line = Html::element("p", &[], self.say.not_known(why));
                lines.push(Html::element("li", &[], line));
                count = Some(format!("{}, the rest not known", records.len()));
            }
            Ok((texts, unread)) => {
                let unread = unread.iter().map(|why| format!("a note or plan: {why}"));
                self.unknown.extend(unread);
                let on_a_card = |t: &Text| {
                    let inside = t.file.strip_prefix(NOTES_FOLDER);
                    let id = inside.and_then(|n| note_of(n.strip_prefix('/')?));
                    id.is_some_and(|id| self.shown.contains(&id))
                };
                let texts = texts.iter().filter(|t| !on_a_card(t));
                lines.extend(texts.map(|t| self.beside_line(&self.beside.links.roadmap, t)));
            }
        }
        lines.extend(
            records
                .iter()
                .map(|t| self.beside_line(&self.beside.links.project, t)),
        );
        let count = count.unwrap_or_else(|| lines.len().to_string());
        let shape = Shape {
            id: "texts",
            width: "whole",
            open: false,
        };
        self.section(&shape, "plans and records".into(), count, false, lines)
    }

    fn beside_line(&self, shelf: &Seen<Shelf>, text: &Text) -> Html {
        let title = self.to_file(shelf, &text.file, self.say.text(title_of(text)));
        let mut foot = text.file.clone();
        if shelf.as_ref().is_ok_and(|s| !s.there.contains(&text.file)) {
            foot.push_str(" \u{b7} not on the server");
        }
        let line = [title, self.say.with("span", "foot", &foot)];
        let line = Html::element("li", &[], Html::element("p", &[], line));
        [line, Html::fixed("\n")].into()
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
            return Html::fixed("Every source that this page reads was answered.");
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

    /// The card, and how many bytes its long note and all its details take.
    fn card(&self, card: &Card<'_>) -> (Html, usize, usize) {
        let e = card.entry;
        let mut foot = vec![e.id.to_string()];
        foot.extend(e.hours.map(|h| format!("{h} h")));
        foot.extend(e.owner.clone());
        match card.place {
            Place::Decisions => foot.push(self.now.shown(&e.added)),
            Place::Finished => foot.extend(e.moved.as_ref().map(|m| self.now.shown(m))),
            _ if e.state.active() => {
                foot.push(match self.age(e) {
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
        let (details, note) = if self.left.get(&e.id) == Some(&Left::Details) {
            (self.details_left(e), 0)
        } else {
            self.details(card)
        };
        let size = details.len();
        let inner = [Html::element("summary", &[], summary), details];
        let card = [
            Html::element(
                "li",
                &[(Attribute::Id, &card_id(e.id))],
                Html::element("details", &[], inner),
            ),
            Html::fixed("\n"),
        ];
        (card.into(), note, size)
    }

    /// The place of what the page left out of a card.
    fn details_left(&self, e: &Entry) -> Html {
        let file = if e.state.finished() {
            DONE_FILE
        } else {
            OPEN_FILE
        };
        let line = [
            Html::fixed("The page would be too large with it. It stands in "),
            self.to_file(&self.beside.links.roadmap, file, self.say.text(file)),
            self.say.text(&format!(" under `id = {}`.", e.id)),
        ];
        [Html::element("p", &[], line), Html::fixed("\n")].into()
    }

    /// A long note that is not on the page: where it is, and whether the server has it.
    fn note_left(&self, id: u32) -> Html {
        let file = format!("{NOTES_FOLDER}/{id}.md");
        let shelf = &self.beside.links.roadmap;
        let mut line = self.to_file(shelf, &file, self.say.text(&file));
        if shelf.as_ref().is_ok_and(|s| !s.there.contains(&file)) {
            line.push(Html::fixed(", not on the server"));
        }
        line
    }

    /// What a card shows when it is open, and how many bytes of it are its long note. A field that is empty and that a reader may miss says so.
    fn details(&self, card: &Card<'_>) -> (Html, usize) {
        let e = card.entry;
        let mut all = Html::new();
        let mut field = |name: &'static str, value: Html| {
            all.push([
                Html::element("dt", &[], Html::fixed(name)),
                Html::element("dd", &[], value),
            ]);
        };
        let or = |text: &Option<String>, none: &'static str| match text {
            Some(text) if !text.trim().is_empty() => self.prose(text),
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
            field("Decision records", self.prose(&e.adr.join(", ")));
        }
        if let Some(c) = &e.cleared {
            let at = self.now.shown(&c.at);
            let says = format!("{} by {}, {at}", c.head, c.review);
            field("Cleared", self.prose(&says));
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
        let mut note = 0;
        match card.long {
            LongNote::None => {}
            // What is behind us is read rarely, and its notes would be most of the page.
            LongNote::Text(_) if e.state.finished() || self.left.contains_key(&e.id) => {
                field("Long note", self.note_left(e.id));
            }
            LongNote::Text(text) => {
                let text = with("div", "long", self.prose(text.trim()));
                note = text.len();
                field("Long note", text);
            }
            LongNote::NotKnown(why) => field("Long note", self.say.not_known(why)),
        }
        (
            [Html::element("dl", &[], all), Html::fixed("\n")].into(),
            note,
        )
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

/// The first heading of a text, or its name when it has none.
fn title_of(text: &Text) -> &str {
    let mut heads = text.text.lines().filter_map(|l| l.strip_prefix('#'));
    let head = heads.find_map(|l| Some(l.trim_start_matches('#').trim()).filter(|l| !l.is_empty()));
    head.unwrap_or(&text.file)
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
