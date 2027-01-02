use super::details::details;
use super::facts::{Id, Socket};
use super::list::{Kept, List, Shape};
use super::model::{self, By, Key, Look, Tab};
use crate::data::{self, Asked, Counts, From, How, Question};
use crate::pages::lines::{answered, hears};
use crate::pages::parts::{column, heading, note, row, said, Tone};
use crate::pages::source::source;
use crate::pages::trouble;
use crate::pages::{self, words, Go};
use dyno_core::network::{Exposure, NetworkQuery, NetworkSnapshot, Owner, Proto, MAX_SEARCH};
use dyno_core::network_traffic::OthersTraffic;
use dyno_core::protocol::{Reply, Request};
use dyno_core::read_via::ReadVia;
use gpui::button::{Button, IconButton, Kind};
use gpui::component::input::InputState;
use gpui::component::IconName;
use gpui::field::Field;
use gpui::number::Region;
use gpui::table::{Event, Table};
use gpui::theme::Theme;
use gpui::tip::tip;
use gpui::toggle::Checkbox;
use gpui::{
    div, px, AnyElement, App, AppContext, Context, Div, Entity, Focusable, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window,
};
use paddock_desktop::layout;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

const ID: &str = "network";
/// Where the folded groups are stored.
const FOLDED: &str = "network";
/// The sockets are asked for again so often while the page is open. The agent looks at the system at most every 1.5 seconds.
pub(super) const OFTEN: Duration = Duration::from_secs(2);
/// The agent is asked when the person has paused for so long while typing.
pub(super) const PAUSE: Duration = Duration::from_millis(200);
/// From this width of the window on the details stand beside the list, below that under it.
const BESIDE: f32 = 1_100.0;
const DETAILS: f32 = 360.0;

const FINDS: &str = "Finds a port, an address or a program.";

const NAMES_TELL: &str =
    "Dyno asks your name server for the name of each address, so the name server learns them. This is off at every start.";

/// Shows the connections to this country.
pub fn show_country(code: &str, cx: &mut App) {
    let look = &mut cx.default_global::<Kept>().0;
    look.opens(Tab::Connections);
    look.country = Some(code.to_owned());
    pages::go(ID, cx);
}

/// Which sockets does this computer have?
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Sockets(pub NetworkQuery);

impl Question for Sockets {
    type Answer = NetworkSnapshot;
    const COUNTS: Counts = Counts::each(OFTEN);

    fn how(&self) -> How<NetworkSnapshot> {
        let query = self.0.clone();
        How::Ask(Request::Network { query }, |reply| match reply {
            Reply::Network(read) => Some(*read),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "other filters".into()
    }

    fn from(_: &NetworkSnapshot) -> From {
        From::Asked
    }
}

/// The socket in the panel.
struct Shown {
    id: Id,
    socket: Rc<Socket>,
}

/// The connections and the listening ports.
pub struct Network {
    read: Entity<Asked<Sockets>>,
    table: Entity<Table<List>>,
    shape: Shape,
    search: Entity<InputState>,
    shown: Option<Shown>,
    /// What went wrong with something that the person asked for, or what they should know.
    says: Option<(Tone, SharedString)>,
    /// The person has read the note about owners that nobody knows, for this visit.
    owners_read: bool,
    /// Until the person pauses.
    types: Option<Task<()>>,
    _table: Subscription,
    _hears: Vec<Subscription>,
    _often: Task<()>,
}

impl Network {
    /// It asks for the sockets as long as it is there.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        if cx.try_global::<Kept>().is_none() {
            let mut look = Look::default();
            look.takes(&layout::remembered(FOLDED, cx).unwrap_or_default());
            cx.set_global(Kept(look));
        }
        let look = cx.global::<Kept>().0.clone();
        let read = Asked::<Sockets>::kept(cx);
        let typed = look.search.clone();
        let search = cx.new(|cx| {
            let input = InputState::new(window, cx).placeholder("Search");
            input.default_value(typed)
        });
        let link = data::link(cx).clone();
        let mut _hears = vec![
            cx.subscribe_in(&link, window, |page, _, Go(place), window, cx| {
                if place.id == ID {
                    page.looks_as_kept(window, cx);
                }
            }),
            // Also when the program itself changes it, which is no event of the field.
            cx.observe(&search, |page, _, cx| page.typed(cx)),
        ];
        _hears.extend(hears(&read, Self::sees, cx));
        let shape = Shape::of(&look);
        let table = Self::table(List::new(look, cx.weak_entity()), shape, cx);
        let mut page = Self {
            _table: cx.subscribe(&table, Self::chose),
            table,
            shape,
            read,
            search,
            shown: None,
            says: None,
            owners_read: false,
            types: None,
            _hears,
            _often: cx.spawn(async move |page, cx| loop {
                cx.background_executor().timer(OFTEN).await;
                // It fails when the page was left.
                if page.update(cx, |page, cx| page.read.update(cx, Asked::again_quietly)).is_err() {
                    return;
                }
            }),
        };
        // What was read last is there until the new answer, when it answers the same question.
        page.sees(cx);
        page.asks(cx);
        page
    }

