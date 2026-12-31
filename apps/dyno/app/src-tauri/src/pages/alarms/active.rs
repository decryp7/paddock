//! The open alarms, and beside them the details of one.

use super::asks::{changed, hears, Follows, Open, Stats, MOST};
use super::details::{Details, Wants};
use super::list::{columns, List, FIRST};
use super::model::waits;
use crate::data;
use crate::pages::lines::answered;
use crate::pages::parts::{column, note, row, said, Tone};
use crate::pages::told::Does;
use dyno_core::alarms::{Alarm, AlarmStats, ShelveFor};
use dyno_core::protocol::Request;
use gpui::button::{Button, IconButton, Kind};
use gpui::component::IconName;
use gpui::number::Region;
use gpui::table::{Event, Table};
use gpui::theme::Theme;
use gpui::{
    div, px, AnyElement, AppContext, Context, Div, Entity, Focusable, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render,
    SharedString, Styled, Subscription, Window,
};
use paddock_desktop::state::Instead;

/// From this width of the window on the details stand beside the list, below that under it.
const BESIDE: f32 = 1_100.0;
const DETAILS: f32 = 340.0;

/// The tab.
pub(super) struct Active {
    open: Entity<Follows<Open>>,
    stats: Entity<Follows<Stats>>,
    pub(super) table: Entity<Table<List>>,
    details: Option<(Entity<Details>, Subscription)>,
    does: Does,
    /// What the person should know: the alarm that they looked at is over.
    says: Option<SharedString>,
    _hears: Subscription,
    _sees: [[Subscription; 2]; 2],
}

