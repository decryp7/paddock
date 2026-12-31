//! The sockets as the kit's table shows them.

use super::facts::{owner_name, reach, state, Id, Socket};
use super::model::{By, Group, Key, Look, Model, Names, Rate, Row, Tab};
use super::view::Network;
use crate::data;
use crate::pages::lines::{fixed, middle};
use crate::pages::parts::{badge, row, text, Tone};
use crate::pages::words::{self, Short};
use dyno_core::network::{ConnectionRow, Owner, SocketState};
use gpui::menu::Entry;
use gpui::number::Region;
use gpui::table::{Branch, Column, Rows, Width};
use gpui::theme::Theme;
use gpui::tip::tip;
use gpui::{
    div, px, AnyElement, App, ClipboardItem, Context, FontWeight, Global, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, WeakEntity, Window,
};
use std::rc::Rc;

/// A longer address is cut in the middle, because both of its ends tell something.
pub(super) const ADDRESS: usize = 26;

/// How the person looks at the page, for as long as the program runs.
#[derive(Default)]
pub(super) struct Kept(pub Look);

impl Global for Kept {}

/// What the columns depend on. The kit's table has its columns for good, so another shape is another table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Shape {
    tab: Tab,
    /// The program has a column when no group says it.
    program: bool,
    names: bool,
    narrowed: bool,
    loopback: bool,
}

impl Shape {
    pub fn of(look: &Look) -> Self {
        Self {
            tab: look.tab,
            program: look.by != By::Program,
            names: look.names && look.tab == Tab::Connections,
            narrowed: look.is_narrowed(),
            loopback: look.loopback,
        }
    }

    pub fn columns(self) -> Vec<Column> {
        let wide = |id, title, share, least| Column::new(id, title).width(Width::Share { share, least });
        let mut columns = Vec::new();
        if self.tab == Tab::Connections {
            columns.extend(self.program.then(|| wide("program", "Program", 1.2, 100.0).always()));
            columns.push(wide("remote", "Remote", 1.6, 200.0).always());
            columns.extend(self.names.then(|| wide("host", "Host name", 1.6, 110.0).always()));
            columns.push(wide("service", "Service", 1.0, 90.0).from_width(520.0));
            columns.push(fixed("protocol", "Protocol", 88.0).from_width(640.0));
            columns.push(fixed("state", "State", 104.0));
        } else {
            columns.extend(self.program.then(|| wide("program", "Program", 1.4, 110.0).always()));
            columns.push(wide("service", "Service", 1.0, 100.0).always());
            columns.push(wide("address", "Address", 1.6, 220.0).always());
            columns.push(fixed("protocol", "Protocol", 88.0).from_width(520.0));
        }
        columns.push(fixed("since", "Since", 120.0).from_width(720.0));
        columns
    }

    /// What stands there without a row. Nothing found is not nothing there.
    pub fn empty(self) -> &'static str {
        match (self.tab, self.narrowed, self.loopback) {
            (Tab::Connections, true, _) => "No connection matches these filters.",
            (Tab::Connections, false, true) => "Dyno sees no connection.",
            (Tab::Connections, false, false) => "Dyno sees no connection to another computer. Loopback is hidden.",
            (Tab::Listening, true, _) => "No listening port matches these filters.",
            (Tab::Listening, false, true) => "Dyno sees no program that listens.",
            (Tab::Listening, false, false) => "Dyno sees no program that others can reach. Loopback is hidden.",
        }
    }
}

pub(super) struct List {
    pub model: Model,
    pub names: Names,
    page: WeakEntity<Network>,
}

impl List {
    pub fn new(look: Look, page: WeakEntity<Network>) -> Self {
        Self {
            model: Model::new(look),
            names: Names::default(),
            page,
        }
    }

    /// Everything in it, for a table with other columns.
    pub fn moves(&mut self) -> Self {
        Self {
            model: std::mem::take(&mut self.model),
            names: std::mem::take(&mut self.names),
            page: self.page.clone(),
        }
    }

    fn at(&self, place: u64) -> Option<&Row> {
        self.model.rows().get(usize::try_from(place).ok()?)
    }

    fn short(&self, socket: &Socket, column: &str) -> Short {
        let says = |words: String| Short::Says(words.into());
        match (column, socket) {
            ("program", _) => says(owner_name(socket.owner()).into()),
            ("remote" | "address", _) => says(socket.address()),
            ("host", Socket::To(c)) => self.names.of(c).short(),
            ("service", _) => says(socket.service()),
            ("protocol", _) => says(socket.proto()),
            ("state", Socket::To(c)) => says(state(c.state).into()),
            ("since", _) => socket.since(self.model.at),
            _ => Short::Nothing,
        }
    }
}

