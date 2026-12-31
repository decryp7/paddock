//! The panel with one process: its facts, its parents, and the lists that the system may or may not let Dyno read.

use super::facts::{self, Network};
use crate::data::{self, Asked, Counts, From, How, Question};
use crate::pages::parts::{badge, column, row, said, text};
use crate::pages::{self, words};
use dyno_core::network::{NetworkQuery, NetworkSnapshot};
use dyno_core::process::{ListOrReason, Pid, ProcessDetails, ProcessRef, ProcessSample};
use dyno_core::protocol::{Reply, Request};
use gpui::button::{Button, IconButton, Kind};
use gpui::component::scroll::ScrollableElement;
use gpui::component::IconName;
use gpui::font::MONO;
use gpui::number::Region;
use gpui::select::selectable;
use gpui::theme::Theme;
use gpui::{
    div, px, AnyElement, App, AppContext, ClipboardItem, Context, Div, Entity, EventEmitter, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, Styled, Subscription, Task, Window,
};
use std::time::Duration;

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

/// The details are read again so often while they are in sight. One reading takes about 1 ms on a Mac, 25 times less than the list.
pub(super) const OFTEN: Duration = Duration::from_secs(5);
/// The connections are asked for with each new list, which comes at least so often.
const LISTS: Duration = Duration::from_secs(10);

/// What is all known of this process?
#[derive(Debug, Clone, PartialEq)]
struct About(ProcessRef, SharedString);

impl Question for About {
    type Answer = ProcessDetails;
    const COUNTS: Counts = Counts::For(OFTEN.saturating_mul(6));

