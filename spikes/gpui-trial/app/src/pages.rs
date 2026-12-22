//! The trial's pages with a window of their own (Dyno's dashboard, the timeline, the event table). Each opens once; a second
//! request brings it to the front.

use crate::theme::pd;
use crate::{dialogs, screen, shell};
use gpui::{
    AnyView, AnyWindowHandle, App, AppContext, BorrowAppContext, Context, Global, IntoElement, ParentElement, Render, Styled, TaskExt,
    Window, WindowOptions, div, px, size,
};
use gpui_kit::component::TitleBar;
use std::collections::HashMap;

pub struct PageSpec {
    pub id: &'static str,
    pub title: &'static str,
    pub size: (f64, f64),
    build: fn(&mut Window, &mut App) -> AnyView,
}

pub const PAGES: &[PageSpec] = &[
    PageSpec {
        id: "dyno",
        title: "Dyno dashboard",
        size: (1440.0, 900.0),
        build: |w, cx| cx.new(|cx| crate::dyno::Dashboard::new(w, cx)).into(),
    },
    PageSpec {
        id: "timeline",
        title: "Timeline",
        size: (1440.0, 900.0),
        build: |w, cx| cx.new(|cx| crate::timeline::Timeline::new(w, cx)).into(),
    },
    PageSpec {
        id: "events",
        title: "Events",
        size: (1440.0, 900.0),
        build: |w, cx| cx.new(|cx| crate::events::Events::new(w, cx)).into(),
    },
    PageSpec {
        id: "trial",
        title: "About this trial",
        size: (560.0, 320.0),
        build: |w, cx| cx.new(|cx| crate::about::About::new(w, cx)).into(),
    },
];

#[derive(Default)]
struct Open(HashMap<&'static str, (AnyWindowHandle, AnyView)>);
impl Global for Open {}

/// The open window of a page and what is in it.
pub fn window(id: &str, cx: &App) -> Option<(AnyWindowHandle, AnyView)> {
    cx.try_global::<Open>()?.0.get(id).cloned()
}

pub fn open(id: &str, cx: &mut App) {
    let Some(page) = PAGES.iter().find(|p| p.id == id) else {
        return log::warn!("no page {id}");
    };
    let foreground = cx.global::<dialogs::Dialogs>().take_focus;
    if let Some((w, _)) = window(id, cx) {
        // A window that is closing right now needs no focus.
        let _ = w.update(cx, |_, w, _| {
            if foreground {
                w.activate_window()
            }
        });
        return;
    }
    let screen = screen::saved(None, cx);
    let work = screen.map(|s| s.monitor.work);
    let (width, height) = work.map_or(page.size, |w| (page.size.0.min(w.width), page.size.1.min(w.height)));
    let (x, y) = work.map_or((60.0, 60.0), |w| (w.x + (w.width - width) / 2.0, w.y + (w.height - height) / 2.0));
    let options = WindowOptions {
        window_bounds: Some(screen::window_bounds(x, y, width, height)),
        display_id: screen.map(|s| s.id),
        focus: foreground,
        window_min_size: Some(size(px(640.0), px(400.0))),
        ..TitleBar::window_options()
    };
    let started = std::time::Instant::now();
    screen::open_window(options, cx, move |window, cx| {
        window.set_window_title(page.title);
        let view = (page.build)(window, cx);
        let handle = window.window_handle();
        cx.default_global::<Open>().0.insert(page.id, (handle, view.clone()));
        window.on_window_should_close(cx, move |w, cx| {
            let blocked = dialogs::focus_blocking(w.window_handle().window_id(), cx);
            if !blocked {
                forget(page.id, cx);
            }
            !blocked
        });
        window.on_next_frame(move |_, _| log::info!("{}: first frame after {:?}", page.id, started.elapsed()));
        cx.new(|_| PageWindow(view))
    })
    .detach_and_log_err(cx);
}

/// Shows every tile of the dashboard in one state.
pub fn dyno_state(state: &str, cx: &mut App) {
    use crate::dyno::data::{Answer, Source};
    let answer = match state {
        "loading" => Answer::Waiting,
        "empty" => Answer::Empty,
        "error" => Answer::Failed,
        _ => Answer::Ready,
    };
    if let Some(page) = window("dyno", cx).and_then(|(_, v)| v.downcast::<crate::dyno::Dashboard>().ok()) {
        page.update(cx, |p, cx| p.answer(&Source::ALL, answer, cx));
    }
}

fn forget(id: &'static str, cx: &mut App) {
    shell::save_now(cx);
    cx.update_global::<Open, _>(|o, _| o.0.remove(id));
}

/// Closes every page, when the app goes to the tray.
pub fn close_all(cx: &mut App) {
    for (w, _) in std::mem::take(&mut cx.default_global::<Open>().0).into_values() {
        // One that is closed already needs nothing.
        let _ = w.update(cx, |_, w, _| w.remove_window());
    }
}

struct PageWindow(AnyView);

impl Render for PageWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = pd(cx);
        div()
            .size_full()
            .relative()
            .bg(t.bg)
            .text_color(t.text)
            .child(self.0.clone())
            .children(dialogs::shield(window, cx))
    }
}
