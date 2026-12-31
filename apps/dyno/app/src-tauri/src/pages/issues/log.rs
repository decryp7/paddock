//! What the system logged: how steady the computer was, which programs had trouble, and every issue under its day.

use super::asks::Days;
use super::list::{dot, issue_columns, Issues, Key};
use super::model::{self, Look, Score};
use crate::data::{self, Asked};
use crate::pages::lines::{answered, fixed, hears, list, number, wide, words, Holds, List};
use crate::pages::parts::{card, column, note, row, said, text, title, Tone};
use crate::pages::words::moment;
use dyno_core::issues::{Issue, IssuesOverview, Known};
use dyno_core::time::{Timestamp, DAY};
use gpui::button::{Button, IconButton, Kind};
use gpui::chart::{Axis, Chart, Data, Measure, Scale};
use gpui::component::input::{InputEvent, InputState};
use gpui::component::scroll::ScrollableElement;
use gpui::component::IconName;
use gpui::field::Field;
use gpui::number::Region;
use gpui::press;
use gpui::select::selectable;
use gpui::table::{Event, Table};
use gpui::theme::Theme;
use gpui::{
    div, px, AnyElement, AppContext, ClipboardItem, Context, Div, Entity, Focusable, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
};
use jiff::tz::TimeZone;
use paddock_desktop::state::Instead;

/// So many programs are named.
const APPS: usize = 5;
/// From this width of the window on the details stand beside the list, below that under it.
const BESIDE: f32 = 1_100.0;
const DETAILS: f32 = 340.0;
/// The list is at least so high. In a low window the page scrolls.
const LEAST: f32 = 300.0;

/// The tab.
pub(super) struct Log {
    read: Entity<Asked<Days>>,
    pub(super) table: Entity<Table<Issues>>,
    pub(super) apps: List,
    pub(super) kinds: List,
    search: Entity<InputState>,
    /// The issue whose details are open. What was logged doesn't change, so it stays when the list moves on.
    shown: Option<Issue>,
    /// How far the page is scrolled.
    place: ScrollHandle,
    pub(super) axis: Entity<Axis>,
    /// From when to when the chart goes.
    days: Option<(i64, i64)>,
    chart: Entity<Chart>,
    _hears: [Subscription; 4],
    _sees: [Subscription; 2],
}

