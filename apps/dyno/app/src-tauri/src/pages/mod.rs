//! Dyno's pages, in the order of the sidebar.

mod alarms;
pub mod benchmarks;
pub(crate) mod causes;
pub(crate) mod clock;
pub(crate) mod commands;
pub(crate) mod cores;
pub mod counters;
pub(crate) mod cpu;
pub mod dashboard;
pub mod disk_map;
pub(crate) mod exports;
pub mod extras;
pub mod firewall;
pub mod health;
pub mod inventory;
pub mod issues;
pub mod lifespan;
pub(crate) mod lines;
mod lists;
mod map;
mod marks;
pub mod network;
#[cfg(test)]
mod opened_again;
mod paint;
pub(crate) mod parts;
pub mod power;
pub mod processes;
pub mod recorder;
pub mod reports;
pub(crate) mod saved;
pub(crate) mod source;
pub(crate) mod tabs;
pub mod throttling;
pub(crate) mod told;
pub(crate) mod trouble;
pub(crate) mod why_slow;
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
        id: "cpu",
        name: "Processor",
        icon: IconName::Cpu,
        inside: Some("dashboard"),
        shows: Shows::Page(|_, cx| cx.new(cpu::Processor::new).into()),
    },
    Place {
        id: "processes",
        name: "Processes",
        icon: IconName::SquareTerminal,
        inside: None,
        shows: Shows::Page(|window, cx| cx.new(|cx| processes::Processes::new(window, cx)).into()),
    },
    Place {
        id: "why-slow",
        name: "Why slow",
        icon: IconName::Search,
        inside: None,
        shows: Shows::Page(|_, cx| cx.new(why_slow::WhySlow::new).into()),
    },
    Place {
        id: "throttling",
        name: "Throttling",
        icon: IconName::Sun,
        inside: None,
        shows: Shows::Page(|_, cx| cx.new(throttling::Throttling::new).into()),
    },
    Place {
        id: "issues",
        name: "Issues",
        icon: IconName::TriangleAlert,
        inside: None,
        shows: Shows::Page(|window, cx| cx.new(|cx| issues::Issues::new(window, cx)).into()),
    },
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
    Place {
        id: "network",
        name: "Network",
        icon: IconName::Network,
        inside: None,
        shows: Shows::Page(|window, cx| cx.new(|cx| network::Network::new(window, cx)).into()),
    },
    Place {
        id: "map",
        name: "Connections map",
        icon: IconName::Globe,
        inside: None,
        shows: Shows::Page(|_, cx| cx.new(map::Map::new).into()),
    },
    Place {
        id: "lists",
        name: "IP lists",
        icon: IconName::Ban,
        inside: None,
        shows: Shows::Page(|_, cx| cx.new(lists::Lists::new).into()),
    },
    Place {
        id: "firewall",
        name: "Firewall",
        icon: IconName::Frame,
        inside: None,
        shows: Shows::Page(|_, cx| cx.new(firewall::Firewall::new).into()),
    },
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
    Place {
        id: "alarms",
        name: "Alarms",
        icon: IconName::Bell,
        inside: None,
        shows: Shows::Page(|window, cx| cx.new(|cx| alarms::Alarms::new(window, cx)).into()),
    },
    Place {
        id: "reports",
        name: "Reports",
        icon: IconName::FileText,
        inside: None,
        shows: Shows::Page(|_, cx| cx.new(reports::Reports::new).into()),
    },
    Place {
        id: "recorder",
        name: "Flight recorder",
        icon: IconName::GalleryVerticalEnd,
        inside: None,
        shows: Shows::Page(|_, cx| cx.new(recorder::Recorder::new).into()),
    },
    Place {
        id: "health",
        name: "Health",
        icon: IconName::Heart,
        inside: None,
        shows: Shows::Page(|_, cx| cx.new(health::Health::new).into()),
    },
    Place {
        id: "power",
        name: "Power",
        icon: IconName::Moon,
        inside: None,
        shows: Shows::Page(|window, cx| cx.new(|cx| power::Power::new(window, cx)).into()),
    },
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
