//! What the firewall of the system is set to. The page only looks: it sends one question and nothing else.

mod model;
#[cfg(test)]
mod tests;

use super::lines::{answered, fixed, hears, list, wide, Holds, List};
use super::parts::{badge, card, column, heading, note, row, said, title, Tone};
use super::source::source;
use crate::data::{Asked, Counts, From, How, Question};
use dyno_core::firewall::{FirewallSource, FirewallView, RuleSource};
use dyno_core::protocol::{Reply, Request};
use dyno_core::read_at::ReadAt;
use gpui::component::scroll::ScrollableElement;
use gpui::number::Region;
use gpui::table::{Column, Order};
use gpui::theme::Theme;
use gpui::{div, px, AnyElement, App, Context, Entity, IntoElement, ParentElement, Pixels, Render, Styled, Subscription, Window};
use paddock_desktop::state::Instead;

/// The most height of a table with many rules is this share of the window, and never less than [`LEAST`]. It scrolls in itself then, and the page
/// scrolls past it to the next firewall.
const SHARE: f32 = 0.5;
const LEAST: f32 = 360.0;

/// The columns, in the order of the cells of [`model::line`].
const TITLES: [&str; 9] = [
    "Name",
    "Direction",
    "Action",
    "On",
    "Program",
    "Ports",
    "Addresses",
    "Network",
    "Other limits",
];

/// The page.
pub struct Firewall {
    read: Entity<Asked<OfThisComputer>>,
    /// The rules of each firewall. A table stays when it is read again, with its order.
    tables: Vec<(RuleSource, List)>,
    /// Draws the page when a rule is chosen.
    _chosen: Vec<Subscription>,
    _hears: [Subscription; 2],
}

/// The firewalls of this computer.
#[derive(Debug, Clone, PartialEq)]
struct OfThisComputer;