impl Log {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let read = Asked::<Days>::kept(cx);
        let page = cx.weak_entity();
        let table = cx.new(|cx| Table::new(Issues::new(page), issue_columns(), cx));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let many = || fixed("many", "Issues", 80.0).number().always();
        let apps = vec![
            wide("app", "App", 1.0).always(),
            many(),
            fixed("latest", "Latest", 170.0).from_width(420.0),
        ];
        let kinds = vec![wide("kind", "Kind", 1.0).always(), many()];
        let apps = list(apps, None, "No issue names a program.", cx);
        let kinds = list(kinds, None, "", cx);
        let axis = cx.new(|_| Axis::new(0, DAY));
        let chart = cx.new(|cx| {
            Chart::new("Stability per day", axis.clone(), cx)
                .scale(Scale::Zero(Some(100.0)))
                .measure(Measure::unit("of 100"))
        });
        let mut tab = Self {
            _hears: [
                cx.subscribe_in(&table, window, |tab, _, event: &Event<Key>, window, cx| {
                    let (id, is_opened) = match event {
                        Event::Selected(Key::Issue(id)) => (id, false),
                        Event::Opened(Key::Issue(id)) => (id, true),
                        _ => return,
                    };
                    tab.shows(id, cx);
                    // Whoever goes through the list with the arrow keys keeps it where it is.
                    if is_opened || !window.last_input_was_keyboard() {
                        press::after(tab, window, cx, Self::brings_in_sight);
                    }
                }),
                cx.subscribe(&apps, |tab, _, event: &Event<_>, cx| {
                    if let Event::Selected((_, Some(line))) = event {
                        tab.chooses_app(*line, cx);
                    }
                }),
                cx.subscribe(&kinds, |tab, _, event: &Event<_>, cx| {
                    if let Event::Selected((_, Some(line))) = event {
                        tab.chooses_kind(*line, cx);
                    }
                }),
                cx.subscribe(&search, |tab, search, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        let words = search.read(cx).value().to_string();
                        tab.looks(|look| look.search.clone_from(&words), cx);
                    }
                }),
            ],
            _sees: hears(&read, Self::sees, cx),
            read,
            table,
            apps,
            kinds,
            search,
            shown: None,
            place: ScrollHandle::new(),
            axis,
            days: None,
            chart,
        };
        tab.sees(cx);
        tab
    }

    fn look<'a>(&self, cx: &'a gpui::App) -> &'a Look {
        &self.table.read(cx).rows().look
    }

    /// The person wants to see only some of the issues, or all again.
    pub(super) fn looks(&mut self, change: impl Fn(&mut Look), cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| table.change(cx, |rows| rows.looks(change)));
        self.marks(cx);
        cx.notify();
    }

    /// Only the issues of the program. "Clear filter" shows all again.
    fn chooses_app(&mut self, line: usize, cx: &mut Context<Self>) {
        let app = answered(&self.read, cx)
            .and_then(|read| read.apps.get(line))
            .map(|app| app.name.clone());
        self.looks(|look| look.app.clone_from(&app), cx);
    }

    fn chooses_kind(&mut self, line: usize, cx: &mut Context<Self>) {
        let kind = answered(&self.read, cx).and_then(|read| read.kinds.get(line)).map(|kind| kind.kind);
        self.looks(|look| look.kind = kind, cx);
    }

    /// The chosen program and the chosen kind are the marked rows.
    fn marks(&self, cx: &mut Context<Self>) {
        let look = self.look(cx).clone();
        let Some(read) = answered(&self.read, cx) else { return };
        let app = read.apps.iter().take(APPS).position(|app| look.app.as_ref() == Some(&app.name));
        let kind = read.kinds.iter().position(|kind| look.kind == Some(kind.kind));
        for (list, line) in [(&self.apps, app), (&self.kinds, kind)] {
            let key = line.map(|line| (0, Some(line)));
            if list.read(cx).selected() != key.as_ref() {
                list.update(cx, |list, cx| list.select(key, cx));
            }
        }
    }

    fn sees(&mut self, cx: &mut Context<Self>) {
        let Some(read) = answered(&self.read, cx).cloned() else { return };
        let (zone, region) = (TimeZone::system(), Region::get(cx));
        let many = |n: u32| number(n.into(), |n| region.number(n, 0));
        let apps = read.apps.iter().take(APPS).map(|app| {
            let latest = moment(app.last, read.to, &zone, region);
            vec![words(app.name.clone()), many(app.count), words(latest)]
        });
        let kinds = read.kinds.iter().map(|kind| vec![words(kind.kind.label()), many(kind.count)]);
        let (apps, kinds) = (apps.collect(), kinds.collect());
        self.apps.holds_lines(apps, cx);
        self.kinds.holds_lines(kinds, cx);
        let lines = Data::Lines(model::columns(&read));
        self.chart.update(cx, |chart, cx| chart.set(lines, cx));
        let first = read.daily.first().map_or(read.from.millis(), |day| day.day.millis());
        let last = read.daily.last().map_or(read.to.millis(), |day| day.day.millis() + DAY);
        // Whoever looks closer at some of the days goes on with that until the days are others.
        if self.days.replace((first, last)) != Some((first, last)) {
            self.axis.update(cx, |axis, cx| {
                axis.set_whole(first, last);
                axis.show_whole();
                cx.notify();
            });
        }
        let is_cut = model::is_cut(&read);
        self.table
            .update(cx, |table, cx| table.change(cx, |rows| rows.holds(read.issues, is_cut)));
        self.marks(cx);
        cx.notify();
    }

    fn shows(&mut self, id: &str, cx: &mut Context<Self>) {
        let issue = self.table.read(cx).rows().issue(id).cloned();
        if issue.is_some() {
            self.shown = issue;
            cx.notify();
        }
    }

    /// Below the list the details can be out of sight. The list and they end the page, so at its end both are seen.
    fn brings_in_sight(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !is_wide(window) {
            self.place.scroll_to_bottom();
            cx.notify();
        }
    }

    fn closes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = None;
        self.table.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn clears(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| search.set_value("", window, cx));
        self.looks(|look| *look = Look::default(), cx);
    }

    /// The days that can be chosen, and how old what stands below is.
    fn bar(&self, read: &IssuesOverview, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let chosen = self.read.read(cx).chosen().map(|days| days.0);
        let ranges = Days::ALL.map(|(days, name)| {
            let read = self.read.clone();
            Button::new(("range", days as usize), Kind::Ordinary, name)
                .chosen(chosen == Some(days))
                .on_click(move |_, _, cx| read.update(cx, |read, cx| read.ask(Days(days), cx)))
        });
        let logs = model::logs(read, data::standing(cx).time(), Region::get(cx));
        row(t.space.s2)
            .flex_none()
            .flex_wrap()
            .children(ranges)
            .child(div().flex_1())
            .child(said(t.text.label, logs).text_color(t.colors.text_muted))
    }

    fn steady(&self, read: &IssuesOverview, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let quiet = |words: String| said(t.text.label, words).text_color(t.colors.text_muted);
        let (score, means) = match model::score(read) {
            Score::Is(score, means) => (score, means),
            Score::NotKnown(why) => ("Not known".into(), why.into()),
        };
        let about = column(t.space.s2)
            .w(px(240.0))
            .flex_none()
            .child(quiet("Stability today".into()))
            .child(
                column(t.space.s0)
                    .child(said(t.text.title, score).font_weight(FontWeight::SEMIBOLD))
                    .child(said(t.text.body, means)),
            )
            .children(model::trend(read, Region::get(cx)).map(quiet))
            .children(model::days_missed(read).map(quiet));
        // A chart without a column says nothing.
        let any = read.daily.iter().any(|day| day.known != Known::Nothing);
        let chart = any.then(|| div().flex_1().min_w(px(260.0)).h(px(150.0)).child(self.chart.clone()));
        card(cx)
            .flex_none()
            .child(row(t.space.s4).items_start().flex_wrap().child(about).children(chart))
    }

    fn most(&self, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let part = |id: &'static str, name: &'static str, list: &List| {
            let high = list.read(cx).whole_height(cx);
            column(t.space.s1)
                .debug_selector(move || id.into())
                .flex_1()
                .min_w(px(260.0))
                .child(title(name, cx))
                .child(div().h(high).flex_none().child(list.clone()))
        };
        row(t.space.s4)
            .flex_none()
            .items_start()
            .flex_wrap()
            .child(part("most-apps", "Programs with the most issues", &self.apps))
            .child(part("most-kinds", "What happened", &self.kinds))
    }

    fn all(&self, read: &IssuesOverview, wide: bool, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let look = self.look(cx);
        let clear = look.is_narrowed().then(|| {
            Button::new("clear-filter", Kind::Quiet, "Clear filter").on_click(cx.listener(|tab, _, window, cx| tab.clears(window, cx)))
        });
        let quiet = |words: String| said(t.text.label, words).text_color(t.colors.text_muted);
        let search = Field::text("search-issues", "", &self.search, cx).on(t.colors.bg);
        let head = row(t.space.s3)
            .flex_none()
            .flex_wrap()
            .child(title("All issues", cx))
            .child(div().w(px(240.0)).child(search))
            .children(look.words().map(quiet))
            .children(clear)
            .child(div().flex_1())
            .children(model::cut(read, Region::get(cx)).map(quiet));
        let inside = if self.table.read(cx).rows().is_empty() {
            let (id, title, more) = model::empty(read, look, Region::get(cx));
            Instead::nothing(id, title, more).into_any_element()
        } else {
            self.table.clone().into_any_element()
        };
        let details = self.shown.as_ref().map(|issue| self.details(issue, cx));
        column(t.space.s2)
            .flex_1()
            .min_h(px(LEAST))
            .child(head)
            .child(beside(inside, details, wide, cx))
    }

    fn details(&self, issue: &Issue, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let (now, zone, region) = (data::standing(cx).time(), TimeZone::system(), Region::get(cx));
        let facts = [
            // With its date, also today's.
            ("When", Some(moment(issue.at, Timestamp(0), &zone, region))),
            ("Kind", Some(issue.kind.label().to_owned())),
            ("Severity", Some(model::severity(issue.severity).to_owned())),
            ("App", (!issue.app.is_empty()).then(|| issue.app.clone())),
            ("Read from", Some(issue.source.label().to_owned())),
        ];
        let facts = facts.into_iter().filter_map(|(name, words)| Some(fact(name, words?, cx)));
        let words = model::copied(issue, now, &zone, region);
        let copy = Button::new("copy-shown-issue", Kind::Ordinary, "Copy")
            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(words.clone())));
        let (about, text_for) = (
            SharedString::from(model::about(issue).to_owned()),
            SharedString::from(model::searched(issue)),
        );
        let web = Button::new("search-shown-issue", Kind::Quiet, "Search the web…")
            .on_click(move |_, window, cx| crate::dialogs::search_the_web_for(about.clone(), text_for.clone(), window, cx));
        let only = (!issue.app.is_empty()).then(|| {
            let app = issue.app.clone();
            Button::new("only-shown-app", Kind::Quiet, "Only this app")
                .on_click(cx.listener(move |tab, _, _, cx| tab.looks(|look| look.app = Some(app.clone()), cx)))
        });
        let evidence = if issue.evidence.is_empty() {
            said(t.text.body, "Nothing more than the title.")
        } else {
            text(t.text.body).child(selectable("evidence", issue.evidence.clone()))
        };
        panel(
            Some(dot(issue.severity, cx)),
            issue.title.clone(),
            cx.listener(|tab, _, window, cx| tab.closes(window, cx)),
            column(t.space.s3)
                .child(column(t.space.s1).children(facts))
                .child(row(t.space.s2).flex_wrap().child(copy).child(web).children(only))
                .child(title("What the system said", cx))
                .child(evidence),
            cx,
        )
    }

    fn view(&self, read: &IssuesOverview, wide: bool, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let gaps = model::gaps(&read.sources);
        // Before the first read the score says so already.
        let gaps = (!gaps.is_empty() && read.scanned_at.is_some()).then(|| note("logs-not-read", Tone::Warning, gaps.join(" "), cx));
        let most = (!read.issues.is_empty()).then(|| self.most(cx));
        column(t.space.s3)
            .id("issues-all")
            .debug_selector(|| "issues-all".into())
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.place)
            .child(self.bar(read, cx))
            .children(gaps)
            .child(self.steady(read, cx))
            .children(most)
            .child(self.all(read, wide, cx))
            .into_any_element()
    }
}

