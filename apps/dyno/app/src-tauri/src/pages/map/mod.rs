//! Where in the world the connections go: a map, and the same numbers as a table.

mod draw;
mod geometry;
mod list;
mod model;
#[cfg(test)]
mod tests;
mod world;

use super::lines::{answered, hears};
use super::network;
use super::parts::{card, column, heading, note, row, said, Tone};
use crate::data::{Asked, Counts, From, How, Question};
use crate::pages;
use draw::{Drawn, Fit, Land};
use dyno_core::geo::GeoSummary;
use dyno_core::protocol::{Reply, Request};
use gpui::button::{focus_ring, Button, Kind};
use gpui::number::Region;
use gpui::prelude::FluentBuilder;
use gpui::table::{Event, Table};
use gpui::theme::Theme;
use gpui::{
    canvas, div, px, AnyElement, App, AppContext, Bounds, Context, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, Point, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window,
};
use list::{Countries, List};
use model::{Scene, STEPS};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// So often the page asks while it is open. The first question may make the agent fetch the location databases, so no other page asks it.
const EACH: Duration = Duration::from_secs(3);

/// The map and the table are never lower than this. In a low window the page scrolls instead.
const LEAST: f32 = 260.0;

/// The room that the words beside a country have.
const TIP: (f32, f32) = (260.0, 120.0);

/// Where do the connections go?
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Where;

impl Question for Where {
    type Answer = GeoSummary;
    const COUNTS: Counts = Counts::each(EACH);

    fn how(&self) -> How<GeoSummary> {
        How::Ask(Request::GeoSummary, |reply| match reply {
            Reply::Geo(summary) => Some(*summary),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "the map".into()
    }

    fn from(_: &GeoSummary) -> From {
        From::Asked
    }
}

/// The page.
pub struct Map {
    read: Entity<Asked<Where>>,
    scene: Rc<Scene>,
    land: Rc<Land>,
    /// The world in pixels, for the room it had last.
    drawn: Rc<RefCell<Option<Drawn>>>,
    area: Rc<Cell<Bounds<Pixels>>>,
    /// The codes of the countries that the pointer is at, and that the keys chose.
    pointed: Option<String>,
    chosen: Option<String>,
    focus: FocusHandle,
    as_table: bool,
    table: Entity<List>,
    _table: Subscription,
    _asks: Task<()>,
    _hears: [Subscription; 2],
}

impl Map {
    /// It asks as long as it is there.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let read = Asked::<Where>::kept(cx);
        read.update(cx, |read, cx| {
            read.again_quietly(cx);
            read.first(Where, cx);
        });
        let table = cx.new(|cx| {
            Table::new(Countries::new(), list::columns(), cx)
                .sorted(list::FIRST)
                .empty("Dyno sees no connection to a public address that it can place.")
        });
        let mut page = Self {
            _table: cx.subscribe(&table, |_, _, event: &Event<String>, cx| {
                if let Event::Opened(code) = event {
                    network::show_country(code, cx);
                }
            }),
            table,
            scene: Rc::default(),
            land: Rc::new(Land::new(0.0)),
            drawn: Rc::default(),
            area: Rc::default(),
            pointed: None,
            chosen: None,
            focus: cx.focus_handle(),
            as_table: false,
            _hears: hears(&read, Self::sees, cx),
            read,
            _asks: cx.spawn(async move |page, cx| loop {
                cx.background_executor().timer(EACH).await;
                // It fails when the page was left.
                if page
                    .update(cx, |page: &mut Self, cx| page.read.update(cx, Asked::again_quietly))
                    .is_err()
                {
                    return;
                }
            }),
        };
        page.sees(cx);
        page
    }

    fn sees(&mut self, cx: &mut Context<Self>) {
        let Some(read) = answered(&self.read, cx) else { return };
        let scene = Scene::new(read);
        let countries = read.countries.clone();
        if scene.middle != self.land.middle {
            self.land = Rc::new(Land::new(scene.middle));
        }
        self.scene = Rc::new(scene);
        self.table
            .update(cx, |table, cx| table.change(cx, |rows: &mut Countries| rows.holds(&countries)));
        cx.notify();
    }

    /// The country that is pointed at, else the chosen one.
    fn marked(&self) -> Option<usize> {
        let code = self.pointed.as_ref().or(self.chosen.as_ref())?;
        self.scene.spots.iter().position(|spot| spot.code == *code)
    }

    fn spot_at(&self, at: Point<Pixels>) -> Option<String> {
        let i = self.land.spot_at(&self.scene, &Fit::new(self.area.get()), at)?;
        Some(self.scene.spots[i].code.clone())
    }

    fn moves(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.spot_at(event.position);
        if now != self.pointed {
            self.pointed = now;
            cx.notify();
        }
    }

    fn clicks(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if let Some(code) = self.spot_at(event.position) {
            network::show_country(&code, cx);
        }
    }

    /// The arrows go through the countries, the busiest first; Enter shows the connections of the chosen one.
    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let last = self.scene.spots.len().checked_sub(1);
        let (Some(last), false) = (last, event.keystroke.modifiers.modified()) else {
            return;
        };
        let now = self
            .chosen
            .as_ref()
            .and_then(|code| self.scene.spots.iter().position(|s| s.code == *code));
        let to = match event.keystroke.key.as_str() {
            "right" | "down" => now.map_or(0, |now| (now + 1).min(last)),
            "left" | "up" => now.map_or(0, |now| now.saturating_sub(1)),
            "home" => 0,
            "end" => last,
            "enter" | "space" => {
                if let Some(code) = &self.chosen {
                    network::show_country(code, cx);
                }
                return cx.stop_propagation();
            }
            _ => return,
        };
        cx.stop_propagation();
        self.chosen = Some(self.scene.spots[to].code.clone());
        self.pointed = None;
        cx.notify();
    }