impl Active {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let page = cx.weak_entity();
        let table = cx.new(|cx| Table::new(List::new(page), columns(), cx).sorted(FIRST));
        let (open, stats) = (Follows::shared(Open, cx), Follows::shared(Stats, cx));
        let mut tab = Self {
            _hears: cx.subscribe_in(&table, window, |tab, _, event: &Event<u64>, window, cx| {
                if let Event::Selected(id) = event {
                    tab.wants(*id, window, cx);
                }
            }),
            _sees: [hears(&open, Self::came, cx), hears(&stats, |_, _| {}, cx)],
            open,
            stats,
            table,
            details: None,
            does: Does::default(),
            says: None,
        };
        tab.came(cx);
        tab
    }

    fn alarm(&self, id: u64, cx: &Context<Self>) -> Option<Alarm> {
        answered(&self.open.read(cx).asked, cx)?.iter().find(|a| a.id == id).cloned()
    }

    /// Hands the alarms to the list and to the details.
    fn came(&mut self, cx: &mut Context<Self>) {
        let Some(alarms) = answered(&self.open.read(cx).asked, cx).cloned() else {
            return;
        };
        self.table.update(cx, |table, cx| table.change(cx, |list| list.holds(alarms)));
        let Some((details, _)) = &self.details else { return };
        let (id, title) = details.read(cx).of();
        match self.alarm(id, cx) {
            Some(alarm) => details.clone().update(cx, |details, cx| details.hears(alarm, cx)),
            None => {
                self.details = None;
                self.says = Some(format!("“{title}” is over and no longer in this list. It is in the history.").into());
            }
        }
        cx.notify();
    }

    /// Shows the details. The keyboard stays in the table.
    fn wants(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(alarm) = self.alarm(id, cx) else { return };
        self.says = None;
        if self.details.as_ref().is_none_or(|(details, _)| details.read(cx).of().0 != id) {
            let details = cx.new(|cx| Details::new(alarm, window, cx));
            let hears = cx.subscribe_in(&details, window, |tab, _, wants: &Wants, window, cx| match *wants {
                Wants::Close => tab.closes(window, cx),
                Wants::Acknowledge(id) => tab.acknowledges(vec![id], cx),
                Wants::Shelve(id, until) => tab.shelves(id, until, cx),
                Wants::Unshelve(id) => tab.unshelves(id, cx),
            });
            self.details = Some((details, hears));
        }
        cx.notify();
    }

    /// Shows the details of this alarm, from the menu.
    pub fn opens(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| table.select(Some(id), cx));
        self.wants(id, window, cx);
    }

    /// The same, with the keyboard in the field for a note.
    pub fn notes(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.opens(id, window, cx);
        if let Some((details, _)) = &self.details {
            details.clone().update(cx, |details, cx| details.writes(window, cx));
        }
    }

    fn does(&mut self, request: Request, cx: &mut Context<Self>) {
        if self.does.begins() {
            let begun = data::act(request, changed, cx);
            // A rule without an open alarm sends no news.
            let then = |tab: &mut Self, _, cx: &mut Context<Self>| {
                tab.open.update(cx, Follows::again);
                tab.stats.update(cx, Follows::again);
            };
            Does::waits(begun, |tab: &mut Self| &mut tab.does, then, cx);
        }
    }

    pub fn acknowledges(&mut self, ids: Vec<u64>, cx: &mut Context<Self>) {
        self.does(Request::AcknowledgeAlarms { ids }, cx);
    }

    pub fn shelves(&mut self, id: u64, until: ShelveFor, cx: &mut Context<Self>) {
        self.does(Request::ShelveAlarm { id, until }, cx);
    }

    pub fn unshelves(&mut self, id: u64, cx: &mut Context<Self>) {
        self.does(Request::UnshelveAlarm { id }, cx);
    }

    pub fn mutes(&mut self, rule: String, muted: bool, cx: &mut Context<Self>) {
        self.does(Request::MuteRule { rule, muted }, cx);
    }

    fn closes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.details = None;
        self.table.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn head(&self, alarms: &[Alarm], stats: &AlarmStats, cx: &Context<Self>) -> Div {
        let (t, region) = (Theme::get(cx), Region::get(cx));
        let number = |n: usize| region.number(n as f64, 0);
        let waiting: Vec<u64> = alarms.iter().filter(|a| waits(a)).map(|a| a.id).collect();
        let words = format!("{} open · {} not acknowledged", number(alarms.len()), number(waiting.len()));
        let cut = (alarms.len() >= MOST && stats.open as usize > alarms.len()).then(|| {
            let words = format!(
                "The newest {} of {} open alarms are shown.",
                number(alarms.len()),
                number(stats.open as usize)
            );
            note("cut", Tone::Info, words, cx)
        });
        let label = format!("Acknowledge all ({})", number(waiting.len()));
        let all = (!waiting.is_empty()).then(|| {
            Button::new("acknowledge-all", Kind::Main, label)
                .off(self.does.now)
                .on_click(cx.listener(move |tab, _, _, cx| tab.acknowledges(waiting.clone(), cx)))
        });
        column(t.space.s2)
            .flex_none()
            .child(
                row(t.space.s3)
                    .min_h(px(32.0))
                    .child(said(t.text.body, words).flex_1().text_color(t.colors.text_muted))
                    .children(all),
            )
            .children(cut)
    }

    fn body(&self, (alarms, stats): (&Vec<Alarm>, &AlarmStats), wide: bool, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let unread = unread(&stats.not_read, cx);
        if alarms.is_empty() {
            let (id, title, more) = if stats.not_read.is_empty() {
                (
                    "no-alarms",
                    "No open alarms",
                    "When a rule fires, its alarm waits here until you acknowledge it.",
                )
            } else {
                (
                    "no-readable-alarms",
                    "No open alarm that could be read",
                    "There may be others: see the note above.",
                )
            };
            return column(t.space.s3)
                .size_full()
                .children(unread)
                .child(div().flex_1().min_h(px(0.0)).child(Instead::nothing(id, title, more)))
                .into_any_element();
        }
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
        let details = self.details.as_ref().map(|(details, _)| div().flex_none().child(details.clone()));
        let both = div().flex().flex_1().min_h(px(0.0)).gap(t.space.s3).child(table);
        let both = if wide {
            both.children(details.map(|d| d.w(px(DETAILS)).h_full()))
        } else {
            both.flex_col().children(details.map(|d| d.w_full().h(gpui::relative(0.5))))
        };
        column(t.space.s3)
            .size_full()
            .children(unread)
            .child(self.head(alarms, stats, cx))
            .child(both)
            .into_any_element()
    }
}

/// What of an earlier run could not be read: then the list may lack some alarms.
pub(super) fn unread(reasons: &[String], cx: &gpui::App) -> Option<gpui::Stateful<Div>> {
    (!reasons.is_empty()).then(|| note("alarms-unread", Tone::Warning, reasons.join(" "), cx))
}

impl Render for Active {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wide = f32::from(window.viewport_size().width) >= BESIDE;
        let t = *Theme::get(cx);
        let problem = self.does.problem.clone().map(|why| {
            let gone = cx.listener(|tab: &mut Self, _, _, cx| {
                tab.does.problem = None;
                cx.notify();
            });
            note("alarms-problem", Tone::Danger, why, cx).child(IconButton::new("dismiss", IconName::Close, "Dismiss").on_click(gone))
        });
        let says = self.says.clone().map(|words| note("alarm-over", Tone::Info, words, cx));
        let drawn = data::all((self.open.read(cx).asked.read(cx), self.stats.read(cx).asked.read(cx))).draw(
            "alarms",
            |both| self.body(both, wide, cx),
            cx,
        );
        column(t.space.s3)
            .size_full()
            .on_key_down(cx.listener(|tab, e: &KeyDownEvent, window, cx| {
                // The first Escape ends the details, and the keyboard goes back to the row.
                if e.keystroke.key == "escape" && tab.details.is_some() {
                    tab.closes(window, cx);
                    cx.stop_propagation();
                }
            }))
            .children(problem)
            .children(says)
            .child(div().flex_1().min_h(px(0.0)).child(drawn))
    }
}
