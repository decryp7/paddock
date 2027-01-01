//! The page: its title, the card with what is unusual, and the board.

use super::facts::Topic;
use super::keeper::AtTheAgent;
use super::model::{self, Tone, Usual};
use super::options;
use super::source::{again, Source};
use super::tiles::{ink, sign, Charts, DynoTiles, CPU_VIEW};
use crate::data::{self, Asker};
use crate::pages;
use crate::pages::earlier::Earlier;
use crate::pages::parts::{column, row, text};
use crate::pages::words::Short;
use dyno_core::widgets::DynoSurface;
use gpui::button::{Button, Kind};
use gpui::component::Icon;
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::tip::tip;
use gpui::{
    div, px, App, AppContext, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, Window,
};
use jiff::tz::TimeZone;
use paddock_desktop::board::{Board, InView, Options};
use paddock_desktop::layout;
use paddock_widgets::PlacementId;

/// The dashboard.
pub struct Dashboard {
    source: Entity<Source>,
    board: Entity<Board<DynoTiles>>,
    earlier: Entity<Earlier>,
    zone: TimeZone,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the tests look into the charts; the widgets hold them")
    )]
    pub(super) charts: Charts,
    /// The widgets that were in view when the board was drawn last.
    seen: Vec<PlacementId>,
    _asker: Asker,
    _hears: [Subscription; 5],
}

impl Dashboard {
    /// It watches the readings as long as it is there.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::in_zone(TimeZone::system(), window, cx)
    }

    /// The same with the times of this zone.
    pub fn in_zone(zone: TimeZone, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let charts = Charts::default();
        let source = cx.new(Source::new);
        let each = layout::remembered(CPU_VIEW, cx).and_then(|v| v.get("each")?.as_bool());
        source.update(cx, |source, _| source.known.chosen.each_core = each.unwrap_or(false));
        let tiles = DynoTiles::new(source.clone(), zone.clone(), charts.clone());
        let board = cx.new(|cx| Board::new(AtTheAgent, tiles, cx).in_zone(zone.clone()).with_edit_outside());
        let link = data::link(cx).clone();
        let hears = [
            cx.subscribe(&board, |page, _, InView(ids): &InView, cx| {
                page.seen.clone_from(ids);
                page.sees(cx);
            }),
            cx.subscribe_in(&board, window, |_, board, Options(id): &Options, window, cx| {
                options::show(board.clone(), id.clone(), window, cx);
            }),
            // A widget can't ask the board while it is drawn.
            cx.observe(&board, |page, board, cx| {
                let arranging = board.read(cx).is_editing();
                page.source.update(cx, |source, _| source.known.arranging = arranging);
                // The same place can hold another value now.
                page.sees(cx);
                // The button "Edit layout" stands in the title.
                cx.notify();
            }),
            cx.subscribe(&link, |page, _, surface: &DynoSurface, cx| {
                if *surface == DynoSurface::Dashboard {
                    page.board.update(cx, |board, cx| board.reload(cx));
                }
            }),
            cx.observe(&source, |page, _, cx| {
                page.board.update(cx, |_, cx| cx.notify());
                cx.notify();
            }),
        ];
        Self {
            source,
            board,
            earlier: cx.new(Earlier::line),
            zone,
            charts,
            seen: Vec::new(),
            // Another agent may have another arrangement.
            _asker: Asker::new(cx, |page: &mut Self, cx| page.board.update(cx, |board, cx| board.reload(cx))),
            _hears: hears,
        }
    }

    /// Asks for what the widgets in view show.
    fn sees(&mut self, cx: &mut Context<Self>) {
        let board = self.board.read(cx);
        let widgets: Vec<_> = self.seen.iter().filter_map(|id| board.widget(id).cloned()).collect();
        self.source.update(cx, |source, cx| source.sees(widgets.iter(), cx));
    }

    /// Reads the history of the chosen range again, unless that is on its way.
    pub(crate) fn renews_the_history(&mut self, cx: &mut Context<Self>) {
        if !self.source.read(cx).known.is_asking(Topic::History) {
            again(&self.source, &[Topic::History], cx);
        }
    }

    fn is_usual(&self, cx: &App) -> Option<Usual> {
        let shows = data::all(&self.source.read(cx).known.usual)
            .shows(&data::standing(cx))
            .map(|v| &**v);
        model::is_usual(shows, &self.zone, Region::get(cx))
    }

    #[cfg(test)]
    pub(super) fn board(&self) -> &Entity<Board<DynoTiles>> {
        &self.board
    }

    #[cfg(test)]
    pub(super) fn source(&self) -> &Entity<Source> {
        &self.source
    }

    /// What is measured now and is unusual at this time of the week.
    fn unusual(items: Vec<model::Unusual>, cx: &App) -> Div {
        let t = Theme::get(cx);
        let quiet = || text(t.text.label).text_color(t.colors.text_muted);
        let one = |(n, item): (usize, model::Unusual)| {
            let tone = if item.strong { Tone::Warning } else { Tone::Info };
            let words = div()
                .min_w(px(0.0))
                .child(item.title)
                .child(quiet().debug_selector(move || format!("unusual-more-{n}")).child(item.more));
            row(t.space.s2)
                .id(("unusual", n))
                .debug_selector(move || format!("unusual-{n}"))
                .flex_1()
                .min_w(px(240.0))
                .items_start()
                .child(Icon::new(sign(tone)).size(px(16.0)).flex_none().text_color(ink(tone, t)))
                .child(words)
                .tooltip(tip(item.why))
        };
        let items = div()
            .flex()
            .flex_wrap()
            .gap(t.space.s4)
            .children(items.into_iter().enumerate().map(one));
        column(t.space.s2)
            .debug_selector(|| "is-usual".into())
            .p(t.density.card_padding)
            .rounded(t.radius.card)
            .border_1()
            .border_color(t.colors.hairline)
            .bg(t.colors.surface_1)
            .child(quiet().font_weight(FontWeight::MEDIUM).child("Is this normal?"))
            .child(items)
    }
}