/// Whether the details have room beside the list.
pub(super) fn is_wide(window: &Window) -> bool {
    f32::from(window.viewport_size().width) >= BESIDE
}

/// A list in its frame, and the details beside it or below.
pub(super) fn beside(list: AnyElement, details: Option<AnyElement>, wide: bool, cx: &gpui::App) -> Div {
    let t = Theme::get(cx);
    let list = div()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .rounded(t.radius.card)
        .overflow_hidden()
        .border_1()
        .border_color(t.colors.hairline)
        .bg(t.colors.surface_1)
        .child(list);
    let details = details.map(|details| div().flex_none().child(details));
    let both = div().flex().flex_1().min_h(px(0.0)).gap(t.space.s3).child(list);
    if wide {
        both.children(details.map(|d| d.w(px(DETAILS)).h_full()))
    } else {
        both.flex_col().children(details.map(|d| d.w_full().h(gpui::relative(0.5))))
    }
}

/// A line of the details.
pub(super) fn fact(name: &'static str, words: impl Into<SharedString>, cx: &gpui::App) -> Div {
    let t = Theme::get(cx);
    let name = text(t.text.label)
        .flex_none()
        .w(px(88.0))
        .text_color(t.colors.text_muted)
        .child(name);
    row(t.space.s3)
        .items_start()
        .child(name)
        .child(said(t.text.body, words).flex_1().min_w(px(0.0)))
}

