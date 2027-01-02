//! The main window: the sidebar, the page that is open, and the status bar.

use crate::pages::commands::Act;
use crate::pages::{self, Go, Place};
use crate::{data, engine_settings};
use dyno_core::widgets::popover_values::Navigate;
use gpui::{
    div, AnyView, AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render, SharedString, Styled,
    Subscription, Window,
};
use paddock_desktop::frame::Frame;
use paddock_desktop::sidebar::{Chosen, Sidebar};
use paddock_desktop::windows::{self, By};
use paddock_desktop::{health, jobs};

/// The main window.
pub struct Main {
    title: SharedString,
    sidebar: Entity<Sidebar>,
    place: &'static Place,
    page: AnyView,
    /// Where the keyboard stands when a command led to the page.
    focus: FocusHandle,
    faults: Entity<health::Status>,
    jobs: Entity<jobs::Status>,
    _hears: [Subscription; 4],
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
        windows::main(window, cx);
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
            link.read(cx).take_navigation();
            main.navigate(*to, window, cx);
        });
        let goes = cx.subscribe_in(&link, window, |main, _, Go(place), window, cx| main.go(place.id, window, cx));
        let acts = cx.subscribe_in(&link, window, |main, _, act: &Act, window, cx| main.acts(*act, window, cx));
        #[expect(clippy::expect_used, reason = "the list of pages is fixed, and a test opens each")]
        let place = pages::place("dashboard").expect("the first page");
        let mut main = Self {
            title,
            sidebar,
            place,
            page: place.open(window, cx),
            focus: cx.focus_handle(),
            faults: cx.new(|cx| health::Status::new(faults, cx)),
            jobs: cx.new(|cx| jobs::Status::new(work, cx)),
            _hears: [chosen, told, goes, acts],
        };
        if let Some(to) = link.read(cx).take_navigation() {
            main.navigate(to, window, cx);
        }
        main
    }

    fn navigate(&mut self, to: Navigate, window: &mut Window, cx: &mut Context<Self>) {
        match to {
            Navigate::Page(page) => self.go(pages::id_of(page), window, cx),
            // The settings open from the popup this way, while another program may be the active one.
            Navigate::Settings(section) => windows::for_a_person(By::Popover, cx, |cx| engine_settings::show(Some(section), cx)),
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

    /// Goes to the page of this command and does it there.
    fn acts(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        let Some(place) = act.place() else { return };
        self.go(place.id, window, cx);
        self.focus.focus(window, cx);
        act.on(&self.page, window, cx);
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let id = self.place.id;
        // A message that comes or is read draws the windows anew.
        let unread = pages::messages::mark(cx);
        self.sidebar.update(cx, |bar, cx| bar.mark(pages::messages::ID, unread, cx));
        Frame::new(self.title.clone())
            .with_menu()
            .sidebar(&self.sidebar)
            .page(id)
            .status(self.faults.clone(), self.jobs.clone())
            .child(
                div()
                    .debug_selector(move || format!("page-{id}"))
                    .size_full()
                    .track_focus(&self.focus)
                    .child(self.page.clone()),
            )
    }
}