    fn how(&self) -> How<ProcessDetails> {
        How::Ask(Request::ProcessDetails { target: self.0 }, |reply| match reply {
            Reply::Details(d) => Some(*d),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        self.1.to_string()
    }

    fn from(_: &ProcessDetails) -> From {
        From::Asked
    }
}

/// Which connections does this computer have?
#[derive(Debug, Clone, PartialEq)]
struct Connections;

impl Question for Connections {
    type Answer = NetworkSnapshot;
    const COUNTS: Counts = Counts::For(LISTS.saturating_mul(6));

    fn how(&self) -> How<NetworkSnapshot> {
        let query = NetworkQuery {
            show_loopback: true,
            ..Default::default()
        };
        How::Ask(Request::Network { query }, |reply| match reply {
            Reply::Network(n) => Some(*n),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "every connection".into()
    }

    fn from(_: &NetworkSnapshot) -> From {
        From::Asked
    }
}

/// The process in the panel.
struct Shown {
    of: ProcessRef,
    name: SharedString,
    /// Made anew for each process: what is known of one never stands under the name of another.
    all: Entity<Asked<About>>,
    _hears: Subscription,
    _again: Task<()>,
}

pub(super) struct Details {
    shown: Option<Shown>,
    /// The process in the newest reading.
    live: Option<ProcessSample>,
    cores: usize,
    tab: Tab,
    whole_command: bool,
    network: Entity<Asked<Connections>>,
    _hears: Subscription,
}

impl EventEmitter<Wants> for Details {}

impl Details {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let network = cx.new(Asked::new);
        Self {
            shown: None,
            live: None,
            cores: 0,
            tab: Tab::Overview,
            whole_command: false,
            _hears: cx.observe(&network, |_, _, cx| cx.notify()),
            network,
        }
    }

    pub fn of(&self) -> Option<(ProcessRef, SharedString)> {
        self.shown.as_ref().map(|s| (s.of, s.name.clone()))
    }

    /// The newest reading of it.
    pub fn newest(&self) -> Option<&ProcessSample> {
        self.live.as_ref()
    }

    /// Shows another process, or nothing.
    pub fn show(&mut self, of: Option<(ProcessRef, SharedString)>, cx: &mut Context<Self>) {
        if of.as_ref().map(|o| o.0) == self.of().map(|o| o.0) {
            return;
        }
        (self.live, self.whole_command) = (None, false);
        self.shown = of.map(|(of, name)| {
            let all = cx.new(Asked::new);
            all.update(cx, |all, cx| all.ask(About(of, name.clone()), cx));
            let asked = all.downgrade();
            Shown {
                of,
                name,
                _hears: cx.observe(&all, |_, _, cx| cx.notify()),
                all,
                _again: cx.spawn(async move |_, cx| loop {
                    cx.background_executor().timer(OFTEN).await;
                    // It fails when the panel shows something else.
                    if asked.update(cx, Asked::again_quietly).is_err() {
                        return;
                    }
                }),
            }
        });
        cx.notify();
    }

    /// A new reading of it.
    pub fn hears(&mut self, live: Option<ProcessSample>, cores: usize, cx: &mut Context<Self>) {
        (self.live, self.cores) = (live, cores);
        if self.tab == Tab::Network {
            self.network.update(cx, Asked::again_quietly);
        }
        cx.notify();
    }

    /// "Read again".
    fn again(&mut self, cx: &mut Context<Self>) {
        if data::standing(cx).away().is_some() {
            return data::again(cx);
        }
        if let Some(shown) = &self.shown {
            shown.all.update(cx, Asked::again);
        }
        if self.tab == Tab::Network {
            self.network.update(cx, Asked::again);
        }
    }

    fn pick(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        if tab == Tab::Network {
            self.network.update(cx, |network, cx| network.ask(Connections, cx));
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
            .child(IconButton::new("details-again", IconName::RefreshCw, "Read again").on_click(cx.listener(|d, _, _, cx| d.again(cx))))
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
        let now = data::standing(cx).time();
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
        let line = match facts::command(d) {
            Ok(line) => line,
            Err(why) => return div().child(why).into_any_element(),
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
        let (parents, more) = facts::parents(d);
        let links = parents.iter().map(|p| {
            let pid = p.pid;
            let open = cx.listener(move |_, _, _, cx| cx.emit(Wants::Starter(pid, child)));
            row(t.space.s2)
                .child(div().text_color(muted).child("↑"))
                .child(Button::new(("parent", pid as usize), Kind::Quiet, p.name.clone()).on_click(open))
                .child(text(t.text.label).text_color(muted).child(format!("PID {pid}")))
        });
        column(t.space.s1)
            .child(text(t.text.body).font_weight(FontWeight::SEMIBOLD).child(d.process.name.clone()))
            .children(links)
            .children(more.map(|more| quiet(more, cx)))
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
        let page = Button::new("open-network", Kind::Quiet, "Open the Network page").on_click(|_, _, cx| pages::go("network", cx));
        column(t.space.s2)
            .child(data::all(self.network.read(cx)).draw("process-network", draw, cx))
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
    let lines = lines.iter().enumerate().map(|(n, line)| {
        let named = line.clone();
        div()
            .debug_selector(move || named)
            .font_family(MONO)
            .child(selectable((id, n), line.clone()))
    });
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
        let Some(shown) = &self.shown else {
            return div();
        };
        // The list says the account before the details are there.
        let all = data::all(shown.all.read(cx));
        let whose = self.live.as_ref().map_or_else(|| format!("PID {}", shown.of.pid), facts::whose);
        let draw = |d: &ProcessDetails| {
            let inside = div().id("details-inside").size_full().overflow_y_scrollbar();
            let inside = inside.debug_selector(|| "details-inside".into());
            inside.child(div().pr(t.space.s3).pb(t.space.s3).child(self.inside(d, cx)))
        };
        let body = all.draw("process-details", draw, cx);
        column(t.space.s2)
            .debug_selector(|| "details".into())
            .size_full()
            .p(t.space.s4)
            .rounded(t.radius.card)
            .border_1()
            .border_color(t.colors.hairline)
            .bg(t.colors.surface_1)
            .child(self.head(shown.name.clone(), whose, cx))
            .child(self.tabs(cx))
            .child(div().flex_1().min_h(px(0.0)).child(body))
    }
}