/// The details of a row, with the button that closes them.
pub(super) fn panel(
    before: Option<Div>,
    name: impl Into<SharedString>,
    closes: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    inside: Div,
    cx: &gpui::App,
) -> AnyElement {
    let t = Theme::get(cx);
    let name = said(t.text.subtitle, name)
        .flex_1()
        .min_w(px(0.0))
        .font_weight(FontWeight::SEMIBOLD);
    let close = IconButton::new("close-details", IconName::Close, "Close details").on_click(closes);
    let head = row(t.space.s2).children(before).child(name).child(close);
    let inside = column(t.space.s3).p(t.space.s4).child(head).child(inside);
    div()
        .size_full()
        .rounded(t.radius.card)
        .border_1()
        .border_color(t.colors.hairline)
        .bg(t.colors.surface_1)
        .overflow_hidden()
        .child(div().size_full().overflow_y_scrollbar().child(inside))
        .into_any_element()
}

impl Render for Log {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wide = is_wide(window);
        let escape = cx.listener(|tab: &mut Self, e: &KeyDownEvent, window, cx| {
            // The first Escape ends the details, and the keyboard goes back to the row.
            if e.keystroke.key == "escape" && tab.shown.is_some() {
                tab.closes(window, cx);
                cx.stop_propagation();
            }
        });
        let drawn = self.read.read(cx).draw("issues-read", |read| self.view(read, wide, cx), cx);
        div().size_full().flex().flex_col().on_key_down(escape).child(drawn)
    }
}
