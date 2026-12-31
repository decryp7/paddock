//! The panel with one process: its facts, its parents, and the lists that the system may or may not let Dyno read.

use super::facts::{self, Network};
use crate::data::{self, Asker, Live, Shows};
use crate::pages::parts::{badge, column, row, said, text};
use crate::pages::{self, words};
use dyno_core::network::{NetworkQuery, NetworkSnapshot};
use dyno_core::process::{ListOrReason, Pid, ProcessDetails, ProcessRef, ProcessSample};
use dyno_core::protocol::{Reply, Request};
use dyno_core::time::Timestamp;
use gpui::button::{Button, IconButton, Kind};
use gpui::component::scroll::ScrollableElement;
use gpui::component::IconName;
use gpui::font::MONO;
use gpui::number::Region;
use gpui::select::selectable;
use gpui::theme::Theme;
use gpui::{
    div, px, AnyElement, App, ClipboardItem, Context, Div, EventEmitter, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, Styled, Window,
};

/// A longer command line is cut until the person wants all of it.
const LONG: usize = 120;
/// So many connections are listed.
const MOST: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Overview,
    Parents,
    Files,
    Network,
    Libraries,
}

const TABS: [(Tab, &str, &str); 5] = [
    (Tab::Overview, "tab-overview", "Overview"),
    (Tab::Parents, "tab-parents", "Parents"),
    (Tab::Files, "tab-files", "Files"),
    (Tab::Network, "tab-network", "Network"),
    (Tab::Libraries, "tab-libraries", "Libraries"),
];

/// What the person wants.
pub(super) enum Wants {
    Close,
    /// The process with this number, which started that one.
    Starter(Pid, ProcessRef),
}

/// An answer about the process, and whether a question is on its way.
struct Slot<T> {
    live: Live<T>,
    runs: bool,
}

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self {
            live: Live::default(),
            runs: false,
        }
    }
}

pub(super) struct Details {
    of: Option<(ProcessRef, SharedString)>,
    /// The process in the newest reading.
    live: Option<ProcessSample>,
    cores: usize,
    tab: Tab,
    whole_command: bool,
    all: Slot<ProcessDetails>,
    network: Slot<NetworkSnapshot>,
    asker: Asker,
}

impl EventEmitter<Wants> for Details {}

