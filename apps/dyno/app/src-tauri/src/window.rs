//! The main window: the sidebar, the page that is open, and the status bar.

use crate::data;
use crate::pages::{self, Go, Place};
use dyno_core::widgets::popover_values::Navigate;
use gpui::{
    div, AnyView, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, SharedString, Styled, Subscription,
    Window,
};
use paddock_desktop::frame::Frame;
use paddock_desktop::sidebar::{Chosen, Sidebar};
use paddock_desktop::{health, jobs, settings};

/// The main window.
pub struct Main {
    title: SharedString,
    sidebar: Entity<Sidebar>,
    place: &'static Place,
    page: AnyView,
    faults: Entity<health::Status>,
    jobs: Entity<jobs::Status>,
    _hears: [Subscription; 3],
}

impl Main {
    /// With the page that somebody asked for while no window was there, else the first.
    pub fn new(
        title: SharedString,
        faults: &Entity<health::Health>,
        work: &Entity<jobs::Jobs>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let sidebar = cx.new(|cx| Sidebar::new(pages::entries(), cx));
        let chosen = cx.subscribe_in(&sidebar, window, |main, _, Chosen(id), window, cx| {
            // The line of a page that has none of its own was marked, and the page is open already.
            if main.place.inside == Some(*id) {
                return;
            }
            if let Some(place) = pages::place(id) {
                main.open(place, window, cx);
            }
        });
        let link = data::link(cx).clone();
        let told = cx.subscribe_in(&link, window, |main, link, to: &Navigate, window, cx| {
            // The one that is told now needs no telling when it opens the next time.
            link.read(cx).started().shell.take_navigation();
            main.navigate(*to, window, cx);
        });
        let goes = cx.subscribe_in(&link, window, |main, _, Go(place), window, cx| main.go(place.id, window, cx));
        #[expect(clippy::expect_used, reason = "the list of pages is fixed, and a test opens each")]
        let place = pages::place("dashboard").expect("the first page");
        let mut main = Self {
            title,
            sidebar,
            place,
            page: place.open(window, cx),
            faults: cx.new(|cx| health::Status::new(faults, cx)),
            jobs: cx.new(|cx| jobs::Status::new(work, cx)),
            _hears: [chosen, told, goes],
        };
        if let Some(to) = link.read(cx).started().shell.take_navigation() {
            main.navigate(to, window, cx);
        }
        main
    }

    fn navigate(&mut self, to: Navigate, window: &mut Window, cx: &mut Context<Self>) {
        match to {
            Navigate::Page(page) => self.go(pages::id_of(page), window, cx),
            Navigate::Settings(_) => drop(settings::show(cx)),
        }
    }

    /// Goes to the page with this id.
    pub fn go(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(place) = pages::place(id) else {
            log::warn!("there is no page {id:?}");
            return;
        };
        self.sidebar.update(cx, |bar, cx| bar.go(place.inside.unwrap_or(place.id), cx));
        self.open(place, window, cx);
    }

    fn open(&mut self, place: &'static Place, window: &mut Window, cx: &mut Context<Self>) {
        if self.place.id == place.id {
            return;
        }
        self.place = place;
        self.page = place.open(window, cx);
        cx.notify();
    }
}

impl Render for Main {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let id = self.place.id;
        Frame::new(self.title.clone())
            .with_menu()
            .sidebar(&self.sidebar)
            .status(self.faults.clone(), self.jobs.clone())
            .child(
                div()
                    .debug_selector(move || format!("page-{id}"))
                    .size_full()
                    .child(self.page.clone()),
            )
    }
}