    fn picture(&self, of: &GeoSummary, window: &Window, cx: &Context<Self>) -> AnyElement {
        let (area, land, scene, drawn) = (self.area.clone(), self.land.clone(), self.scene.clone(), self.drawn.clone());
        let (counts, marked) = (of.countries.clone(), self.marked());
        let picture = canvas(
            move |bounds, _, _| area.set(bounds),
            move |bounds, (), window, cx| {
                let (mut drawn, fit) = (drawn.borrow_mut(), Fit::new(bounds));
                let world = match drawn.take().filter(|world| world.is_of(&land, fit)) {
                    Some(world) => world,
                    None => Drawn::new(land, fit),
                };
                draw::map(&world, &scene, &counts, marked, window, cx);
                *drawn = Some(world);
            },
        );
        let points = self.pointed.is_some();
        div()
            .id("world")
            .debug_selector(|| "world".into())
            .track_focus(&self.focus)
            .tab_index(0)
            .relative()
            .flex_1()
            .min_h(px(LEAST))
            .when(points, |d| d.cursor_pointer())
            .on_key_down(cx.listener(Self::key))
            .on_mouse_move(cx.listener(Self::moves))
            .on_hover(cx.listener(|page, on: &bool, _, cx| {
                if !on && page.pointed.take().is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::clicks))
            .child(picture.absolute().size_full())
            .children(marked.map(|i| self.tip(of, i, cx)))
            .children(focus_ring(&self.focus, px(-2.0), window, cx))
            .into_any_element()
    }

    /// What is known about a country, beside its dot.
    fn tip(&self, of: &GeoSummary, spot: usize, cx: &App) -> impl IntoElement + use<> {
        let t = Theme::get(cx);
        let (spot, area) = (&self.scene.spots[spot], self.area.get());
        let at = Fit::new(area).at(spot.at) - area.origin;
        let (width, height) = TIP;
        let left = at.x.min(area.size.width - px(width)).max(px(0.0));
        let below = at.y + px(16.0);
        let top = if below + px(height) > area.size.height {
            at.y - px(height)
        } else {
            below
        };
        let country = of.countries.iter().find(|c| c.code == spot.code);
        let lines = country.map(|c| model::about(c, Region::get(cx))).unwrap_or_default();
        let name = country.map_or(&spot.code, |c| &c.name).clone();
        let quiet = |words| said(t.text.caption, words).text_color(t.colors.text_muted);
        column(px(2.0))
            .debug_selector(|| "country-tip".into())
            .absolute()
            .left(left)
            .top(top.max(px(0.0)))
            .max_w(px(width))
            .px(t.space.s3)
            .py(t.space.s2)
            .rounded(t.radius.input)
            .border_1()
            .border_color(t.colors.border_strong)
            .bg(t.colors.surface_1)
            .child(said(t.text.body, name).font_weight(FontWeight::SEMIBOLD))
            .children(lines.into_iter().map(quiet))
    }

    fn legend(cx: &App) -> impl IntoElement + use<> {
        let t = Theme::get(cx);
        let shades = draw::shades(t);
        let steps = STEPS.iter().zip(shades).enumerate().map(|(step, ((_, words), shade))| {
            let dot = div().size(px(model::radius(step) * 2.0)).rounded_full().bg(t.colors.text);
            let dot = dot.border_1().border_color(t.colors.surface_1);
            let key = div()
                .w(px(26.0))
                .h(px(18.0))
                .rounded(px(3.0))
                .border_1()
                .border_color(t.colors.border_strong)
                .bg(shade)
                .flex()
                .items_center()
                .justify_center()
                .child(dot);
            row(t.space.s1).flex_none().child(key).child(said(t.text.caption, *words))
        });
        row(t.space.s3)
            .flex_none()
            .flex_wrap()
            .text_color(t.colors.text_muted)
            .child(said(t.text.caption, "Shade and dot: connections in each country"))
            .child(row(t.space.s3).flex_none().children(steps))
    }

    fn view(&self, of: &GeoSummary, window: &Window, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let region = Region::get(cx);
        let quiet = |words: String| said(t.text.caption, words).flex_none().text_color(t.colors.text_muted);
        let button = |id: &'static str, label: &'static str, table: bool| {
            Button::new(id, Kind::Ordinary, label)
                .chosen(self.as_table == table)
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.as_table = table;
                    cx.notify();
                }))
        };
        let bar = row(t.space.s3)
            .flex_none()
            .flex_wrap()
            .child(
                row(t.space.s1)
                    .child(button("as-map", "Map", false))
                    .child(button("as-table", "Table", true)),
            )
            .child(quiet(model::home(of)));
        let missing = (!of.database_on).then(|| {
            let words =
                "There is no location database yet, so no address has a place on the map. Dyno downloads it when you open this page, \
                         unless you have switched that off. The page of the IP lists shows the switch, and why a download failed.";
            let open = Button::new("open-lists", Kind::Ordinary, "Open IP lists").on_click(|_, _, cx| pages::go("lists", cx));
            note("no-database", Tone::Info, words, cx).flex_none().child(open)
        });
        let shows = if self.as_table {
            div().flex_1().min_h(px(LEAST)).child(self.table.clone()).into_any_element()
        } else {
            card(cx)
                .flex_1()
                .flex_shrink_0()
                .child(self.picture(of, window, cx))
                .children(model::no_lines(of, &self.scene).map(quiet))
                .children(model::left_out(of, &self.scene, region).into_iter().map(quiet))
                .child(Self::legend(cx))
                .into_any_element()
        };
        let elsewhere = model::elsewhere(of, region);
        let elsewhere = (!elsewhere.is_empty()).then(|| {
            let lines = elsewhere.into_iter().map(|words| said(t.text.body, words));
            card(cx)
                .flex_none()
                .child(said(t.text.label, "Not on the map").text_color(t.colors.text_muted))
                .child(row(t.space.s4).gap_y(t.space.s1).flex_wrap().children(lines))
        });
        column(t.space.s3)
            .id("map-all")
            .size_full()
            .overflow_y_scroll()
            .child(bar)
            .children(missing)
            .child(shows)
            .children(elsewhere)
            .child(quiet(model::credit(of)))
            .into_any_element()
    }
}

impl Render for Map {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cx = &*cx;
        let t = Theme::get(cx);
        let about: SharedString = format!(
            "The countries that your programs are connected to. {}",
            dyno_core::geo::LOCATION_NOTE
        )
        .into();
        let read = self.read.read(cx);
        column(t.space.s3)
            .size_full()
            .p(t.space.s4)
            .child(
                row(t.space.s3)
                    .flex_none()
                    .child(div().flex_1().min_w(px(0.0)).child(heading("Connections map", about, cx)))
                    .child(read.refresh("read-map")),
            )
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(read.draw("map", |of| self.view(of, window, cx), cx)),
            )
    }
}
