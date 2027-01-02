//! A main window: the panels with its pages, and its title.

pub mod bus;
pub mod desk;
mod files;
pub mod menus;
pub mod program;
pub mod status;
pub mod system;
#[cfg(test)]
mod tests;
pub mod tray;

use crate::app::App as Debrief;
use crate::desk::Look;
use crate::pages::{self, PAGES};
use crate::window_manager;
use gpui::{
    App, AppContext, Context, Entity, ExternalPaths, Global, InteractiveElement, IntoElement, ParentElement, Render, SharedString, Styled,
    Task, Window,
};
use paddock_desktop::dock::{Area, Changed, Dock, Place, Start};
use paddock_desktop::frame::Frame;
use paddock_desktop::layout::{Name, Sizes};
use paddock_desktop::{health, jobs, windows};
use std::collections::BTreeSet;

const SIZES: Sizes = Sizes {
    default: (1440.0, 900.0),
    min: (960.0, 600.0),
};

/// What stands where at a first start, by the names of the pages. The first one of each part is in front.
const FIRST: [(Area, &[&str]); 3] = [
    (Area::Center, &["home", "timeline"]),
    (Area::Bottom, &["events"]),
    (Area::Right, &["inspector"]),
];

/// The tasks that listen as long as Debrief runs. They go with the program. GPUI would go on with a detached one: when a thread of Debrief still
/// says something after the end, it would look for the program and panic.
#[derive(Default)]
struct Listening(Vec<Task<()>>);

impl Global for Listening {}

fn listens(task: Task<()>, cx: &mut App) {
    if {
        let on = std::env::var("NEXTEST_TEST_NAME").is_ok_and(|t| t.ends_with("__listens"));
        if on {
            eprintln!("PLANTED FAULT listens was here");
        }
        on
    } {
        task.detach();
        return;
    }
    cx.default_global::<Listening>().0.push(task);
}

/// One main window as it is drawn. The work that it shows is the [`crate::windows::WindowState`] with its label; that one stays when
/// the window is only hidden.
pub struct Main {
    label: String,
    title: SharedString,
    dock: Entity<Dock>,
    services: Entity<health::Status>,
    jobs: Entity<jobs::Status>,
}

impl Main {
    /// `place` is the name under which its panels are remembered.
    fn new(app: Debrief, label: String, place: Name, window: &mut Window, cx: &mut Context<Self>) -> Self {
        windows::main(window, cx);
        cx.observe_window_activation(window, |main, window, cx| main.looks(window, cx))
            .detach();
        let me = cx.entity_id();
        cx.on_release(move |main, cx| desk::has_gone(&main.label, me, cx)).detach();
        let painted = label.clone();
        window.on_next_frame(move |_, cx| {
            window_manager::painted(&app, &painted);
            // Nobody told the person of files that came before the window did, such as those of the command line.
            files::wait(&painted, cx);
        });
        let start = FIRST.iter().map(|(area, names)| Start {
            area: *area,
            size: 0.0,
            panels: names.iter().filter_map(|name| Some(pages::of(name)?.panel)).collect(),
            hidden: false,
        });
        let start = start.collect();
        let dock = cx.new(|cx| Dock::kept(place, start, window, cx));
        cx.subscribe(&dock, |_, _, _: &Changed, cx| cx.defer(menus::refresh)).detach();
        let parts = status::parts(cx);
        Self {
            title: desk::title_of(&label, cx),
            dock,
            services: cx.new(|cx| health::Status::new(&parts.services, cx)),
            jobs: cx.new(|cx| jobs::Status::new(&parts.jobs, cx)),
            label,
        }
    }

    /// The window came to the front, or another one did.
    fn looks(&self, window: &Window, cx: &mut App) {
        let look = Look {
            focused: window.is_window_active(),
            ..Look::shown()
        };
        desk::stands(&self.label, look, cx);
    }

    fn set_title(&mut self, title: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        window.set_window_title(&title);
        self.title = title;
        cx.notify();
    }

    /// Shows the page with this name, wherever it stands.
    pub fn show(&self, page: &str, window: &mut Window, cx: &mut Context<Self>) {
        match pages::of(page) {
            Some(page) => self.dock.update(cx, |dock, cx| dock.show(page.panel, window, cx)),
            None => log::error!("there is no page {page:?}, only {} others", PAGES.len()),
        }
    }

    /// The names of the pages that are open in it, hidden ones and those in windows of their own too.
    fn open_pages(&self, cx: &App) -> BTreeSet<&'static str> {
        let dock = self.dock.read(cx);
        let open = PAGES.iter().filter(|page| dock.place(page.panel, cx) != Place::Closed);
        open.map(|page| page.id).collect()
    }

    /// All pages as at the first start.
    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dock.update(cx, |dock, cx| dock.reset(window, cx));
    }
}

impl Render for Main {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dropped = cx.listener(|main, paths: &ExternalPaths, _, cx| files::dropped(main.label.clone(), paths.paths().to_vec(), cx));
        let frame = Frame::new(self.title.clone())
            .with_menu()
            .status(self.services.clone(), self.jobs.clone())
            .child(self.dock.clone());
        gpui::div().size_full().on_drop(dropped).child(frame)
    }
}
