//! The open alarms, and beside them the details of one.

use super::asks::{acknowledging, changed, hears, shelving, Follows, Open, Stats, MOST};
use super::details::{Details, Wants};
use super::list::{columns, own_rules, List, FIRST};
use super::model::waits;
use crate::data::{self, changing, Asked};
use crate::pages::lines::answered;
use crate::pages::parts::{column, note, row, said, Tone};
use crate::pages::told::{Newer, Told};
use crate::pages::trouble;
use dyno_core::alarms::{Alarm, AlarmStats, ShelveFor};
use dyno_core::protocol::Request;
use dyno_core::settings::Settings;
use gpui::button::{Button, IconButton, Kind};
use gpui::component::IconName;
use gpui::number::Region;
use gpui::press::Still;
use gpui::table::{Event, Table};
use gpui::theme::Theme;
use gpui::{
    div, px, AnyElement, AnyWindowHandle, App, AppContext, Context, Div, Entity, Focusable, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Render, SharedString, Styled, Subscription, Window,
};
use paddock_desktop::state::Instead;
use std::collections::HashMap;

/// From this width of the window on the details stand beside the list, below that under it.
const BESIDE: f32 = 1_100.0;
const DETAILS: f32 = 340.0;

/// The tab.
pub(super) struct Active {
    open: Entity<Follows<Open>>,
    stats: Entity<Follows<Stats>>,
    pub(super) table: Entity<Table<List>>,
    details: Option<(Entity<Details>, Subscription)>,
    /// Notes that were begun and not added, by the number of their alarm.
    drafts: HashMap<u64, SharedString>,
    /// Why the last change didn't work.
    problem: Option<SharedString>,
    /// What the person should know: the alarm that they looked at is over.
    says: Option<SharedString>,
    settings: Entity<Told<Settings>>,
    window: AnyWindowHandle,
    _hears: [Subscription; 2],
    _sees: [[Subscription; 2]; 2],
}

impl Active {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let page = cx.weak_entity();
        let (open, stats) = (Follows::shared(Open, cx), Follows::shared(Stats, cx));
        let asked = open.read(cx).asked.clone();
        let table = cx.new(|cx| Table::new(List::new(page, asked), columns(), cx).sorted(FIRST));
        let settings = Told::<Settings>::kept(cx);
        let mut tab = Self {
            _hears: [
                cx.subscribe_in(&table, window, |tab, _, event: &Event<u64>, window, cx| {
                    if let Event::Selected(id) = event {
                        tab.wants(*id, window, cx);
                    }
                }),
                cx.subscribe(&settings, |tab: &mut Self, _, _: &Newer, cx| tab.came(cx)),
            ],
            settings,
            window: window.window_handle(),
            drafts: HashMap::new(),
            _sees: [hears(&open, Self::came, cx), hears(&stats, |_, _| {}, cx)],
            open,
            stats,
            table,
            details: None,
            problem: None,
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
        // A full list may leave out alarms that are open.
        let is_whole = alarms.len() < MOST;
        if is_whole {
            self.drafts.retain(|id, _| alarms.iter().any(|a| a.id == *id));
        }
        let own = own_rules(&self.settings, cx);
        self.table.update(cx, |table, cx| table.change(cx, |list| list.holds(alarms, own)));
        cx.notify();
        let Some((details, _)) = &self.details else { return };
        let (id, title) = details.read(cx).of();
        match self.alarm(id, cx) {
            Some(alarm) => details.clone().update(cx, |details, cx| details.hears(alarm, cx)),
            None if is_whole && !details.read(cx).draft(cx).trim().is_empty() => details.clone().update(cx, Details::ends),
            None => {
                self.says = Some(if is_whole {
                    format!("“{title}” is over and no longer in this list. It is in the history.").into()
                } else {
                    format!("“{title}” is no longer among the newest {MOST} open alarms.").into()
                });
                let (gone, table) = (details.clone(), self.table.clone());
                self.keeps_draft(cx);
                self.details = None;
                let window = self.window;
                cx.defer(move |cx| {
                    // conformance: dropped-error — the window is closed, and its keyboard with it
                    drop(window.update(cx, |_, window, cx| {
                        if gone.read(cx).focus.contains_focused(window, cx) {
                            table.focus_handle(cx).focus(window, cx);
                        }
                    }));
                });
            }
        }
        cx.notify();
    }

