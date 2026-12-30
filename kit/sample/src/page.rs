//! The first page: text, buttons, fields, states, numbers and colours, in both schemes and three densities.

use crate::card::{card, column, hero, row, status, text};
use gpui::component::button::{Button, ButtonVariants};
use gpui::component::checkbox::Checkbox;
use gpui::component::input::{Input, InputState};
use gpui::component::scroll::ScrollableElement;
use gpui::component::switch::Switch;
use gpui::component::{Disableable, Icon, IconName, Selectable};
use gpui::font::MONO;
use gpui::number::{Region, Thousand};
use gpui::theme::{Density, Look, Scheme, TextSize, Theme, apply};
use gpui::{
    App, AppContext, Context, Div, Entity, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Render, Styled, Window, div,
    px,
};
use jiff::civil::{DateTime, date};

const NOW: DateTime = date(2026, 12, 30).at(15, 4, 0, 0);

/// The first page.
pub struct Page {
    name: Entity<InputState>,
    remember: bool,
    live: bool,
    tries: usize,
}

impl Page {
    /// The page with its first values.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            name: cx.new(|cx| InputState::new(window, cx).placeholder("Name of the workspace")),
            remember: true,
            live: true,
            tries: 0,
        }
    }

    /// How often "Try again" was clicked.
    pub fn tries(&self) -> usize {
        self.tries
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let gap = t.density.card_gap;
        let half = || column(gap).flex_1().min_w(px(0.0));
        let left = half().child(self.controls(cx)).child(states(cx)).child(self.empty_and_error(cx));
        let right = half().child(numbers(cx)).child(table(cx)).child(colors(cx));
        let content = column(gap)
            .w_full()
            .max_w(t.layout.content_max)
            .p(t.space.s6)
            .child(header(cx))
            .child(type_scale(cx))
            .child(div().flex().items_start().gap(gap).child(left).child(right));
        div()
            .size_full()
            .bg(t.colors.bg)
            .text_color(t.colors.text)
            .child(div().size_full().overflow_y_scrollbar().child(content))
    }
}

/// A button in the height of the density.
fn button(id: &'static str, label: &'static str, cx: &App) -> Button {
    Button::new(id).label(label).h(Theme::get(cx).density.button_height)
}

/// A button that puts another look into use.
fn choice(id: &'static str, label: &'static str, now: Look, then: Look, cx: &App) -> impl IntoElement {
    button(id, label, cx)
        .outline()
        .selected(now == then)
        .on_click(move |_, _, cx| apply(then, cx))
}

fn header(cx: &App) -> impl IntoElement {
    let t = Theme::get(cx);
    let now = t.look;
    let scheme = |scheme| Look { scheme, ..now };
    let density = |density| Look { density, ..now };
    let title = column(t.space.s0)
        .flex_1()
        .child(text(t.text.title).font_weight(FontWeight::SEMIBOLD).child(crate::NAME))
        .child(
            text(t.text.body)
                .text_color(t.colors.text_muted)
                .child("Everything here is invented."),
        );
    row(t.space.s6)
        .child(title)
        .child(
            row(t.space.s1)
                .child(choice("dark", "Dark", now, scheme(Scheme::Dark), cx))
                .child(choice("light", "Light", now, scheme(Scheme::Light), cx)),
        )
        .child(
            row(t.space.s1)
                .child(choice("comfortable", "Comfortable", now, density(Density::Comfortable), cx))
                .child(choice("standard", "Standard", now, density(Density::Standard), cx))
                .child(choice("compact", "Compact", now, density(Density::Compact), cx)),
        )
}

fn type_scale(cx: &App) -> impl IntoElement {
    let t = Theme::get(cx);
    let line = |name: &'static str, size: TextSize, weight| {
        row(t.space.s4)
            .child(
                text(t.text.label)
                    .w(px(96.0))
                    .flex_none()
                    .text_color(t.colors.text_muted)
                    .child(name),
            )
            .child(text(size).font_weight(weight).child("The quick brown fox, 0123456789"))
    };
    let (normal, medium, strong) = (FontWeight::NORMAL, FontWeight::MEDIUM, FontWeight::SEMIBOLD);
    let left = column(t.space.s2)
        .flex_1()
        .child(line("Display", t.text.display, strong))
        .child(line("Title", t.text.title, strong))
        .child(line("Subtitle", t.text.subtitle, strong));
    let right = column(t.space.s2)
        .flex_1()
        .child(line("Body large", t.text.body_lg, normal))
        .child(line("Body", t.text.body, normal))
        .child(line("Label", t.text.label, medium))
        .child(line("Caption", t.text.caption, medium))
        .child(line("Code", t.text.label, normal).font_family(MONO));
    card("Text", cx).child(div().flex().gap(t.space.s6).child(left).child(right))
}

impl Page {
    fn controls(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let buttons = row(t.space.s2)
            .flex_wrap()
            .child(button("save", "Save changes", cx).primary())
            .child(button("export", "Export", cx))
            .child(button("cancel", "Cancel", cx).ghost())
            .child(button("delete", "Delete", cx).danger())
            .child(button("off", "Not now", cx).disabled(true));
        let switches = row(t.space.s6)
            .child(
                Checkbox::new("remember")
                    .label("Remember this")
                    .checked(self.remember)
                    .on_change(cx.listener(|page, on, _, cx| {
                        page.remember = *on;
                        cx.notify();
                    })),
            )
            .child(
                Switch::new("live")
                    .label("Live")
                    .checked(self.live)
                    .on_change(cx.listener(|page, on, _, cx| {
                        page.live = *on;
                        cx.notify();
                    })),
            );
        // `Input` has an `h` of its own, for fields of several lines.
        let field = Styled::h(Input::new(&self.name), t.density.control_height).bg(t.colors.surface_1);
        card("Buttons and fields", cx).child(buttons).child(field).child(switches)
    }