    fn table(list: List, shape: Shape, cx: &mut Context<Self>) -> Entity<Table<List>> {
        cx.new(|cx| Table::new(list, shape.columns(), cx).empty(shape.empty()))
    }

    fn look<'a>(&self, cx: &'a App) -> &'a Look {
        self.table.read(cx).rows().model.look()
    }

    /// Asks for what the look wants, when that isn't asked already.
    fn asks(&self, cx: &mut Context<Self>) {
        let wanted = Sockets(self.look(cx).query());
        self.read.update(cx, |read, cx| {
            if read.chosen() == Some(&wanted) {
                read.again_quietly(cx);
            } else {
                read.ask(wanted, cx);
            }
        });
    }

    /// The person wants to look at it in another way.
    fn looks(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Look)) {
        let before = self.look(cx).query();
        self.table
            .update(cx, |table, cx| table.change(cx, |rows| rows.model.change(change)));
        let look = self.look(cx).clone();
        let (query, shape) = (look.query(), Shape::of(&look));
        cx.set_global(Kept(look));
        if shape != self.shape {
            self.shape = shape;
            let chosen = self.table.read(cx).selected().cloned();
            let rows = self.table.update(cx, |table, cx| table.change(cx, List::moves));
            self.table = Self::table(rows, shape, cx);
            self.table.update(cx, |table, cx| table.select(chosen, cx));
            self._table = cx.subscribe(&self.table, Self::chose);
        }
        if query != before {
            self.asks(cx);
        }
        self.names(cx);
        cx.notify();
    }

    /// Another page has said how this one is to look.
    fn looks_as_kept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = cx.global::<Kept>().0.clone();
        let search = wanted.search.clone();
        if wanted != *self.look(cx) {
            self.shown = None;
            self.looks(cx, |look| *look = wanted);
            self.search.update(cx, |s, cx| s.set_value(search, window, cx));
        }
    }

    fn typed(&mut self, cx: &mut Context<Self>) {
        let words = |page: &Self, cx: &App| page.search.read(cx).value().chars().take(MAX_SEARCH).collect::<String>();
        if words(self, cx) == self.look(cx).search {
            self.types = None;
            return;
        }
        self.types = Some(cx.spawn(async move |page, cx| {
            cx.background_executor().timer(PAUSE).await;
            // It fails when the page was left.
            gpui::if_there(page.update(cx, |page, cx| {
                let search = words(page, cx);
                page.looks(cx, |look| look.search = search);
            }));
        }));
    }

    /// A group was folded or opened: that is stored.
    pub(super) fn folded(&mut self, cx: &mut Context<Self>) {
        let look = self.look(cx).clone();
        layout::remember(FOLDED, look.stores(), cx);
        cx.set_global(Kept(look));
        cx.notify();
    }

    fn folds(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut model::Model)) {
        self.table.update(cx, |table, cx| table.change(cx, |rows| change(&mut rows.model)));
        self.folded(cx);
    }

    /// An answer came. The chosen socket stays the chosen one, wherever it stands now.
    fn sees(&mut self, cx: &mut Context<Self>) {
        let Some(read) = answered(&self.read, cx).cloned() else {
            return cx.notify();
        };
        self.table.update(cx, |table, cx| table.change(cx, |rows| rows.model.came(&read)));
        if let Some(shown) = &mut self.shown {
            match self.table.read(cx).rows().model.follow(&mut shown.id) {
                Some(socket) => shown.socket = socket,
                None => {
                    self.says = Some((Tone::Info, format!("{} is no longer in the list.", shown.socket.title()).into()));
                    self.shown = None;
                }
            }
        }
        self.names(cx);
        cx.notify();
    }

    /// Asks for the next names, when the person wants them.
    fn names(&self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let next = self
            .table
            .update(cx, |table, cx| table.change(cx, |rows| rows.names.next(&rows.model, now)));
        self.asks_names(next, cx);
    }

    fn asks_names(&self, addresses: Vec<String>, cx: &mut Context<Self>) {
        if addresses.is_empty() {
            return;
        }
        let request = Request::ResolveHosts {
            addresses: addresses.clone(),
        };
        let names = |reply| match reply {
            Reply::HostNames(names) => Some(names),
            _ => None,
        };
        let answer = data::act(request, names, cx);
        cx.spawn(async move |page, cx| {
            let answer = answer.await;
            // at once: a name belongs to its address and not to a moment
            let answer = answer.into_result().map_err(|e| trouble::said(&e));
            // It fails when the page was left.
            gpui::if_there(page.update(cx, |page, cx| {
                let now = cx.background_executor().now();
                page.table
                    .update(cx, |table, cx| table.change(cx, |rows| rows.names.came(addresses, answer, now)));
                page.names(cx);
                cx.notify();
            }));
        })
        .detach();
    }

    fn chose(&mut self, _: Entity<Table<List>>, event: &Event<Key>, cx: &mut Context<Self>) {
        match event {
            Event::Selected(Key::Socket(id)) | Event::Opened(Key::Socket(id)) => self.show(id, cx),
            Event::Selected(Key::Group(_)) => {
                self.shown = None;
                cx.notify();
            }
            Event::Opened(Key::Group(of)) => self.folds(cx, |model| model.toggle(of)),
            Event::Chosen | Event::Sorted(_) | Event::Columns | Event::Remove(_) | Event::Save | Event::Retry => {}
        }
    }

    pub(super) fn show(&mut self, id: &Id, cx: &mut Context<Self>) {
        let socket = self.table.read(cx).rows().model.socket(id);
        self.shown = socket.map(|socket| Shown { id: id.clone(), socket });
        self.says = None;
        cx.notify();
    }

    pub(super) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = None;
        // The button that was clicked is gone, and the keyboard with it.
        self.table.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// Opens the page about the address of the other end in the browser.
    pub(super) fn look_up(&mut self, of: &Socket, cx: &mut Context<Self>) {
        let Socket::To(c) = of else { return };
        self.says = None;
        let request = Request::LookupIp {
            ip: c.remote.clone(),
            template: None,
        };
        let opened = data::act(request, data::done, cx);
        cx.spawn(async move |page, cx| {
            if let Some(e) = opened.await.problem() {
                // It fails when the page was left.
                gpui::if_there(page.update(cx, |page, cx| {
                    page.says = Some((Tone::Danger, trouble::said(e).into()));
                    cx.notify();
                }));
            }
        })
        .detach();
        cx.notify();
    }

    /// Asks for the name of this one address, also without the switch.
    pub(super) fn resolve(&mut self, of: &Socket, cx: &mut Context<Self>) {
        let Socket::To(c) = of else { return };
        let asked = self.table.update(cx, |table, cx| table.change(cx, |rows| rows.names.one(c)));
        self.asks_names(asked, cx);
        cx.notify();
    }

    pub(super) fn search_for(&mut self, of: &Socket, window: &mut Window, cx: &mut Context<Self>) {
        let Socket::To(c) = of else { return };
        let search = c.remote.clone();
        self.looks(cx, |look| look.search.clone_from(&search));
        self.search.update(cx, |s, cx| s.set_value(search, window, cx));
    }

    pub(super) fn show_process(of: &Socket, cx: &mut App) {
        if let Some(pid) = of.pid() {
            pages::processes::find(&pid.to_string(), cx);
        }
    }

    fn bar(&self, cx: &Context<Self>) -> Div {
        let t = *Theme::get(cx);
        let look = self.look(cx);
        let choice = |id: &'static str, label: &'static str, chosen: bool, change: fn(&mut Look)| {
            Button::new(id, Kind::Ordinary, label)
                .chosen(chosen)
                .on_click(cx.listener(move |page, _, _, cx| page.looks(cx, change)))
        };
        let tab = |id, label, to: Tab| {
            let open = cx.listener(move |page, _, window, cx| {
                if page.shown.is_some() {
                    page.close(window, cx);
                }
                page.looks(cx, |look| look.opens(to));
            });
            Button::new(id, Kind::Ordinary, label).chosen(look.tab == to).on_click(open)
        };
        let tick = |id: &'static str, label: &'static str, on: bool, change: fn(&mut Look, bool)| {
            let tick = Checkbox::new(id).label(label).checked(on);
            div()
                .debug_selector(move || id.into())
                .child(tick.on_change(cx.listener(move |page, on: &bool, _, cx| page.looks(cx, |look| change(look, *on)))))
        };
        let clear = cx.listener(|page, _, window, cx| {
            page.search.update(cx, |s, cx| {
                s.set_value("", window, cx);
                s.focus(window, cx);
            });
        });
        let clear = IconButton::new("clear-search", IconName::Close, "Clear search").on_click(clear);
        let field = Field::text("network-search", "", &self.search, cx);
        let field = if self.search.read(cx).value().is_empty() {
            field
        } else {
            field.end(clear)
        };
        let connections = look.tab == Tab::Connections;
        let group = [
            choice("by-program", "Program", look.by == By::Program, |look| look.by = By::Program),
            choice("by-nothing", "None", look.by == By::Nothing, |look| look.by = By::Nothing),
        ];
        let by_host = connections.then(|| choice("by-host", "Remote host", look.by == By::Host, |look| look.by = By::Host));
        let flat = look.by == By::Nothing;
        let open = IconButton::new("open-groups", IconName::ChevronsUpDown, "Expand all groups").off(flat);
        let fold = IconButton::new("fold-groups", IconName::Minus, "Collapse all groups").off(flat);
        let names = connections.then(|| {
            let tick = tick("host-names", "Host names", look.names, |look, on| look.names = on);
            div().id("names-tell").tooltip(tip(NAMES_TELL)).child(tick)
        });
        let exposed = (!connections).then(|| tick("exposed-only", "Exposed only", look.exposed, |look, on| look.exposed = on));
        let quiet = |words: &'static str| said(t.text.label, words).text_color(t.colors.text_muted);
        // Above the ports all of it shares one row from a window of 1240 on.
        row(t.space.s2)
            .flex_none()
            .flex_wrap()
            .child(
                row(t.space.s1)
                    .child(tab("tab-connections", "Connections", Tab::Connections))
                    .child(tab("tab-listening", "Listening", Tab::Listening)),
            )
            .child(
                div()
                    .id("finds")
                    .tooltip(tip(FINDS))
                    .flex_auto()
                    .w(px(140.0))
                    .max_w(px(220.0))
                    .child(field),
            )
            .child(row(t.space.s1).children([
                choice("proto-all", "All", look.proto.is_none(), |look| look.proto = None),
                choice("proto-tcp", "TCP", look.proto == Some(Proto::Tcp), |look| {
                    look.proto = Some(Proto::Tcp)
                }),
                choice("proto-udp", "UDP", look.proto == Some(Proto::Udp), |look| {
                    look.proto = Some(Proto::Udp)
                }),
            ]))
            .child(
                row(t.space.s1)
                    .child(quiet("Group by"))
                    .children(group)
                    .children(by_host)
                    .child(open.on_click(cx.listener(|page, _, _, cx| page.folds(cx, model::Model::open_all))))
                    .child(fold.on_click(cx.listener(|page, _, _, cx| page.folds(cx, model::Model::fold_all)))),
            )
            .child(tick("show-loopback", "Loopback", look.loopback, |look, on| look.loopback = on))
            .children(exposed)
            .children(names)
    }

    fn notes(&self, read: &NetworkSnapshot, cx: &Context<Self>) -> Vec<AnyElement> {
        let notes = notes(read, Region::get(cx))
            .into_iter()
            .filter(|n| n.id != OWNERS || !self.owners_read);
        notes
            .map(|n| {
                let close = (n.id == OWNERS).then(|| {
                    IconButton::new("owners-read", IconName::Close, "Dismiss").on_click(cx.listener(|page, _, _, cx| {
                        page.owners_read = true;
                        cx.notify();
                    }))
                });
                note(n.id, n.tone, n.words, cx).children(close).into_any_element()
            })
            .collect()
    }

    /// Who read the traffic, why there are no rates, and what other accounts moved.
    fn traffic(&self, read: &NetworkSnapshot, cx: &Context<Self>) -> Vec<AnyElement> {
        let t = Theme::get(cx);
        let region = Region::get(cx);
        let quiet = |words: String| {
            said(t.text.label, words)
                .flex_none()
                .text_color(t.colors.text_muted)
                .into_any_element()
        };
        let read_again = self.read.clone();
        let of = model::traffic_of(read);
        let reader = of.and_then(|(via, _)| source("traffic", via, None, move |cx| read_again.update(cx, Asked::again), cx));
        let told = of.is_some_and(|(via, _)| matches!(via, ReadVia::NeedsHelper { .. } | ReadVia::Unavailable { .. }));
        let why = model::rates(read).err().filter(|_| !told).map(|why| quiet(why.to_owned()));
        let others = of.and_then(|(_, others)| others).map(|o| quiet(of_others(&o, region)));
        reader.into_iter().chain(why).chain(others).collect()
    }

    fn body(&self, read: &NetworkSnapshot, width: f32, cx: &Context<Self>) -> Div {
        let t = *Theme::get(cx);
        let look = self.look(cx);
        let read_again = self.read.clone();
        let owners = source("owners", &read.owners_via, None, move |cx| read_again.update(cx, Asked::again), cx);
        let traffic = (look.tab == Tab::Connections).then(|| self.traffic(read, cx));
        let own = model::own_address(read).map(|address| said(t.text.label, format!("This computer: {address}")));
        let summary = row(t.space.s3)
            .flex_none()
            .child(said(t.text.body, summary(read, look.tab, Region::get(cx))).flex_1())
            .children(own.map(|own| own.text_color(t.colors.text_muted)));
        let table = div()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .rounded(t.radius.card)
            .overflow_hidden()
            .border_1()
            .border_color(t.colors.hairline)
            .bg(t.colors.surface_1)
            .child(self.table.clone());
        let details = self.shown.as_ref().map(|shown| {
            let rows = self.table.read(cx).rows();
            let named = match &*shown.socket {
                Socket::To(c) => rows.names.of(c),
                Socket::At(_) => super::facts::Named::Private,
            };
            details(&shown.socket, &named, read.at, cx).flex_none()
        });
        let both = div().flex().flex_1().min_h(px(0.0)).gap(t.space.s3).child(table);
        let both = if width >= BESIDE {
            both.children(details.map(|d| d.w(px(DETAILS)).h_full()))
        } else {
            both.flex_col().children(details.map(|d| d.w_full().h(gpui::relative(0.45))))
        };
        column(t.space.s3)
            .size_full()
            .child(summary)
            .children(traffic.into_iter().flatten())
            .children(self.notes(read, cx))
            .children(owners)
            .child(both)
    }
}