impl Details {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            of: None,
            live: None,
            cores: 0,
            tab: Tab::Overview,
            whole_command: false,
            all: Slot::default(),
            network: Slot::default(),
            asker: Asker::new(cx, Self::read),
        }
    }

    pub fn of(&self) -> Option<&(ProcessRef, SharedString)> {
        self.of.as_ref()
    }

    /// The newest reading of it.
    pub fn newest(&self) -> Option<&ProcessSample> {
        self.live.as_ref()
    }

    /// Shows another process, or nothing.
    pub fn show(&mut self, of: Option<(ProcessRef, SharedString)>, cx: &mut Context<Self>) {
        if of.as_ref().map(|o| o.0) == self.of.as_ref().map(|o| o.0) {
            return;
        }
        (self.of, self.live, self.whole_command) = (of, None, false);
        self.all.live.forgets();
        self.network.live.forgets();
        self.read(cx);
    }

    /// A new reading of it.
    pub fn hears(&mut self, live: Option<ProcessSample>, cores: usize, cx: &mut Context<Self>) {
        (self.live, self.cores) = (live, cores);
        // The first answer may come before the traffic was measured. What went wrong stays until the person tries again.
        if self.tab == Tab::Network && matches!(self.network.live.shows(&data::standing(cx)), Shows::Now(_)) {
            self.ask_network(cx);
        }
        cx.notify();
    }

    /// "Try again": with nobody there to ask it takes a new connection, and that one asks for everything.
    fn again(&mut self, ask: fn(&mut Self, &mut Context<Self>), cx: &mut Context<Self>) {
        if data::standing(cx).away().is_some() {
            return data::again(cx);
        }
        ask(self, cx);
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        self.all.live.asks();
        self.ask(
            |d| &mut d.all,
            |target| Request::ProcessDetails { target },
            |reply| match reply {
                Reply::Details(d) => Some(*d),
                _ => None,
            },
            cx,
        );
        if self.tab == Tab::Network {
            self.read_network(cx);
        }
    }

    fn read_network(&mut self, cx: &mut Context<Self>) {
        self.network.live.asks();
        self.ask_network(cx);
    }

    fn ask_network(&mut self, cx: &mut Context<Self>) {
        let query = NetworkQuery {
            show_loopback: true,
            ..Default::default()
        };
        self.ask(
            |d| &mut d.network,
            move |_| Request::Network { query: query.clone() },
            |reply| match reply {
                Reply::Network(n) => Some(*n),
                _ => None,
            },
            cx,
        );
    }

    /// One question at a time: the person may go through the list faster than the system answers. An answer for another process than the
    /// one that shows now brings the next question.
    fn ask<T: Send + 'static>(
        &mut self,
        slot: fn(&mut Self) -> &mut Slot<T>,
        request: impl Fn(ProcessRef) -> Request + 'static,
        read: fn(Reply) -> Option<T>,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let Some((of, _)) = self.of else { return };
        if std::mem::replace(&mut slot(self).runs, true) {
            return;
        }
        let answer = self.asker.ask(request(of), read, cx);
        cx.spawn(async move |details, cx| {
            let answer = answer.await;
            // A page that was left needs no answer.
            let _ = details.update(cx, |d, cx| {
                let now = d.of.as_ref().map(|o| o.0);
                let into = slot(d);
                into.runs = false;
                match now {
                    None => {}
                    Some(now) if now != of => d.ask(slot, request, read, cx),
                    Some(_) => into.live.came(answer),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        if tab == Tab::Network {
            self.read_network(cx);
        }
        cx.notify();
    }

    fn head(&self, name: SharedString, whose: String, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = *Theme::get(cx);
        let muted = t.colors.text_muted;
        let names = column(px(0.0))
            .flex_1()
            .min_w(px(0.0))
            .child(
                text(t.text.subtitle)
                    .debug_selector(|| "details-name".into())
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name),
            )
            .child(said(t.text.label, whose).text_color(muted));
        div()
            .flex()
            .flex_none()
            .items_start()
            .gap(t.space.s1)
            .child(names)
            .child(IconButton::new("details-again", IconName::RefreshCw, "Read again").on_click(cx.listener(|d, _, _, cx| d.read(cx))))
            .child(
                IconButton::new("details-close", IconName::Close, "Close details")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Wants::Close))),
            )
    }

    fn tabs(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let buttons = TABS.map(|(tab, id, label)| {
            Button::new(id, Kind::Quiet, label)
                .chosen(self.tab == tab)
                .on_click(cx.listener(move |d, _, _, cx| d.pick(tab, cx)))
        });
        row(px(0.0)).flex_none().flex_wrap().children(buttons)
    }

    fn overview(&self, d: &ProcessDetails, cx: &Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let name = |name: &'static str| div().w(px(112.0)).flex_none().text_color(t.colors.text_muted).child(name);
        let line = |label: &'static str, value: AnyElement| {
            div()
                .flex()
                .gap(t.space.s3)
                .py(t.space.s0)
                .child(name(label))
                .child(div().flex_1().min_w(px(0.0)).child(value))
        };
        let words = |id: &'static str, words: String| selectable(id, words).into_any_element();
        let mono = |id: &'static str, words: String| div().font_family(MONO).child(selectable(id, words)).into_any_element();
        let mark = facts::signed(&d.signature);
        let now = Timestamp(jiff::Timestamp::now().as_millisecond());
        let facts = facts::facts(d, self.live.as_ref(), self.cores, now, Region::get(cx));
        text(t.text.label)
            .child(line("Command line", self.command(d, cx)))
            .child(line("Folder", mono("folder", facts::folder(d))))
            .child(line(
                "Signed by",
                div().flex().child(badge(mark.words, mark.tone, cx)).into_any_element(),
            ))
            .children(facts.into_iter().map(|(label, value)| line(label, words(label, value))))
            .into_any_element()
    }

    fn command(&self, d: &ProcessDetails, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let Some(line) = facts::command(d) else {
            return div().child("Not available").into_any_element();
        };
        let is_long = line.chars().nth(LONG).is_some();
        let shown = if is_long && !self.whole_command {
            line.chars().take(LONG).chain(['…']).collect()
        } else {
            line.clone()
        };
        let more = is_long.then(|| {
            let label = if self.whole_command { "Show less" } else { "Show more" };
            Button::new("command-more", Kind::Quiet, label).on_click(cx.listener(|d, _, _, cx| {
                d.whole_command = !d.whole_command;
                cx.notify();
            }))
        });
        column(t.space.s0)
            .child(div().font_family(MONO).child(selectable("command", shown)))
            .child(
                row(t.space.s1)
                    .children(more)
                    .child(Button::new("command-copy", Kind::Quiet, "Copy").on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(line.clone()));
                    })),
            )
            .into_any_element()
    }

    fn parents(d: &ProcessDetails, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let muted = t.colors.text_muted;
        let child = d.process.reference();
        let links = d.parents.iter().map(|p| {
            let pid = p.pid;
            let open = cx.listener(move |_, _, _, cx| cx.emit(Wants::Starter(pid, child)));
            row(t.space.s2)
                .child(div().text_color(muted).child("↑"))
                .child(Button::new(("parent", pid as usize), Kind::Quiet, p.name.clone()).on_click(open))
                .child(text(t.text.label).text_color(muted).child(format!("PID {pid}")))
        });
        let none = d.parents.is_empty().then(|| quiet(facts::no_parents(d), cx));
        column(t.space.s1)
            .child(text(t.text.body).font_weight(FontWeight::SEMIBOLD).child(d.process.name.clone()))
            .children(links)
            .children(none)
            .into_any_element()
    }

    fn network(&self, pid: Pid, cx: &Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let region = Region::get(cx);
        let draw = |all: &NetworkSnapshot| {
            let Network {
                traffic,
                notes,
                listens,
                connected,
            } = facts::network(all, pid);
            let traffic = traffic.map(|(received, sent)| {
                let rate = |v| words::rate(v, region);
                text(t.text.body).child(format!("↓ {}   ↑ {}", rate(received), rate(sent)))
            });
            // What could not be read may be more than nothing.
            let all_read = all.note.is_none() && all.unknown_owners == 0 && all.truncated == 0;
            let nothing = listens.is_empty() && connected.is_empty();
            let nothing = nothing.then(|| {
                quiet(
                    if all_read {
                        "Nothing is listening or connected."
                    } else {
                        "Dyno sees nothing that is listening or connected."
                    },
                    cx,
                )
            });
            let part = |title: &'static str, id: &'static str, lines: Vec<String>| {
                (!lines.is_empty()).then(|| {
                    column(t.space.s1)
                        .child(said(t.text.label, title).font_weight(FontWeight::MEDIUM))
                        .child(list(id, &lines[..lines.len().min(MOST)], lines.len() > MOST, cx))
                })
            };
            column(t.space.s3)
                .children(traffic)
                .children(notes.into_iter().map(|n| quiet(n, cx)))
                .children(nothing)
                .children(part("Listening", "listens", listens))
                .children(part("Connections", "connected", connected))
        };
        let again = cx.listener(|d, _, _, cx| d.again(Self::read_network, cx));
        let page = Button::new("open-network", Kind::Quiet, "Open the Network page").on_click(|_, _, cx| pages::go("network", cx));
        column(t.space.s2)
            .child(self.network.live.draw_or("process-network", again, draw, cx))
            .child(row(px(0.0)).child(page))
            .into_any_element()
    }

    fn inside(&self, d: &ProcessDetails, cx: &Context<Self>) -> AnyElement {
        match self.tab {
            Tab::Overview => self.overview(d, cx),
            Tab::Parents => Self::parents(d, cx),
            Tab::Files => entries("files", &d.open_files, "No open files.", cx),
            Tab::Network => self.network(d.process.pid, cx),
            Tab::Libraries => entries("libraries", &d.modules, "No loaded libraries.", cx),
        }
    }
}