    /// Shows the details. The keyboard stays in the table.
    fn wants(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(alarm) = self.alarm(id, cx) else { return };
        self.says = None;
        if self.details.as_ref().is_none_or(|(details, _)| details.read(cx).of().0 != id) {
            self.keeps_draft(cx);
            let details = cx.new(|cx| Details::new(alarm, window, cx));
            if let Some(draft) = self.drafts.remove(&id) {
                let field = details.read(cx).typed.clone();
                field.update(cx, |field, cx| field.set_value(draft, window, cx));
            }
            let hears = cx.subscribe_in(&details, window, |tab, _, wants: &Wants, window, cx| match wants.clone() {
                Wants::Close => tab.closes(window, cx),
                Wants::Acknowledge(id) => tab.acknowledges(vec![id], cx),
                Wants::Shelve(id, until) => tab.shelves(id, until, cx),
                Wants::Unshelve(id) => tab.unshelves(id, cx),
                Wants::Mute(rule, muted) => tab.mutes(rule, muted, cx),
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

    /// The open alarms, which know what of them is being changed.
    fn asked<'a>(&self, cx: &'a App) -> &'a Entity<Asked<Open>> {
        &self.open.read(cx).asked
    }

    fn is_at_rest(&self, name: &str, cx: &App) -> bool {
        self.asked(cx).read(cx).is_at_rest(name)
    }

    /// Each click goes to the agent at once. Only what it changes is off until the list shows it.
    fn sends(&mut self, names: Vec<SharedString>, request: Request, cx: &mut Context<Self>) {
        self.problem = None;
        let asked = self.asked(cx).clone();
        let sent = data::act(request, changed, cx);
        let sent = changing::sends(&asked, names, sent, cx);
        cx.spawn(async move |tab, cx| {
            let outcome = sent.await;
            // conformance: dropped-error — the person left the page; the agent has done it or has refused it
            let _ = tab.update(cx, |tab: &mut Self, cx| {
                // A rule without an open alarm sends no news.
                tab.stats.update(cx, Follows::again);
                if let Some(why) = outcome.problem() {
                    tab.problem = Some(trouble::said(why).into());
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// A note that was begun is there again when the person comes back to its alarm.
    fn keeps_draft(&mut self, cx: &Context<Self>) {
        let Some((details, _)) = &self.details else { return };
        let (id, draft) = (details.read(cx).of().0, details.read(cx).draft(cx));
        if !draft.trim().is_empty() {
            self.drafts.insert(id, draft);
        }
    }

    /// Those that are being acknowledged already are left out.
    pub fn acknowledges(&mut self, mut ids: Vec<u64>, cx: &mut Context<Self>) {
        ids.retain(|id| self.is_at_rest(&acknowledging(*id), cx));
        if !ids.is_empty() {
            let names = ids.iter().copied().map(acknowledging).collect();
            self.sends(names, Request::AcknowledgeAlarms { ids }, cx);
        }
    }

    pub fn shelves(&mut self, id: u64, until: ShelveFor, cx: &mut Context<Self>) {
        self.turns(shelving(id), Request::ShelveAlarm { id, until }, cx);
    }

    pub fn unshelves(&mut self, id: u64, cx: &mut Context<Self>) {
        self.turns(shelving(id), Request::UnshelveAlarm { id }, cx);
    }

    pub fn mutes(&mut self, rule: String, muted: bool, cx: &mut Context<Self>) {
        self.turns(rule.clone().into(), Request::MuteRule { rule, muted }, cx);
    }

    fn turns(&mut self, name: SharedString, request: Request, cx: &mut Context<Self>) {
        if self.is_at_rest(&name, cx) {
            self.sends(vec![name], request, cx);
        }
    }

    fn closes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keeps_draft(cx);
        self.details = None;
        self.table.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn head(&self, alarms: &[Alarm], stats: &AlarmStats, cx: &Context<Self>) -> Div {
        let (t, region) = (Theme::get(cx), Region::get(cx));
        let number = |n: usize| region.number(n as f64, 0);
        let waiting: Vec<u64> = alarms.iter().filter(|a| waits(a)).map(|a| a.id).collect();
        // Of a full list only the statistics know how many there are. Of a whole one it is the list itself, which is as old as its rows.
        let is_cut = alarms.len() >= MOST && stats.open as usize > alarms.len();
        let (open, not_acknowledged) = if is_cut {
            (stats.open as usize, stats.unacknowledged as usize)
        } else {
            (alarms.len(), waiting.len())
        };
        let words = format!("{} open · {} not acknowledged", number(open), number(not_acknowledged));
        let cut = is_cut.then(|| {
            let words = format!(
                "The newest {} of {} open alarms are shown.",
                number(alarms.len()),
                number(stats.open as usize)
            );
            note("cut", Tone::Info, words, cx)
        });
        let which = if is_cut { "these" } else { "all" };
        let label = format!("Acknowledge {which} ({})", number(waiting.len()));
        let all = (!waiting.is_empty()).then(|| {
            Button::new("acknowledge-all", Kind::Main, label)
                .off(!waiting.iter().any(|id| self.is_at_rest(&acknowledging(*id), cx)))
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
            .child(self.head(alarms, stats, cx))
            .child(both)
            .into_any_element()
    }
}

/// Lines that come by themselves above things to click: they move nothing while a mouse button is down.
pub(super) fn lines(id: &'static str, lines: impl IntoIterator<Item = Option<gpui::Stateful<Div>>>, cx: &gpui::App) -> Still {
    let space = Theme::get(cx).space;
    let lines: Vec<_> = lines.into_iter().flatten().collect();
    let below = if lines.is_empty() { px(0.0) } else { space.s3 };
    Still::new(id, column(space.s2).flex_none().pb(below).children(lines))
}

/// What of an earlier run could not be read: then the list may lack some alarms.
pub(super) fn unread(reasons: &[String], cx: &gpui::App) -> Option<gpui::Stateful<Div>> {
    (!reasons.is_empty()).then(|| note("alarms-unread", Tone::Warning, reasons.join(" "), cx))
}

impl Render for Active {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wide = f32::from(window.viewport_size().width) >= BESIDE;
        let problem = self.problem.clone().map(|why| {
            let gone = cx.listener(|tab: &mut Self, _, _, cx| {
                tab.problem = None;
                cx.notify();
            });
            note("alarms-problem", Tone::Danger, why, cx).child(IconButton::new("dismiss", IconName::Close, "Dismiss").on_click(gone))
        });
        let says = self.says.clone().map(|words| note("alarm-over", Tone::Info, words, cx));
        let unread = answered(&self.stats.read(cx).asked, cx).and_then(|stats| unread(&stats.not_read, cx));
        let drawn = data::all((self.open.read(cx).asked.read(cx), self.stats.read(cx).asked.read(cx))).draw(
            "alarms",
            |both| self.body(both, wide, cx),
            cx,
        );
        column(px(0.0))
            .size_full()
            .on_key_down(cx.listener(|tab, e: &KeyDownEvent, window, cx| {
                // The first Escape ends the details, and the keyboard goes back to the row.
                if e.keystroke.key == "escape" && tab.details.is_some() {
                    tab.closes(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(lines("alarm-lines", [unread, problem, says], cx))
            .child(div().flex_1().min_h(px(0.0)).child(drawn))
    }
}
