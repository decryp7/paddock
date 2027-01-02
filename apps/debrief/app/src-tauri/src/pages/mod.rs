//! The pages: one line of the table for each. A page that isn't built yet says so; once it is, its line names what makes it.

use debrief_view::menus::Place as Menu;
use gpui::component::IconName;
use gpui::theme::Theme;
use gpui::{
    App, AppContext, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement, ParentElement, Render, Styled, Window,
};
use paddock_desktop::dock::{self, Area, Before, Content, Kind, Sizes, Typed};
use paddock_desktop::state::Instead;

/// What a page is for. That decides where it opens first and how much room it gets; the person can move it anywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// What the person works on: in the middle.
    Document,
    /// What belongs to the chosen event or to the whole investigation: at the right.
    Side,
    /// What was found in the log: below the documents.
    Analysis,
    /// How things stand, such as the jobs: below the documents too.
    Status,
}

impl Part {
    /// Where a page of this kind opens first.
    pub const fn area(self) -> Area {
        match self {
            Self::Document => Area::Center,
            Self::Side => Area::Right,
            Self::Analysis | Self::Status => Area::Bottom,
        }
    }

    const fn sizes(self) -> Sizes {
        match self {
            Self::Document => sizes((420.0, 240.0), (640.0, 400.0)),
            Self::Side => sizes((320.0, 240.0), (372.0, 400.0)),
            Self::Analysis => sizes((420.0, 180.0), (560.0, 280.0)),
            Self::Status => sizes((320.0, 180.0), (480.0, 360.0)),
        }
    }
}

const fn sizes(least: (f32, f32), wanted: (f32, f32)) -> Sizes {
    Sizes {
        wanted: Some(wanted),
        least,
    }
}

/// A page.
pub struct Page {
    /// Its name, as in Debrief 1. It stays for good: menus, commands and saved arrangements hold it.
    pub id: &'static str,
    /// Its name as a panel of the kit, which wants one with a dot.
    pub panel: &'static str,
    /// What its tab says.
    pub title: &'static str,
    /// Where it stands in the menu "View".
    pub menu: Menu,
    icon: IconName,
    /// What it is for.
    pub part: Part,
    sizes: Sizes,
    /// Whether several can be open beside each other.
    pub many: bool,
    makes: fn(&'static Page) -> Kind,
}

macro_rules! page {
    ($id:literal, $($rest:expr),+) => {
        page(concat!("page.", $id), $id, $($rest),+)
    };
}

const fn page(panel: &'static str, id: &'static str, title: &'static str, menu: Menu, icon: IconName, part: Part) -> Page {
    Page {
        id,
        panel,
        title,
        menu,
        icon,
        part,
        sizes: part.sizes(),
        many: false,
        makes: later,
    }
}

impl Page {
    /// Its own least size, and the one that it wants.
    const fn sizes(mut self, least: (f32, f32), wanted: (f32, f32)) -> Self {
        self.sizes = sizes(least, wanted);
        self
    }

    const fn many(mut self) -> Self {
        self.many = true;
        self
    }

    /// The plugin that it belongs to.
    pub fn plugin(&self) -> Option<&'static str> {
        (self.id == "registry").then_some("Windows registry")
    }

    /// The kit's panel for it. `open` gets the key of one of several, and what was in it before.
    pub fn kind<V: Content>(&'static self, open: impl Fn(Option<&str>, &Before, &mut Window, &mut App) -> Entity<V> + 'static) -> Kind {
        let kind = Kind::new(self.panel, self.title, self.icon.clone(), open).sizes(self.sizes);
        match self.part {
            Part::Document => kind.document(),
            _ => kind,
        }
    }
}

/// The page that this command shows, when it does nothing else.
pub fn shown_by(command: &str) -> Option<&'static str> {
    let (_, page) = SHOWN_BY.iter().find(|(name, _)| *name == command)?;
    Some(page)
}