impl Render for Dashboard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        // Without a reading nothing is there that can be arranged.
        let is_there = {
            let now = &self.source.read(cx).known.now;
            data::all(now).shows(&data::standing(cx)).however_old().is_some()
        };
        let edit = self.board.update(cx, |board, cx| board.edit_button(cx)).filter(|_| is_there);
        let now = &self.source.read(cx).known.now;
        let (line, unusual) = match self.is_usual(cx) {
            Some(Usual::Line(line)) => (Some(line), None),
            Some(Usual::Unusual(items)) => (None, Some(items)),
            None => (None, None),
        };
        let about = model::about(data::all(now).shows(&data::standing(cx)), Region::get(cx)).map(|about| {
            let own = row(t.space.s1)
                .debug_selector(|| "own-cost".into())
                .flex_none()
                .child("Dyno:")
                .child(about.cpu.draw("own-cpu", cx))
                .child("CPU,")
                .child(about.memory.draw("own-memory", cx))
                .child("memory.");
            let on = match about.on {
                Short::Says(time) => div().child(format!("On for {time}.")),
                unknown => row(t.space.s1).child("On for").child(unknown.draw("on-for", cx)),
            };
            [on.debug_selector(|| "on-since".into()).flex_none(), own]
        });
        let about = text(t.text.label)
            .text_color(t.colors.text_muted)
            .flex()
            .flex_wrap()
            .gap_x(t.space.s1)
            .children(about.into_iter().flatten())
            .children(line.map(|line| div().min_w(px(0.0)).child(line)));
        let title = div()
            .flex_1()
            .min_w(px(0.0))
            .child(text(t.text.title).font_weight(FontWeight::SEMIBOLD).child("Dashboard"))
            .child(about);
        let processes = Button::new("open-processes", Kind::Ordinary, "Open Processes").on_click(|_, _, cx| pages::go("processes", cx));
        let board = |_: &_| {
            column(t.space.s4)
                .size_full()
                .children(unusual.map(|items| Self::unusual(items, cx)))
                .child(div().flex_1().min_h(px(0.0)).child(self.board.clone()))
        };
        column(t.space.s4)
            .size_full()
            .p(t.space.s6)
            .child(row(t.space.s4).child(title).child(processes).children(edit))
            .child(self.earlier.clone())
            .child(div().flex_1().min_h(px(0.0)).child(now.draw("readings", board, cx)))
    }
}