/// "3 connections, 2 hosts", "2 ports, 1 exposed".
fn about(group: &Group, look: &Look, region: &Region) -> String {
    let mut parts = if look.tab == Tab::Connections {
        vec![words::count(group.count as u64, "connection", "connections", region)]
    } else {
        vec![words::count(group.count as u64, "port", "ports", region)]
    };
    if look.tab == Tab::Connections && look.by == By::Program {
        parts.push(words::count(group.hosts as u64, "host", "hosts", region));
    }
    if group.exposed > 0 {
        parts.push(format!("{}\u{a0}exposed", region.number(group.exposed as f64, 0)));
    }
    parts.join(", ")
}

/// What a group moves, and what stands under the pointer.
fn moves(rate: &Result<Rate, String>, region: &Region) -> (String, String) {
    match rate {
        Ok(rate) => {
            let (down, up) = (words::rate(rate.down, region), words::rate(rate.up, region));
            let of = match rate.processes {
                1 => String::new(),
                n => format!(" It is the sum of {n} processes."),
            };
            let tip = format!("Receives {down} and sends {up}, on average over the last few seconds.{of}");
            (format!("↓ {down}  ↑ {up}"), tip)
        }
        Err(why) => ("Traffic not listed".into(), why.clone()),
    }
}

impl Rows for List {
    type Key = Key;
    const MENU: bool = true;

    fn count(&self) -> u64 {
        self.model.rows().len() as u64
    }

    fn key(&self, place: u64) -> Option<Key> {
        self.at(place).map(Row::key)
    }

    fn place(&self, key: &Key) -> Option<u64> {
        self.model.place(key).map(|p| p as u64)
    }

    fn text(&self, place: u64, column: &'static str, cx: &App) -> SharedString {
        match self.at(place) {
            Some(Row::Socket(_, socket)) => match (&**socket, column) {
                (Socket::To(c), "remote") => remote_words(c).into(),
                (Socket::At(l), "address") => format!("{}, {}", socket.address(), reach(l.exposure).0).into(),
                _ => self.short(socket, column).text(),
            },
            Some(Row::Group(group)) => format!("{}, {}", group.of.title(), about(group, self.model.look(), Region::get(cx))).into(),
            None => SharedString::default(),
        }
    }

    fn cell(&self, place: u64, column: &'static str, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
        match self.at(place)? {
            Row::Group(group) => Some(heading(group, self.model.look(), cx)),
            Row::Socket(_, socket) => match (&**socket, column) {
                (Socket::To(c), "remote") => Some(remote(c, cx)),
                (Socket::To(c), "state") if c.state == SocketState::CloseWait => {
                    let why = "The other end has closed the connection, and this program has not yet.";
                    Some(explained("state", badge(state(c.state), Tone::Warning, cx), why))
                }
                (Socket::At(l), "address") => {
                    let (word, means) = reach(l.exposure);
                    let tone = if socket.is_odd() { Tone::Warning } else { Tone::Info };
                    let address = div().min_w(px(0.0)).truncate().child(socket.address());
                    let cell = row(Theme::get(cx).space.s2).min_w(px(0.0)).child(address);
                    Some(cell.child(explained("reach", badge(word, tone, cx), means)).into_any_element())
                }
                _ => self.short(socket, column).cell(cx),
            },
        }
    }

    fn branch(&self, place: u64) -> Option<Branch> {
        match self.at(place)? {
            Row::Group(group) => Some(Branch {
                level: 0,
                open: Some(group.open),
                heading: true,
            }),
            Row::Socket(..) if self.model.look().by == By::Nothing => None,
            Row::Socket(..) => Some(Branch {
                level: 1,
                open: None,
                heading: false,
            }),
        }
    }

    fn toggle(&mut self, place: u64, cx: &mut App) {
        if let Some(Row::Group(group)) = self.at(place) {
            let of = group.of.clone();
            self.model.toggle(&of);
            // It is stored after the table is done with this.
            let page = self.page.clone();
            cx.defer(move |cx| gpui::if_there(page.update(cx, |page, cx| page.folded(cx))));
        }
    }

    fn menu(&self, key: &Key, cx: &App) -> Vec<Entry> {
        let Key::Socket(id) = key else { return Vec::new() };
        self.model.socket(id).map_or_else(Vec::new, |socket| self.entries(id, &socket, cx))
    }
}

