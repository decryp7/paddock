//! Paddock Sample: the program that shows every part of the kit.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

// GPUI's macros write `::gpui::...`; this program names neither GPUI nor GPUI Kit in its Cargo.toml.
extern crate paddock_kit as gpui;

use gpui::theme::{Accent, Look, Theme};
use gpui::{App, AppContext, Context, IntoElement, ParentElement, Render, Styled, Window, WindowOptions, div};
use paddock_desktop::windows;

struct Sample;

impl Render for Sample {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        div()
            .size_full()
            .p(t.space.s6)
            .bg(t.colors.bg)
            .text_color(t.colors.text)
            .text_size(t.text.title.size)
            .child("Paddock Sample")
    }
}

fn start(cx: &mut App) {
    gpui::init(Look::new(Accent::GRAPHITE), cx);
    cx.on_window_closed(|cx, _| cx.quit()).detach();
    let showing = windows::show("main", WindowOptions::default(), cx, |window, cx| {
        window.set_window_title("Paddock Sample");
        cx.new(|_| Sample)
    });
    cx.spawn(async move |cx| {
        if let Err(e) = showing.await {
            eprintln!("Paddock Sample: {e}");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}

fn main() {
    gpui::application().with_assets(gpui::assets::Assets).run(start);
}