const OWNERS: &str = "network-owners";

/// A line above the table.
pub(super) struct Note {
    pub id: &'static str,
    pub tone: Tone,
    pub words: String,
}

/// What is to be known about the whole answer before its rows: that a part of it is missing, and why.
pub(super) fn notes(read: &NetworkSnapshot, region: &Region) -> Vec<Note> {
    let mut notes = Vec::new();
    if let Some(why) = &read.note {
        notes.push(Note {
            id: "network-partial",
            tone: Tone::Warning,
            words: format!("The list may not have everything. {why}"),
        });
    }
    if read.truncated > 0 {
        let left = words::count(read.truncated.into(), "more row is", "more rows are", region);
        notes.push(Note {
            id: "network-cut",
            tone: Tone::Info,
            words: format!("{left} left out of the list. Search for something to see fewer."),
        });
    }
    if read.unknown_owners > 0 {
        let sockets = words::count(read.unknown_owners.into(), "socket has", "sockets have", region);
        notes.push(Note {
            id: OWNERS,
            tone: Tone::Info,
            words: format!("{sockets} an owner that the system does not tell Dyno."),
        });
    }
    notes
}

/// "12 connections, 4 programs, 8 remote hosts", "9 listening ports, 2 exposed, 1 with an unknown owner".
pub(super) fn summary(read: &NetworkSnapshot, tab: Tab, region: &Region) -> String {
    if tab == Tab::Connections {
        let named = read.connections.iter().filter_map(|c| match &c.owner {
            Owner::Process { name, .. } => Some(name),
            Owner::Unknown { .. } => None,
        });
        let programs = named.collect::<HashSet<_>>().len() as u64;
        let hosts = read.connections.iter().map(|c| &c.remote).collect::<HashSet<_>>().len() as u64;
        let all = words::count(read.connections.len() as u64, "connection", "connections", region);
        let programs = words::count(programs, "program", "programs", region);
        let hosts = words::count(hosts, "remote host", "remote hosts", region);
        return format!("{all}, {programs}, {hosts}");
    }
    let ports = &read.listeners;
    let exposed = ports.iter().filter(|l| l.exposure == Exposure::AllInterfaces).count();
    let unknown = ports.iter().filter(|l| matches!(l.owner, Owner::Unknown { .. })).count();
    let mut parts = vec![
        words::count(ports.len() as u64, "listening port", "listening ports", region),
        format!("{}\u{a0}exposed", region.number(exposed as f64, 0)),
    ];
    if unknown > 0 {
        parts.push(format!("{}\u{a0}with an unknown owner", region.number(unknown as f64, 0)));
    }
    parts.join(", ")
}