impl Question for OfThisComputer {
    type Answer = ReadAt<FirewallView>;
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<ReadAt<FirewallView>> {
        How::Ask(Request::Firewall, |reply| match reply {
            Reply::Firewall(view) => Some(*view),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "the firewall".into()
    }

    fn from(answer: &ReadAt<FirewallView>) -> From {
        From::of(answer)
    }
}

impl Firewall {
    /// Reads the firewall each time the page is opened; what was read last stands there until then.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let read = Asked::<OfThisComputer>::kept(cx);
        read.update(cx, |read, cx| {
            read.again_quietly(cx);
            read.first(OfThisComputer, cx);
        });
        let mut page = Self {
            tables: Vec::new(),
            _chosen: Vec::new(),
            _hears: hears(&read, Self::sees, cx),
            read,
        };
        page.sees(cx);
        page
    }

    fn sees(&mut self, cx: &mut Context<Self>) {
        let read = answered(&self.read, cx);
        let rules = read.map(|view| {
            let of = |s: &FirewallSource| {
                let rules = s.rules.value().map(Vec::as_slice).unwrap_or_default();
                (s.source, rules.iter().map(model::line).collect::<Vec<_>>())
            };
            view.value().sources.iter().map(of).collect::<Vec<_>>()
        });
        for (source, lines) in rules.unwrap_or_default() {
            let table = match self.table(source) {
                Some(table) => table.clone(),
                None => {
                    let table = list(columns(), None, "", cx);
                    self._chosen.push(cx.observe(&table, |_, _, cx| cx.notify()));
                    self.tables.push((source, table.clone()));
                    table
                }
            };
            table.holds_lines(lines, cx);
        }
        cx.notify();
    }

    fn table(&self, source: RuleSource) -> Option<&List> {
        self.tables.iter().find(|(of, _)| *of == source).map(|(_, table)| table)
    }

    fn view(&self, view: &FirewallView, most: Pixels, cx: &App) -> AnyElement {
        let t = Theme::get(cx);
        if view.sources.is_empty() {
            return Instead::away("no-firewall", "Dyno can't read a firewall on this system", "").into_any_element();
        }
        let all = view.sources.iter().map(|source| self.firewall(source, most, cx));
        let inside = column(t.space.s3).children(all);
        div().size_full().overflow_y_scrollbar().child(inside).into_any_element()
    }

    /// One firewall. When nobody could read it, the line about the reader says why, and nothing stands there that looks like a setting.
    fn firewall(&self, of: &FirewallSource, most: Pixels, cx: &App) -> AnyElement {
        let t = Theme::get(cx);
        let (id, _) = ids(of.source);
        let again = self.read.clone();
        let reader = source(id, &of.via, None, move |cx| again.update(cx, |read, cx| read.again(cx)), cx);
        let part = card(cx).child(title(model::name(of.source), cx).flex_none());
        let remark = of
            .note
            .clone()
            .map(|words| note(ids(of.source).1, Tone::Info, words, cx).flex_none());
        if !model::was_read(of) {
            return part.flex_none().children(reader).children(remark).into_any_element();
        }
        let quiet = |words: String| said(t.text.body, words).flex_none().text_color(t.colors.text_muted);
        let states: Vec<_> = model::states(of).into_iter().map(|(words, tone)| badge(words, tone, cx)).collect();
        let part = part
            .children((!states.is_empty()).then(|| row(t.space.s2).flex_none().flex_wrap().children(states)))
            .children(model::defaults(of).map(quiet))
            .children(model::reasons(of).into_iter().map(quiet))
            .children(reader)
            .children(remark)
            .children(model::how_many(of, Region::get(cx)).into_iter().map(quiet));
        match self.table(of.source) {
            Some(table) if of.rules.value().is_some_and(|rules| !rules.is_empty()) => part
                .flex_none()
                .child(div().flex_none().h(table.read(cx).whole_height(cx).min(most)).child(table.clone()))
                .children(whole(table, cx).map(quiet))
                .into_any_element(),
            _ => part.flex_none().into_any_element(),
        }
    }
}

/// The chosen rule with all that it says. In a narrow window columns are left out, and without them a rule looks wider than it is.
fn whole(table: &List, cx: &App) -> Option<String> {
    let table = table.read(cx);
    let line = table.rows().line(table.selected()?)?;
    let parts = TITLES.iter().zip(line).map(|(title, cell)| format!("{title}: {}", cell.says()));
    Some(parts.collect::<Vec<_>>().join(". "))
}

/// The names of the line about who read a firewall, and of its note.
fn ids(source: RuleSource) -> (&'static str, &'static str) {
    match source {
        RuleSource::WindowsFirewall => ("windows-firewall", "windows-firewall-note"),
        RuleSource::ApplicationFirewall => ("application-firewall", "application-firewall-note"),
        RuleSource::Pf => ("pf", "pf-note"),
        RuleSource::Nftables => ("nftables", "nftables-note"),
    }
}

/// Each one sorts. What limits a rule goes last when there is little room.
fn columns() -> Vec<Column> {
    let [name, direction, action, on, program, ports, addresses, network, limits] = TITLES;
    vec![
        wide("name", name, 1.0).always(),
        fixed("direction", direction, 80.0),
        fixed("action", action, 64.0).always(),
        fixed("enabled", on, 44.0).always(),
        wide("program", program, 1.6).always(),
        fixed("ports", ports, 110.0).always(),
        wide("addresses", addresses, 0.9),
        fixed("networks", network, 130.0),
        wide("limits", limits, 0.9),
    ]
    .into_iter()
    .map(|column| column.sorts(Order::Up))
    .collect()
}

impl Render for Firewall {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let read = self.read.read(cx);
        let most = (window.viewport_size().height * SHARE).max(px(LEAST));
        let about = "What the system firewall is set to. Dyno only looks: it never changes a rule or switches the firewall.";
        column(t.space.s3)
            .size_full()
            .p(t.space.s4)
            .child(
                row(t.space.s3)
                    .flex_none()
                    .child(div().flex_1().min_w(px(0.0)).child(heading("Firewall", about, cx)))
                    .child(read.refresh("read-firewall")),
            )
            .child(
                column(t.space.s3)
                    .flex_1()
                    .min_h(px(0.0))
                    .child(read.draw("firewall", |view| self.view(view.value(), most, cx), cx)),
            )
    }
}