    fn empty_and_error(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let state = |icon, color, title: &'static str, what: String| {
            row(t.space.s3)
                .p(t.space.s3)
                .rounded(t.radius.control)
                .bg(t.colors.surface_2)
                .child(Icon::new(icon).size(px(20.0)).text_color(color))
                .child(
                    column(px(0.0))
                        .flex_1()
                        .child(text(t.text.body).font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(text(t.text.label).text_color(t.colors.text_muted).child(what)),
                )
        };
        let bar = |width: f32| {
            div()
                .h(px(12.0))
                .w(gpui::relative(width))
                .rounded(t.radius.tag)
                .bg(t.colors.skeleton_raised)
        };
        let loading = column(t.space.s2)
            .p(t.space.s3)
            .rounded(t.radius.control)
            .bg(t.colors.surface_2)
            .child(bar(0.4))
            .child(bar(0.9))
            .child(bar(0.7));
        let tried = match self.tries {
            0 => "The server did not answer.".into(),
            n => format!("The server did not answer. Tried again: {n}"),
        };
        let retry = button("retry", "Try again", cx).on_click(cx.listener(|page, _, _, cx| {
            page.tries += 1;
            cx.notify();
        }));
        card("Loading, empty, failed", cx)
            .child(loading)
            .child(state(
                IconName::Inbox,
                t.colors.text_muted,
                "No reports yet",
                "A report appears here after the first run.".into(),
            ))
            .child(state(IconName::TriangleAlert, t.colors.danger, "The list could not be loaded", tried).child(retry))
    }
}

fn states(cx: &App) -> impl IntoElement {
    let c = Theme::get(cx).colors;
    card("States", cx).child(
        row(Theme::get(cx).space.s2)
            .flex_wrap()
            .child(status("Healthy", IconName::CircleCheck, c.success, c.success_tint, cx))
            .child(status("Warning", IconName::TriangleAlert, c.warning, c.warning_tint, cx))
            .child(status("Failed", IconName::CircleX, c.danger, c.danger_tint, cx))
            .child(status("Info", IconName::Info, c.info, c.info_tint, cx))
            .child(status("Paused", IconName::Pause, c.neutral, c.neutral_tint, cx)),
    )
}

fn numbers(cx: &App) -> impl IntoElement {
    let t = Theme::get(cx);
    let r = Region::get(cx);
    let of = |label: &'static str, number: String, unit| {
        column(px(0.0))
            .flex_1()
            .child(hero(number, unit, cx))
            .child(text(t.text.label).text_color(t.colors.text_muted).child(label))
    };
    card("Numbers", cx)
        .child(
            div()
                .flex()
                .gap(t.space.s4)
                .child(of("Memory in use", r.number(17.1, 1), "GB"))
                .child(of("Requests today", r.number(1_284_096.0, 0), ""))
                .child(of("Processor", r.number(42.0, 0), "%")),
        )
        .child(
            text(t.text.label)
                .text_color(t.colors.text_muted)
                .child(format!("Region {}: {}", r.name(), r.date_time(NOW))),
        )
}

fn table(cx: &App) -> impl IntoElement {
    let t = Theme::get(cx);
    let r = Region::get(cx);
    let line = |name: Div, size: String, day: String| {
        row(t.space.s4)
            .h(t.density.row_height)
            .border_t_1()
            .border_color(t.colors.hairline)
            .child(name.flex_1().min_w(px(0.0)).truncate())
            .child(div().w(px(80.0)).flex().justify_end().child(size))
            .child(div().w(px(96.0)).flex().justify_end().child(day))
    };
    let head = line(div().child("File"), "Size".into(), "Changed".into())
        .border_color(gpui::transparent_black())
        .text_color(t.colors.text_muted);
    let files = [
        ("reports/2026-12/summary.json", 1_250_000, 30),
        (
            "reports/2026-12/a-file-with-a-very-long-name-that-has-no-room-in-its-column.json",
            48_200,
            29,
        ),
        ("traces/startup.bin", 640_000_000, 28),
        ("notes.md", 912, 24),
    ];
    let lines = files.map(|(path, bytes, day)| {
        line(
            div().font_family(MONO).text_size(t.text.label.size).child(path),
            r.size(bytes, Thousand::Storage),
            r.date(date(2026, 12, day)),
        )
    });
    card("Table", cx).child(text(t.text.body).child(head).children(lines))
}

fn colors(cx: &App) -> impl IntoElement {
    let t = Theme::get(cx);
    let c = &t.colors;
    let swatch = |color: Hsla, name: String| {
        column(t.space.s1)
            .flex_1()
            .child(
                div()
                    .h(t.space.s6)
                    .rounded(t.radius.tag)
                    .border_1()
                    .border_color(c.hairline)
                    .bg(color),
            )
            .child(text(t.text.caption).text_color(c.text_muted).child(name))
    };
    let line = |swatches: Vec<Div>| div().flex().gap(t.space.s2).children(swatches);
    let surfaces = [
        ("Window", c.bg),
        ("Card", c.surface_1),
        ("Inset", c.surface_2),
        ("Raised", c.surface_3),
        ("Accent", t.accent.fill),
    ];
    card("Colours", cx)
        .child(line(surfaces.map(|(name, color)| swatch(color, name.into())).into()))
        .child(line(
            c.chart()
                .into_iter()
                .enumerate()
                .map(|(i, color)| swatch(color, format!("Chart {}", i + 1)))
                .collect(),
        ))
        .debug_selector(|| "colours".into())
}