/// What the programs of other accounts moved: one sum without a name.
pub(super) fn of_others(o: &OthersTraffic, region: &Region) -> String {
    let programs = words::count(o.programs.into(), "program", "programs", region);
    let (down, up) = (words::memory(o.bytes_in, region), words::memory(o.bytes_out, region));
    format!("Other users and ended programs: {programs}, ↓ {down} ↑ {up} in total since they started.")
}

impl Render for Network {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = f32::from(window.viewport_size().width);
        let cx = &*cx;
        let t = *Theme::get(cx);
        let about = "Which programs listen for connections and who they talk to. Dyno only looks: it never closes a connection.";
        let says = self.says.clone().map(|(tone, words)| {
            let gone = cx.listener(|page, _, _, cx| {
                page.says = None;
                cx.notify();
            });
            note("network-says", tone, words, cx).child(IconButton::new("dismiss", IconName::Close, "Dismiss").on_click(gone))
        });
        let country = self.look(cx).country.clone().filter(|_| self.look(cx).tab == Tab::Connections);
        let country = country.map(|code| {
            let all = Button::new("all-countries", Kind::Ordinary, "Show all countries")
                .on_click(cx.listener(|page, _, _, cx| page.looks(cx, |look| look.country = None)));
            note(
                "one-country",
                Tone::Info,
                format!("Only connections to addresses registered in {code}."),
                cx,
            )
            .child(all)
        });
        let read = self.read.read(cx);
        let body = read.draw("network", |read| self.body(read, width, cx), cx);
        column(t.space.s3)
            .size_full()
            .p(t.space.s4)
            .on_key_down(cx.listener(|page, e: &KeyDownEvent, window, cx| {
                // The first Escape ends the details, and the keyboard goes back to the row.
                if e.keystroke.key == "escape" && page.shown.is_some() {
                    page.close(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                row(t.space.s3)
                    .flex_none()
                    .child(div().flex_1().min_w(px(0.0)).child(heading("Network", about, cx)))
                    .child(read.refresh("read-network")),
            )
            .child(self.bar(cx))
            .children(country)
            .children(says)
            .child(div().flex_1().min_h(px(0.0)).child(body))
    }
}
