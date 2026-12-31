//! Dyno's pages, in the order of the sidebar.

pub mod benchmarks;
pub(crate) mod causes;
pub(crate) mod cores;
pub mod counters;
pub mod dashboard;
pub mod disk_map;
pub mod extras;
pub mod inventory;
pub mod lifespan;
mod marks;
pub(crate) mod parts;
pub(crate) mod saved;
pub(crate) mod source;
pub(crate) mod trouble;
pub(crate) mod words;

use crate::data;
use dyno_core::widgets::popover_values::Page;
use gpui::component::IconName;
use gpui::{AnyView, App, AppContext, Context, EventEmitter, IntoElement, Render, Window};
use paddock_desktop::sidebar::Entry;
use paddock_desktop::state::Instead;

/// One page.
pub struct Place {
    /// Its name in the program.
    pub id: &'static str,
    /// Its name for people.
    pub name: &'static str,
    icon: IconName,
    /// It is opened from this page and has no line of its own in the sidebar.
    pub inside: Option<&'static str>,
    shows: Shows,
}

enum Shows {
    Page(fn(&mut Window, &mut App) -> AnyView),
    /// It isn't built yet, and what it will show.
    Later(&'static str),
}

const fn later(id: &'static str, name: &'static str, icon: IconName, what: &'static str) -> Place {
    Place {
        id,
        name,
        icon,
        inside: None,
        shows: Shows::Later(what),
    }
}

/// Every page.
pub const PLACES: [Place; 21] = [
    Place {
        id: "dashboard",
        name: "Dashboard",
        icon: IconName::LayoutDashboard,
        inside: None,
        shows: Shows::Page(|window, cx| cx.new(|cx| dashboard::Dashboard::new(window, cx)).into()),
    },
    Place {
        inside: Some("dashboard"),
        ..later("cpu", "Processor", IconName::Cpu, "The load, speed and temperature of each core.")
    },
    later(
        "processes",
        "Processes",
        IconName::SquareTerminal,
        "Every app and process, and what each one uses.",
    ),
    later(
        "why-slow",
        "Why slow",
        IconName::Search,
        // now: what the page is for.
        "Why the computer is slow right now, and what helps.",
    ),
    later(
        "throttling",
        "Throttling",
        IconName::Sun,
        "When the processor had to slow down, and why.",
    ),
    later(
        "issues",
        "Issues",
        IconName::TriangleAlert,
        "Crashes, hangs and new programs, day by day.",
    ),
    Place {
        id: "inventory",
        name: "Inventory",
        icon: IconName::MemoryStick,
        inside: None,
        shows: Shows::Page(|_, cx| cx.new(inventory::Inventory::new).into()),
    },
    Place {
        id: "disk-map",
        name: "Disk map",
        icon: IconName::HardDrive,
        inside: None,
        shows: Shows::Page(|window, cx| cx.new(|cx| disk_map::DiskMap::new(window, cx)).into()),
    },
    later("network", "Network", IconName::Network, "Which programs are connected to what."),
    later("map", "Connections map", IconName::Globe, "Where in the world the connections go."),
    later("lists", "IP lists", IconName::Ban, "The lists of addresses that Dyno marks."),
    later(
        "firewall",
        "Firewall",
        IconName::Frame,
        "The state and the rules of the system's firewall.",
    ),
    Place {
        id: "counters",
        name: "Counters",
        icon: IconName::SortAscending,
        inside: None,
        shows: Shows::Page(|window, cx| cx.new(|cx| counters::Counters::new(window, cx)).into()),
    },
    Place {
        id: "benchmarks",
        name: "Benchmarks",
        icon: IconName::Play,
        inside: None,
        shows: Shows::Page(|window, cx| cx.new(|cx| benchmarks::Benchmarks::new(window, cx)).into()),
    },
    later("alarms", "Alarms", IconName::Bell, "What Dyno watches, and what it has raised."),
    later("reports", "Reports", IconName::FileText, "The past week in one page."),
    later(
        "recorder",
        "Flight recorder",
        IconName::GalleryVerticalEnd,
        "What happened in the last ten minutes.",
    ),
    later(
        "health",
        "Health",
        IconName::Heart,
        "How well the computer is, with the reasons, and what starts at sign-in.",
    ),
    later(
        "power",
        "Power",
        IconName::Moon,
        "Keeping the computer awake, putting it to sleep, waking others.",
    ),
    Place {
        id: "extras",
        name: "Extras",
        icon: IconName::Inbox,
        inside: None,
        shows: Shows::Page(|window, cx| cx.new(|cx| extras::Extras::new(window, cx)).into()),
    },
    Place {
        id: "lifespan",
        name: "Lifespan",
        icon: IconName::Battery,
        inside: None,
        shows: Shows::Page(|_, cx| cx.new(lifespan::Lifespan::new).into()),
    },
];

/// The page with this id.
pub fn place(id: &str) -> Option<&'static Place> {
    // A constant in the program's memory, so that an entry can be lent for good.
    static ALL: [Place; 21] = PLACES;
    ALL.iter().find(|p| p.id == id)
}

/// A page that somebody wants to see. The link tells it to the main window.
#[derive(Clone, Copy)]
pub struct Go(pub &'static Place);

impl EventEmitter<Go> for data::Link {}

/// Leads to the page with this id, from any other one.
pub fn go(id: &str, cx: &mut App) {
    let Some(place) = place(id) else {
        log::warn!("there is no page {id:?}");
        return;
    };
    data::link(cx).clone().update(cx, |_, cx| cx.emit(Go(place)));
}

/// The id of a page that the menu bar or a notification leads to.
pub fn id_of(page: Page) -> &'static str {
    match page {
        Page::Overview => "dashboard",
        Page::Alarms => "alarms",
        Page::Disk => "disk-map",
        Page::Network => "network",
        Page::Issues => "issues",
        Page::Counters => "counters",
        Page::Processes => "processes",
        Page::Power => "power",
    }
}

/// The lines of the sidebar.
pub fn entries() -> impl Iterator<Item = Entry> {
    PLACES
        .into_iter()
        .filter(|p| p.inside.is_none())
        .map(|p| Entry::new(p.id, p.icon, p.name))
}

impl Place {
    /// The page, new.
    pub fn open(&'static self, window: &mut Window, cx: &mut App) -> AnyView {
        match self.shows {
            Shows::Page(make) => make(window, cx),
            Shows::Later(what) => cx.new(|_| Later { id: self.id, what }).into(),
        }
    }
}

/// A page that isn't built yet.
struct Later {
    id: &'static str,
    what: &'static str,
}

impl Render for Later {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Instead::away(self.id, "Comes later", self.what)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pages of the Dyno with web pages, written down by hand. "Diagnostics" was dropped on purpose.
    const OLD: &str =
        "Dashboard, Processes, Why slow, Throttling, Issues, Inventory, Disk map, Network, Connections map, IP lists, Firewall, \
        Counters, Benchmarks, Alarms, Reports, Flight recorder, Health, Power, Extras, Lifespan";

    #[test]
    fn every_page_of_the_old_list_has_a_place() {
        let names: Vec<_> = entries().map(|e| e.name().to_string()).collect();
        assert_eq!(names.join(", "), OLD);
        assert!(
            place("cpu").is_some_and(|p| p.inside == Some("dashboard")),
            "the one that was opened from another"
        );
        for page in [
            Page::Overview,
            Page::Alarms,
            Page::Disk,
            Page::Network,
            Page::Issues,
            Page::Counters,
            Page::Processes,
            Page::Power,
        ] {
            assert!(place(id_of(page)).is_some(), "{page:?}");
        }
    }
}