const SHOWN_BY: [(&str, &str); 36] = [
    ("ai.chat.show", "ai-chat"),
    ("anomalies.show", "anomalies"),
    ("compare.show", "compare"),
    ("dashboards.show", "dashboards"),
    ("diagnostics.snapshots.show", "error-snapshots"),
    ("dumps.show", "dump"),
    ("dumps.showUmdh", "umdh"),
    ("exceptions.show", "exceptions"),
    ("fieldstats.show", "field-stats"),
    ("jobs.show", "jobs"),
    ("live.alerts", "live-alerts"),
    ("live.status", "tail-status"),
    ("markers.manage", "markers"),
    ("notes.show", "notes"),
    ("notifications.show", "notifications"),
    ("outliers.show", "outliers"),
    ("patterns.show", "patterns"),
    ("playbooks.show", "playbooks"),
    ("problems.show", "problems"),
    ("query.results", "query-results"),
    ("registry.show", "registry"),
    ("report.show", "report"),
    ("runs.show", "runs"),
    ("savedQueries.show", "saved-queries"),
    ("store.show", "store"),
    ("tools.configDiff.show", "config-diff"),
    ("tools.eventlog.show", "event-log-follower"),
    ("tools.health.show", "plugins"),
    ("tools.monitor.show", "process-monitor"),
    ("tools.perfmon.show", "perfmon"),
    ("tools.runs.show", "collection-runs"),
    ("tools.schedules.show", "collection-schedules"),
    ("traces.show", "traces"),
    ("video.show", "video"),
    ("view.home", "home"),
    ("watched.show", "watched-folders"),
];

/// All pages, in the order of the menus.
#[rustfmt::skip] // One line each, to be read as a table.
pub static PAGES: [Page; 57] = [
    page!("home", "Home", Menu::Core, IconName::LayoutDashboard, Part::Document).sizes((420.0, 300.0), (700.0, 600.0)),
    page!("events", "Events", Menu::Core, IconName::Menu, Part::Document).sizes((560.0, 240.0), (560.0, 400.0)),
    page!("inspector", "Inspector", Menu::Core, IconName::Inspector, Part::Side),
    page!("metrics", "Metrics", Menu::Core, IconName::ChartPie, Part::Document),
    page!("runs", "Runs", Menu::Analysis, IconName::Play, Part::Analysis),
    page!("timeline", "Timeline", Menu::Core, IconName::GalleryVerticalEnd, Part::Document).sizes((560.0, 120.0), (560.0, 300.0)).many(),
    page!("exceptions", "Exceptions", Menu::Analysis, IconName::CircleX, Part::Analysis),
    page!("anomalies", "Anomalies", Menu::Analysis, IconName::CircleAlert, Part::Analysis),
    page!("compare", "Compare time ranges", Menu::Analysis, IconName::Replace, Part::Analysis),
    page!("field-stats", "Field statistics", Menu::Analysis, IconName::SortAscending, Part::Analysis),
    page!("moment", "Moment", Menu::Analysis, IconName::Calendar, Part::Analysis),
    page!("outliers", "Error outliers", Menu::Analysis, IconName::TriangleAlert, Part::Analysis),
    page!("patterns", "Patterns", Menu::Analysis, IconName::WholeWord, Part::Analysis),
    page!("query-results", "Query results", Menu::Analysis, IconName::Search, Part::Analysis),
    page!("saved-queries", "Saved queries", Menu::Analysis, IconName::Star, Part::Side),
    page!("store", "Store", Menu::Core, IconName::HardDrive, Part::Status),
    page!("traces", "Traces", Menu::Analysis, IconName::Network, Part::Analysis),
    page!("note-image", "Image notes", Menu::Analysis, IconName::Frame, Part::Document),
    page!("notes", "Notes", Menu::Analysis, IconName::BookOpen, Part::Side),
    page!("playbooks", "Playbooks", Menu::Core, IconName::Check, Part::Side),
    page!("problems", "Problems", Menu::Core, IconName::TriangleAlert, Part::Status),
    page!("video", "Video", Menu::Diagnostics, IconName::Play, Part::Document),
    page!("live-alerts", "Alerts", Menu::Live, IconName::TriangleAlert, Part::Analysis),
    page!("tail-status", "Tail status", Menu::Live, IconName::RefreshCw, Part::Analysis),
    page!("watched-folders", "Watched folders", Menu::Tools, IconName::FolderOpen, Part::Analysis),
    page!("markers", "Markers", Menu::Analysis, IconName::Palette, Part::Analysis),
    page!("parsers", "Parsers", Menu::Analysis, IconName::CaseSensitive, Part::Document),
    page!("profile", "Profile", Menu::Core, IconName::Settings2, Part::Document).sizes((360.0, 240.0), (640.0, 400.0)),
    page!("dashboards", "Dashboards", Menu::Sharing, IconName::LayoutDashboard, Part::Document),
    page!("report", "Report", Menu::Sharing, IconName::FileText, Part::Document),
    page!("config-diff", "Configuration diff", Menu::Tools, IconName::Replace, Part::Document),
    page!("event-log-follower", "Event Log Follower", Menu::Tools, IconName::FileText, Part::Document),
    page!("perfmon", "Performance Monitor", Menu::Tools, IconName::ChartPie, Part::Document),
    page!("process-monitor", "Process Monitor", Menu::Tools, IconName::Cpu, Part::Document),
    page!("registry", "Registry", Menu::Plugins, IconName::Folder, Part::Document).sizes((420.0, 300.0), (700.0, 600.0)),
    page!("collection-runs", "Collection runs", Menu::Tools, IconName::FolderClosed, Part::Status),
    page!("collection-schedules", "Collection schedules", Menu::Tools, IconName::Calendar, Part::Document),
    page!("dump-capture", "Create dump", Menu::Tools, IconName::Plus, Part::Document),
    page!("dump", "Dump", Menu::Diagnostics, IconName::MemoryStick, Part::Document),
    page!("umdh", "UMDH heap growth", Menu::Diagnostics, IconName::MemoryStick, Part::Document),
    page!("profiling-butterfly", "Callers and callees", Menu::Palette, IconName::ChevronsUpDown, Part::Side),
    page!("profiling-captures", "Captures", Menu::Profiling, IconName::Folder, Part::Side),
    page!("profiling-compare", "Compare profiles", Menu::Profiling, IconName::Replace, Part::Document),
    page!("profiling-findings", "Profile findings", Menu::Profiling, IconName::CircleAlert, Part::Side),
    page!("profiling-flame", "Flame graph", Menu::Profiling, IconName::Sun, Part::Document),
    page!("profiling-heap", "Memory", Menu::Profiling, IconName::MemoryStick, Part::Document),
    page!("profiling-hotspots", "Hotspots", Menu::Profiling, IconName::Cpu, Part::Document),
    page!("profiling-inverted", "Inverted tree", Menu::Palette, IconName::ArrowUp, Part::Document),
    page!("profiling-threads", "Thread timeline", Menu::Profiling, IconName::GalleryVerticalEnd, Part::Analysis),
    page!("profiling-tree", "Call tree", Menu::Profiling, IconName::ArrowDown, Part::Document),
    page!("jobs", "Jobs", Menu::Core, IconName::LoaderCircle, Part::Status),
    page!("notifications", "Notifications", Menu::Core, IconName::Bell, Part::Status),
    page!("diagnostics-report", "Diagnostics report", Menu::Diagnostics, IconName::FileText, Part::Document),
    page!("error-snapshots", "Error snapshots", Menu::Diagnostics, IconName::File, Part::Status),
    page!("plugins", "Plugins", Menu::Plugins, IconName::Asterisk, Part::Status),
    page!("ai-chat", "AI assistant", Menu::Ai, IconName::Bot, Part::Side),
    page!("ai-image", "Image", Menu::Ai, IconName::Frame, Part::Side),
];