fn quiet(words: impl Into<SharedString>, cx: &App) -> Div {
    let t = Theme::get(cx);
    said(t.text.body, words).text_color(t.colors.text_muted)
}

fn list(id: &'static str, lines: &[String], more: bool, cx: &App) -> Div {
    let t = Theme::get(cx);
    let lines = lines
        .iter()
        .enumerate()
        .map(|(n, line)| div().font_family(MONO).child(selectable((id, n), line.clone())));
    column(t.space.s1)
        .text_size(t.text.label.size)
        .line_height(t.text.label.line)
        .children(lines)
        .children(more.then(|| quiet("Only the first entries are shown.", cx)))
}

/// A list that the system may keep to itself.
fn entries(id: &'static str, of: &ListOrReason<String>, none: &'static str, cx: &App) -> AnyElement {
    match of {
        ListOrReason::Unavailable(why) => quiet(why.clone(), cx).into_any_element(),
        ListOrReason::Items { items, truncated } if items.is_empty() && !truncated => quiet(none, cx).into_any_element(),
        ListOrReason::Items { items, truncated } => list(id, items, *truncated, cx).into_any_element(),
    }
}

impl Render for Details {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cx = &*cx;
        let t = *Theme::get(cx);
        let Some((of, name)) = self.of.clone() else {
            return div();
        };
        // The list says the account before the details are there.
        let known = match self.all.live.shows(&data::standing(cx)) {
            Shows::Now(d) | Shows::Renews(d, _) | Shows::Old(d, ..) => Some(&d.process),
            Shows::Unasked | Shows::Waiting | Shows::Unknown(_) => self.live.as_ref(),
        };
        let whose = known.map_or_else(|| format!("PID {}", of.pid), facts::whose);
        let draw = |d: &ProcessDetails| {
            let inside = div().id("details-inside").size_full().overflow_y_scrollbar();
            inside.child(div().pr(t.space.s3).pb(t.space.s3).child(self.inside(d, cx)))
        };
        let again = cx.listener(|d, _, _, cx| d.again(Self::read, cx));
        let body = self.all.live.draw_or("process-details", again, draw, cx);
        column(t.space.s2)
            .debug_selector(|| "details".into())
            .size_full()
            .p(t.space.s4)
            .rounded(t.radius.card)
            .border_1()
            .border_color(t.colors.hairline)
            .bg(t.colors.surface_1)
            .child(self.head(name, whose, cx))
            .child(self.tabs(cx))
            .child(div().flex_1().min_h(px(0.0)).child(body))
    }
}