impl List {
    /// Each entry holds its own socket, so that it is about this one, also when the list has moved on meanwhile.
    fn entries(&self, id: &Id, socket: &Rc<Socket>, cx: &App) -> Vec<Entry> {
        type Does = fn(&mut Network, &Socket, &mut Window, &mut Context<Network>);
        let of = |label: &'static str, does: Does| {
            let (page, socket) = (self.page.clone(), socket.clone());
            // A page that was left has no rows any more.
            Entry::new(label, move |window, cx| {
                gpui::if_there(page.update(cx, |page, cx| does(page, &socket, window, cx)))
            })
        };
        let copy = |label: &'static str, words: String| {
            Entry::new(label, move |_, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(words.clone()));
            })
        };
        let away = data::standing(cx).away().is_some();
        let details = {
            let (page, id) = (self.page.clone(), id.clone());
            Entry::new("Details", move |_, cx| {
                gpui::if_there(page.update(cx, |page, cx| page.show(&id, cx)))
            })
        };
        let mut all = vec![details];
        if let Socket::To(c) = &**socket {
            all.push(of("Look up address in the browser", |page, socket, _, cx| page.look_up(socket, cx)).off(!c.lookup_ok || away));
            all.push(of("Ask for the host name", |page, socket, _, cx| page.resolve(socket, cx)).off(!c.lookup_ok || away));
            all.push(of("Search for this address", |page, socket, window, cx| {
                page.search_for(socket, window, cx)
            }));
            all.push(copy("Copy address", c.remote.clone()));
        }
        all.push(copy("Copy as text", socket.line()));
        if let Owner::Process { name, path, .. } = socket.owner() {
            all.push(of("Show process", |_, socket, _, cx| Network::show_process(socket, cx)));
            let name = SharedString::from(name.clone());
            let about = name.clone();
            all.push(Entry::new("Search the web...", move |window, cx| {
                crate::dialogs::search_the_web(about.clone(), window, cx)
            }));
            all.extend(path.clone().map(|path| {
                Entry::new("Search file hash on VirusTotal...", move |window, cx| {
                    crate::dialogs::search_the_hash_of(name.clone(), path.clone(), window, cx)
                })
            }));
        }
        all
    }
}

/// Something with words under the pointer.
fn explained(id: &'static str, what: impl IntoElement, why: impl Into<SharedString>) -> AnyElement {
    div().id(id).flex_none().tooltip(tip(why)).child(what).into_any_element()
}

/// The address as it is copied and searched, with all that its signs say.
pub(super) fn remote_words(c: &ConnectionRow) -> String {
    let mut words = super::facts::endpoint(&c.remote, c.remote_port);
    if let Some(code) = &c.country {
        words += &format!(", registered in {code}");
    }
    if !c.flagged_by.is_empty() {
        words += &format!(", flagged by {}", words::list(&c.flagged_by));
    }
    words
}

/// The address, where it is registered, and that a list of the person has it. The name of a list is text like any other.
fn remote(c: &ConnectionRow, cx: &App) -> AnyElement {
    let address = super::facts::endpoint(&middle(&c.remote, ADDRESS), c.remote_port);
    let whole = super::facts::endpoint(&c.remote, c.remote_port);
    let code = c.country.as_ref().map(|code| {
        let place = badge(code.clone(), Tone::Info, cx);
        explained("country", place, format!("Registered in {code}"))
    });
    let flag = (!c.flagged_by.is_empty()).then(|| {
        let lists = format!("Flagged by {}", words::list(&c.flagged_by));
        explained("flagged", badge("Flagged", Tone::Warning, cx), lists)
    });
    row(Theme::get(cx).space.s2)
        .min_w(px(0.0))
        .child(div().id("address").min_w(px(0.0)).truncate().tooltip(tip(whole)).child(address))
        .children(code)
        .children(flag)
        .into_any_element()
}

fn heading(group: &Group, look: &Look, cx: &App) -> AnyElement {
    let t = Theme::get(cx);
    let region = Region::get(cx);
    let quiet = |words: String| text(t.text.label).flex_none().text_color(t.colors.text_muted).child(words);
    let said = SharedString::from(format!("{}: {}", group.of.title(), about(group, look, region)));
    let title = SharedString::from(group.of.title().to_owned());
    let name = div()
        .id("group")
        .min_w(px(0.0))
        .truncate()
        .font_weight(FontWeight::SEMIBOLD)
        .tooltip(tip(title.clone()));
    let rate = group
        .rate
        .as_ref()
        .filter(|_| look.tab == Tab::Connections)
        .map(|rate| moves(rate, region));
    let rate = rate.map(|(words, why)| {
        let named = format!("{}: {words}", group.of.title());
        let words = quiet(words).debug_selector(move || named.clone());
        explained("traffic", words, why)
    });
    row(t.space.s2)
        .debug_selector(move || said.to_string())
        .w_full()
        .min_w(px(0.0))
        .child(name.child(title))
        .child(quiet(about(group, look, region)))
        .child(div().flex_1())
        .children(rate)
        .into_any_element()
}