/// The page with this name.
pub fn of(id: &str) -> Option<&'static Page> {
    PAGES.iter().find(|page| page.id == id)
}

/// Tells the kit which pages there are. Once, before the first window.
pub fn start(cx: &mut App) {
    dock::start(PAGES.iter().map(|page| (page.makes)(page)).collect(), cx);
}

fn later(page: &'static Page) -> Kind {
    page.kind(|_, before, _, cx| {
        let before = before.clone();
        cx.new(|cx| Later {
            before,
            focus: cx.focus_handle(),
        })
    })
}

/// Stands where a page will be. What a saved arrangement holds for it goes on to the real one.
struct Later {
    before: Before,
    focus: FocusHandle,
}

impl Render for Later {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        gpui::div()
            .size_full()
            .track_focus(&self.focus)
            .bg(Theme::get(cx).colors.surface_1)
            .child(Instead::nothing("later", "Comes later", "This page isn't built yet."))
    }
}

impl Focusable for Later {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Content for Later {
    fn save(&self, _: &App) -> serde_json::Value {
        self.before.state.clone()
    }

    fn typed(&self, _: &App) -> Typed {
        self.before.typed.clone().map_or(Typed::Nothing, Typed::OnlyHere)
    }

    fn discard(&mut self, _: &mut Context<Self>) {
        self.before.typed = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// The views of Debrief 1, read in its source at 2844d08895. "What's new" is missing: it opens the page of the release now.
    const OLD: &str = "\
        home | Home
        events | Events
        inspector | Inspector
        metrics | Metrics
        runs | Runs
        timeline | Timeline
        exceptions | Exceptions
        anomalies | Anomalies
        compare | Compare time ranges
        field-stats | Field statistics
        moment | Moment
        outliers | Error outliers
        patterns | Patterns
        query-results | Query results
        saved-queries | Saved queries
        store | Store
        traces | Traces
        note-image | Image notes
        notes | Notes
        playbooks | Playbooks
        problems | Problems
        video | Video
        live-alerts | Alerts
        tail-status | Tail status
        watched-folders | Watched folders
        markers | Markers
        parsers | Parsers
        profile | Profile
        dashboards | Dashboards
        report | Report
        config-diff | Configuration diff
        event-log-follower | Event Log Follower
        perfmon | Performance Monitor
        process-monitor | Process Monitor
        registry | Registry
        collection-runs | Collection runs
        collection-schedules | Collection schedules
        dump-capture | Create dump
        dump | Dump
        umdh | UMDH heap growth
        profiling-butterfly | Callers and callees
        profiling-captures | Captures
        profiling-compare | Compare profiles
        profiling-findings | Profile findings
        profiling-flame | Flame graph
        profiling-heap | Memory
        profiling-hotspots | Hotspots
        profiling-inverted | Inverted tree
        profiling-threads | Thread timeline
        profiling-tree | Call tree
        jobs | Jobs
        notifications | Notifications
        diagnostics-report | Diagnostics report
        error-snapshots | Error snapshots
        plugins | Plugins
        ai-chat | AI assistant
        ai-image | Image";

    #[test]
    fn every_view_of_debrief_1_has_a_page_with_its_title() {
        let old: BTreeSet<_> = OLD.lines().map(|line| line.trim().split_once(" | ").unwrap()).collect();
        let new: BTreeSet<_> = PAGES.iter().map(|page| (page.id, page.title)).collect();
        assert_eq!(old.len(), 57);
        assert_eq!(new, old);
    }

    /// The person's text and the page's place wait for the page that will be built.
    #[gpui::test]
    fn a_page_that_comes_later_keeps_what_an_arrangement_holds_for_it(cx: &mut gpui::TestAppContext) {
        let before = Before {
            state: serde_json::json!({ "scrolled": 12 }),
            typed: Some("half a note".into()),
        };
        cx.update(|cx| {
            let page = cx.new(|cx| Later {
                before,
                focus: cx.focus_handle(),
            });
            let (state, typed) = (page.read(cx).save(cx), page.read(cx).typed(cx));
            assert_eq!(state, serde_json::json!({ "scrolled": 12 }));
            assert_eq!(typed, Typed::OnlyHere("half a note".into()));
            page.update(cx, |page, cx| page.discard(cx));
            assert_eq!(page.read(cx).typed(cx), Typed::Nothing);
        });
    }

    /// The kit takes a panel out of an arrangement whose name it can't read.
    #[test]
    fn each_page_has_a_name_of_its_own_that_an_arrangement_can_hold() {
        let names: BTreeSet<_> = PAGES.iter().map(|page| page.id).collect();
        assert_eq!(names.len(), PAGES.len());
        for page in &PAGES {
            assert!(paddock_panels::Panel::parse(page.panel).is_ok(), "{}", page.panel);
            assert_eq!(of(page.id).map(|found| found.panel), Some(page.panel));
        }
    }

    /// The menus put some pages first, by name.
    #[test]
    fn the_pages_that_stand_first_in_a_menu_are_in_that_menu() {
        for (menu, names) in debrief_view::menus::FIRST {
            for name in names {
                assert_eq!(of(name).map(|page| page.menu), Some(menu), "{name}");
            }
        }
    }

    /// A command that shows a page does it, and each name here is one that there is.
    #[test]
    fn every_command_called_show_shows_its_page() {
        let named = debrief_view::commands::all().filter(|c| c.id.ends_with(".show") || c.id.ends_with(".showUmdh"));
        let without: Vec<&str> = named.map(|c| c.id).filter(|id| shown_by(id).is_none()).collect();
        assert_eq!(without, [""; 0]);
        for (command, page) in SHOWN_BY {
            assert!(
                debrief_view::commands::of(command).is_some() && of(page).is_some(),
                "{command}, {page}"
            );
        }
    }
}
