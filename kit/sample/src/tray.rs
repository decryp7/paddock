//! The icon of the sample, its menu and its popover.

use crate::NAME;
use crate::card::{column, row, text};
use gpui::button::{Button, Kind};
use gpui::theme::Theme;
use gpui::{App, AppContext, Context, IntoElement, ParentElement, Render, Styled, Window, div};
use paddock_desktop::tray::{self, Events, Icon, Pictures, Popover, Program, QUIT_ID, SHOW_ID, TrayEntry, TrayView, disabled, item};
use paddock_desktop::windows::{self, By};
use std::rc::Rc;

/// The pictures of the real icon.
pub const PICTURES: Pictures = Pictures {
    id: "paddock-sample",
    picture: |_| {
        if cfg!(target_os = "macos") {
            include_bytes!("../assets/tray-template.png")
        } else {
            include_bytes!("../assets/tray.png")
        }
    },
};

/// Shows the icon that `icon` gives.
pub fn start(cx: &mut App, icon: impl FnOnce(Events, &App) -> Rc<dyn Icon>) {
    let program = Program {
        show: Box::new(|cx| drop(crate::show(cx))),
        quit: Box::new(windows::quit),
        // The menu has no entries of its own.
        act: Box::new(|_, _| {}),
        popover: Some(Popover {
            width: 300.0,
            build: Box::new(|_, cx| cx.new(|_| Summary).into()),
        }),
        // Without an icon the program shows its window by itself.
        seen: Box::new(|_, _| {}),
    };
    let menu = vec![
        disabled("Nothing is running"),
        TrayEntry::Separator,
        item(SHOW_ID, "Show window"),
        item(QUIT_ID, &format!("Quit {NAME}")),
    ];
    tray::start(&TrayView::new(NAME, menu, "idle"), vec![], program, cx, icon);
}

/// What the popover shows.
struct Summary;

impl Render for Summary {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let show = Button::new("show", Kind::Main, "Show window").on_click(|_, _, cx| {
            tray::close_popover(cx);
            drop(crate::show(cx));
        });
        let quit = Button::new("quit", Kind::Quiet, "Quit").on_click(|_, _, cx| {
            windows::for_a_person(By::Popover, cx, windows::quit);
        });
        column(t.space.s3)
            .child(text(t.text.subtitle).child(NAME))
            .child(text(t.text.body).text_color(t.colors.text_muted).child("Nothing is running."))
            .child(div().pt(t.space.s2).child(row(t.space.s2).justify_end().child(quit).child(show)))
    }
}
