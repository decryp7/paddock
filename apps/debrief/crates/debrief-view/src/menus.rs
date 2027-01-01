//! What stands in the menus: made from the commands and pages that there are, and from what is switched on. The menu bar of the window and the one
//! of macOS both show this. Here are only names and order; `commands.rs` has the texts and the keys.

use std::borrow::Cow;

/// So many projects and so many files stand under "Open recent".
const RECENT: (usize, usize) = (5, 10);

/// A line of a menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    /// Something to click.
    Do {
        /// The name of a command, or one that begins with "view:", "win:", "popout:" or "recent:".
        id: String,
        /// What the line says.
        label: String,
        /// Its keys, such as "Mod+O".
        keys: Option<String>,
        /// Whether it is switched on, when it is a switch.
        on: Option<bool>,
    },
    /// A menu in the menu.
    Menu(Menu),
    /// Lines with a heading.
    Group {
        /// The heading.
        label: String,
        /// The lines.
        lines: Vec<Line>,
    },
    /// A line between groups.
    Rule,
}

/// A menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Menu {
    /// Its name. macOS knows `app`, `edit`, `window` and `help`.
    pub id: String,
    /// What it says.
    pub label: String,
    /// Its lines.
    pub lines: Vec<Line>,
}

/// Where a page stands in the menu "View".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "each is the name of a menu")]
pub enum Place {
    /// At the top.
    Core,
    Analysis,
    Live,
    Profiling,
    Tools,
    Sharing,
    Diagnostics,
    Plugins,
    Ai,
    /// Nowhere. The page is opened from other pages and from the palette.
    Palette,
}

/// A page that can be shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page<'a> {
    /// Its name.
    pub id: &'a str,
    /// What its tab says.
    pub title: &'a str,
    /// Where it stands.
    pub place: Place,
    /// The plugin that brings it.
    pub plugin: Option<&'a str>,
    /// Whether it is shown now.
    pub open: bool,
}

/// What the lines of files show of the source colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SourceColours {
    /// Each file has one.
    #[default]
    File,
    /// Each instance has one.
    Instance,
    /// There are none.
    Off,
}

/// A command, as far as a menu needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    /// What it is called.
    pub title: Cow<'static, str>,
    /// Its keys.
    pub keys: Option<Cow<'static, str>>,
}

/// All that the menus depend on.
pub struct State<'a> {
    /// The command with this name. None: it can't be done here, so no menu has it.
    pub command: &'a dyn Fn(&str) -> Option<Known>,
    /// The pages, in their order.
    pub pages: &'a [Page<'a>],
    /// Whether the files stand at the left edge.
    pub explorer: bool,
    /// The name of the chosen look. None: the one of the system.
    pub look: Option<&'a str>,
    /// Dark or light. None: as the system.
    pub dark: Option<bool>,
    /// What the source colours stand for.
    pub colours: SourceColours,
    /// The number of the perspective that is shown.
    pub perspective: Option<u8>,
    /// Whether times are shown in UTC.
    pub utc: bool,
    /// Whether only marked events are shown.
    pub marked_only: bool,
    /// What "Undo" and "Redo" take back.
    pub undo: Option<&'a str>,
    /// What "Redo" does again.
    pub redo: Option<&'a str>,
    /// The windows: name, title, and whether it is this one.
    pub windows: &'a [(&'a str, &'a str, bool)],
    /// The pages in windows of their own: name and title.
    pub popouts: &'a [(&'a str, &'a str)],
    /// The projects opened lately, the newest first: path and name.
    pub projects: &'a [(&'a str, &'a str)],
    /// The files and folders opened lately, the newest first.
    pub files: &'a [&'a str],
    /// The menu bar is the one of macOS: what stands in the program's own menu there isn't in the others.
    pub mac: bool,
}

type Is = fn(&State<'_>) -> bool;

/// What a menu is made of.
enum Part {
    Rule,
    /// A command with its own title.
    Do(&'static str),
    /// A command that is called differently here.
    As(&'static str, &'static str),
    /// The same, but not on macOS, where the program's own menu has it.
    NotMac(&'static str, Option<&'static str>),
    /// A command whose words say more.
    Says(&'static str, fn(&State<'_>) -> String),
    /// A switch.
    Turns(&'static str, &'static str, Is),
    /// A menu in the menu.
    Menu(&'static str, &'static str, &'static [Part]),
    /// The pages of this place.
    Pages(Place),
    Recent,
    Perspectives,
    Windows,
    /// A line that no command stands behind.
    Own(&'static str, &'static str),
}
use Part::{As, Do, Menu as Sub, NotMac, Own, Pages, Perspectives, Recent, Rule, Says, Turns, Windows};

/// The menus, from left to right and from top to bottom.
const MENUS: [(&str, &str, &[Part]); 8] = [
    (
        "app",
        "Debrief",
        &[
            As("help.about", "About Debrief"),
            As("help.checkForUpdates", "Check for updates…"),
            Rule,
            As("settings.open", "Settings…"),
            Rule,
            As("app.quit", "Quit Debrief"),
        ],
    ),
    (
        "file",
        "File",
        &[
            Do("project.new"),
            Do("window.new"),
            Rule,
            Do("file.openFiles"),
            Do("file.openFolder"),
            Do("live.open"),
            Do("profiling.open"),
            Do("dumps.open"),
            Do("dumps.openUmdh"),
            Do("video.open"),
            Do("project.open"),
            Recent,
            Rule,
            Do("project.save"),
            Do("project.saveAs"),
            Do("share.redactedCopy"),
            Rule,
            Do("file.reimport"),
            Do("folder.setupAnalysis"),
            Rule,
            Do("file.export"),
            Do("report.export"),
            Rule,
            Do("file.close"),
            Do("window.close"),
            Rule,
            NotMac("app.quit", None),
        ],
    ),
    (
        "edit",
        "Edit",
        &[
            Says("edit.undo", |s| {
                s.undo.map_or("Undo (nothing to undo)".into(), |what| format!("Undo {what}"))
            }),
            Says("edit.redo", |s| {
                s.redo.map_or("Redo (nothing to redo)".into(), |what| format!("Redo {what}"))
            }),
            Rule,
            Do("edit.copy"),
            Do("edit.copyJson"),
            Rule,
            Do("edit.pasteLog"),
            Rule,
            Do("edit.find"),
        ],
    ),
    (
        "view",
        "View",
        &[
            Turns("view.toggleSidebar", "Explorer", |s| s.explorer),
            Own("menu.fields", "Fields"),
            Pages(Place::Core),
            Do("timeline.new"),
            Rule,
            Sub("view.analysis", "Analysis", &[Pages(Place::Analysis)]),
            Sub("view.live", "Live", &[Do("live.toggle"), Rule, Pages(Place::Live)]),
            Sub("view.profiling", "Profiling", &[Pages(Place::Profiling)]),
            Sub("view.tools", "Tools", &[Pages(Place::Tools)]),
            Sub("view.sharing", "Sharing", &[Pages(Place::Sharing)]),
            Sub("view.diagnostics", "Diagnostics", &[Pages(Place::Diagnostics)]),
            Sub("view.plugins", "Plugins", &[Pages(Place::Plugins)]),
            Sub("view.ai", "AI", &[Pages(Place::Ai), As("ai.setup", "Connect to Pitwall…")]),
            Rule,
            Own("menu.otherWindows", "Other windows…"),
            Rule,
            Sub(
                "view.theme",
                "Theme",
                &[
                    Turns("view.theme.system", "Follow system", |s| s.look.is_none()),
                    Turns("view.theme.calm", "Calm", |s| s.look == Some("calm")),
                    Turns("view.theme.console", "Console", |s| s.look == Some("console")),
                    Turns("view.theme.precision", "Precision", |s| s.look == Some("precision")),
                    Turns("view.theme.contrast", "High contrast", |s| s.look == Some("contrast")),
                    Rule,
                    Turns("view.scheme.system", "System", |s| s.dark.is_none()),
                    Turns("view.scheme.dark", "Dark", |s| s.dark == Some(true)),
                    Turns("view.scheme.light", "Light", |s| s.dark == Some(false)),
                ],
            ),
            Sub(
                "view.sourceColors",
                "Source colours",
                &[
                    Turns("view.sourceColors.source", "By file", |s| s.colours == SourceColours::File),
                    Turns("view.sourceColors.instance", "By instance", |s| {
                        s.colours == SourceColours::Instance
                    }),
                    Turns("view.sourceColors.off", "Off", |s| s.colours == SourceColours::Off),
                ],
            ),
        ],
    ),
    (
        "analyze",
        "Analyze",
        &[
            Do("analyze.search"),
            As("query.focus", "Focus query bar"),
            Do("markers.highlight"),
            Turns("analyze.markedOnly", "Marked events only", |s| s.marked_only),
            Do("analyze.clearFilters"),
            Rule,
            Do("analyze.fit"),
            Do("analyze.back"),
            Do("analyze.forward"),
            Do("nav.back"),
            Do("nav.forward"),
            Sub(
                "analyze.timezone",
                "Time zone",
                &[Turns("analyze.utc", "UTC", |s| s.utc), Turns("analyze.local", "Local", |s| !s.utc)],
            ),
            Rule,
            Do("moment.analyse"),
            As("moment.selected", "Analyse the selected range"),
            Sub(
                "analyze.compare",
                "Compare time ranges",
                &[
                    As("compare.previous", "Current range vs previous"),
                    As("compare.beforeAfter", "Before / after selected time"),
                ],
            ),
            Do("fieldstats.show"),
            Rule,
            Sub(
                "analyze.ai",
                "AI",
                &[
                    As("ai.query", "Ask AI to write a query…"),
                    As("ai.summarize", "Summarize this range"),
                    As("ai.rootCauses", "Find likely root causes"),
                ],
            ),
            Rule,
            Do("live.resume"),
            Do("live.rules"),
            Rule,
            Do("report.new"),
            Sub(
                "analyze.report",
                "Add to report",
                &[
                    As("incident.build", "Incident summary…"),
                    Rule,
                    As("report.addSelected", "Selected event"),
                    As("report.addNotes", "Notes"),
                    As("report.addTimeline", "Timeline"),
                    As("report.addAnnotations", "Annotations"),
                    As("report.addQueryTable", "Query result"),
                    As("report.addFindings", "Health-check findings"),
                    As("report.addAnomalies", "Anomalies as findings"),
                ],
            ),
        ],
    ),
    (
        "tools",
        "Tools",
        &[
            Do("tools.collect"),
            Do("dumps.capture"),
            Do("diagnostics.capture"),
            Rule,
            Do("parsers.manage"),
            Rule,
            Do("app.restartElevated"),
            Rule,
            NotMac("settings.open", Some("Settings…")),
        ],
    ),
    (
        "window",
        "Window",
        &[
            Sub(
                "window.perspectives",
                "Perspectives",
                &[
                    Perspectives,
                    Rule,
                    Do("window.layout.save"),
                    Rule,
                    Do("window.layout.manage"),
                    Do("window.layout.reset"),
                ],
            ),
            Rule,
            Do("window.autoHideAll"),
            Do("window.pinAll"),
            Do("window.closeAllDocuments"),
            Rule,
            Do("window.float"),
            Do("window.popOut"),
            Do("window.fullScreen"),
            Rule,
            Windows,
        ],
    ),
    (
        "help",
        "Help",
        &[
            As("help.welcome", "Welcome"),
            Do("help.demo"),
            Do("help.tour"),
            Do("help.shortcuts"),
            Rule,
            As("help.whatsNew", "What's new"),
            Rule,
            Do("help.reportProblem"),
            Do("help.activityLog"),
            As("help.clearCache", "Clear cache…"),
            Do("app.restartSafeMode"),
            Do("app.restartNormally"),
            Rule,
            NotMac("help.checkForUpdates", Some("Check for updates…")),
            As("help.notices", "Third-party notices"),
            NotMac("help.about", Some("About Debrief")),
        ],
    ),
];

/// Pages that stand first in their menu, in this order. The others follow: at the top of "View" at once, in "Analysis" below a line.
const FIRST: [(Place, &[&str]); 2] = [
    (
        Place::Core,
        &["inspector", "timeline", "events", "metrics", "query", "home", "profile"],
    ),
    (
        Place::Analysis,
        &[
            "query-results",
            "moment",
            "anomalies",
            "patterns",
            "exceptions",
            "outliers",
            "compare",
            "field-stats",
            "traces",
        ],
    ),
];

/// The menus for this state. What can't be done isn't there, and neither is a menu that has nothing in it.
pub fn menus(state: &State<'_>) -> Vec<Menu> {
    MENUS
        .iter()
        .filter(|(id, ..)| *id != "app" || state.mac)
        .filter_map(|(id, label, parts)| menu(state, id, label, parts))
        .collect()
}

/// The names of all commands that the menus can hold, each once.
pub fn placed() -> Vec<String> {
    fn of(parts: &[Part], out: &mut Vec<String>) {
        for part in parts {
            match part {
                Do(id) | As(id, _) | NotMac(id, _) | Says(id, _) | Turns(id, ..) => out.push((*id).into()),
                Sub(_, _, parts) => of(parts, out),
                Perspectives => out.extend(PERSPECTIVES.map(perspective)),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    MENUS.iter().for_each(|(_, _, parts)| of(parts, &mut out));
    out.sort();
    out.dedup();
    out
}

/// The numbers of the perspectives.
const PERSPECTIVES: [u8; 9] = [1, 2, 3, 4, 5, 6, 7, 8, 9];

fn perspective(n: u8) -> String {
    format!("window.perspective.{n}")
}

fn menu(state: &State<'_>, id: &str, label: &str, parts: &[Part]) -> Option<Menu> {
    let lines = tidy(parts.iter().flat_map(|part| lines(state, part)));
    (!lines.is_empty()).then(|| Menu {
        id: id.into(),
        label: label.into(),
        lines,
    })
}

/// Takes out lines between nothing: at the beginning, at the end, and one behind another.
fn tidy(all: impl Iterator<Item = Line>) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    for line in all {
        if line != Line::Rule || out.last().is_some_and(|last| *last != Line::Rule) {
            out.push(line);
        }
    }
    if out.last() == Some(&Line::Rule) {
        out.pop();
    }
    out
}

fn plain(id: String, label: &str, on: Option<bool>) -> Line {
    Line::Do {
        id,
        label: label.into(),
        keys: None,
        on,
    }
}

fn lines(state: &State<'_>, part: &Part) -> Vec<Line> {
    let command = |id: &str, label: Option<&str>, on: Option<bool>| {
        let known = (state.command)(id)?;
        Some(Line::Do {
            id: id.into(),
            label: label.map_or_else(|| known.title.into_owned(), Into::into),
            keys: known.keys.map(Cow::into_owned),
            on,
        })
    };
    let one = |line: Option<Line>| line.into_iter().collect();
    match part {
        Rule => vec![Line::Rule],
        Do(id) => one(command(id, None, None)),
        As(id, label) => one(command(id, Some(label), None)),
        NotMac(id, label) => one(command(id, *label, None).filter(|_| !state.mac)),
        Says(id, words) => one(command(id, Some(&words(state)), None)),
        Turns(id, label, on) => one(command(id, Some(label), Some(on(state)))),
        Sub(id, label, parts) => one(menu(state, id, label, parts).map(Line::Menu)),
        Own(id, label) => vec![plain((*id).into(), label, None)],
        Perspectives => PERSPECTIVES
            .into_iter()
            .filter_map(|n| command(&perspective(n), None, Some(state.perspective == Some(n))))
            .collect(),
        Pages(place) => pages(state, *place),
        Recent => one(recent(state).map(Line::Menu)),
        Windows => windows(state),
    }
}

fn page(page: &Page<'_>) -> Line {
    let label = match page.id {
        "profile" => "Profile editor",
        "plugins" => "Manage plugins",
        "ai-chat" => "Chat",
        _ => page.title,
    };
    plain(format!("view:{}", page.id), label, Some(page.open))
}

fn pages(state: &State<'_>, place: Place) -> Vec<Line> {
    let all: Vec<&Page<'_>> = state.pages.iter().filter(|page| page.place == place).collect();
    if place == Place::Plugins {
        return plugins(&all);
    }
    let first = FIRST.iter().find(|(of, _)| *of == place).map_or(&[][..], |(_, first)| first);
    let known = first.iter().filter_map(|id| all.iter().find(|page| page.id == *id));
    let rule = (place == Place::Analysis).then_some(Line::Rule);
    let others = all.iter().filter(|page| !first.contains(&page.id));
    known
        .map(|known| page(known))
        .chain(rule)
        .chain(others.map(|other| page(other)))
        .collect()
}

/// The page with all plugins, and then the pages of each plugin below its name.
fn plugins(all: &[&Page<'_>]) -> Vec<Line> {
    let (manage, others): (Vec<&Page<'_>>, Vec<&Page<'_>>) = all.iter().partition(|page| page.id == "plugins");
    let mut by: std::collections::BTreeMap<(String, &str), Vec<Line>> = std::collections::BTreeMap::new();
    for other in others {
        let name = other.plugin.unwrap_or("Other plugins");
        by.entry((name.to_lowercase(), name)).or_default().push(page(other));
    }
    let groups = by.into_iter().map(|((_, name), lines)| Line::Group { label: name.into(), lines });
    manage.into_iter().map(page).chain([Line::Rule]).chain(groups).collect()
}

/// The end of a path, such as "web01/orders.clef".
fn end(path: &str) -> String {
    let parts: Vec<&str> = path.split(['/', '\\']).filter(|part| !part.is_empty()).collect();
    match &parts[..] {
        [] => path.into(),
        [.., folder, file] => format!("{folder}/{file}"),
        [file] => (*file).into(),
    }
}

fn recent(state: &State<'_>) -> Option<Menu> {
    let project = |(path, name): &(&str, &str)| plain(format!("recent:project:{path}"), name, None);
    let file = |path: &&str| plain(format!("recent:file:{path}"), &end(path), None);
    let projects = state.projects.iter().take(RECENT.0).map(project);
    let files = state.files.iter().take(RECENT.1).map(file);
    let clear = plain("menu.recentClear".into(), "Clear recent", None);
    let lines = projects.chain([Line::Rule]).chain(files).chain([Line::Rule, clear]);
    (!state.projects.is_empty() || !state.files.is_empty()).then(|| Menu {
        id: "file.openRecent".into(),
        label: "Open recent".into(),
        lines: tidy(lines),
    })
}

/// The windows when there are several, and the pages in windows of their own.
fn windows(state: &State<'_>) -> Vec<Line> {
    let window = |(id, title, here): &(&str, &str, bool)| {
        let title = if title.is_empty() { id } else { title };
        plain(format!("win:{id}"), title, Some(*here))
    };
    let popout = |(id, title): &(&str, &str)| plain(format!("popout:{id}"), title, None);
    let several = state.windows.len() > 1 || !state.popouts.is_empty();
    let groups = [
        ("Windows", state.windows.iter().filter(|_| several).map(window).collect::<Vec<_>>()),
        ("Pop-out panels", state.popouts.iter().map(popout).collect()),
    ];
    let group = |(label, lines): (&str, Vec<Line>)| Line::Group {
        label: label.into(),
        lines,
    };
    groups.into_iter().filter(|(_, lines)| !lines.is_empty()).map(group).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn a_page<'a>(id: &'a str, title: &'a str, place: Place) -> Page<'a> {
        Page {
            id,
            title,
            place,
            plugin: None,
            open: false,
        }
    }

    /// The pages of the golden files.
    fn all_pages() -> Vec<Page<'static>> {
        let of = |id, title, place, plugin| Page {
            plugin,
            open: ["timeline", "events", "markers"].contains(&id),
            ..a_page(id, title, place)
        };
        vec![
            of("timeline", "Timeline", Place::Core, None),
            of("events", "Events", Place::Core, None),
            of("inspector", "Inspector", Place::Core, None),
            of("profile", "Profile", Place::Core, None),
            of("extra-core", "Extra core", Place::Core, None),
            of("plugins", "Plugins", Place::Plugins, None),
            of("moment", "Moment", Place::Analysis, None),
            of("markers", "Markers", Place::Analysis, None),
            of("live-alerts", "Alerts", Place::Live, None),
            of("profiling.captures", "Captures", Place::Profiling, None),
            of("profiling.inverted", "Inverted tree", Place::Palette, None),
            of("perfmon", "Performance Monitor", Place::Tools, None),
            of("report", "Report", Place::Sharing, None),
            of("error-snapshots", "Error snapshots", Place::Diagnostics, None),
            of("ai-chat", "AI assistant", Place::Ai, None),
            of("registry", "Registry", Place::Plugins, Some("Windows registry")),
            of("evtx", "Event log", Place::Plugins, Some("Windows events")),
        ]
    }

    /// The invented commands of the golden files: each has a title from its name, and every fourth length has keys.
    fn invented(id: &str) -> Option<Known> {
        let keys = id.len().is_multiple_of(4).then(|| format!("Mod+{}", id.len()).into());
        let known = placed().iter().any(|name| name == id);
        known.then(|| Known {
            title: format!("T {id}").into(),
            keys,
        })
    }

    fn state<'a>(pages: &'a [Page<'a>]) -> State<'a> {
        State {
            command: &invented,
            pages,
            explorer: true,
            look: Some("console"),
            dark: Some(true),
            colours: SourceColours::File,
            perspective: Some(1),
            utc: true,
            marked_only: false,
            undo: Some("level filter change"),
            redo: None,
            windows: &[("main", "Debrief", true)],
            popouts: &[],
            projects: &[("/p/a.debrief", "a")],
            files: &["/logs/web01/app.log", "/logs/web02/app.log"],
            mac: false,
        }
    }

    fn written(line: &Line) -> Value {
        match line {
            Line::Rule => json!({"kind": "separator"}),
            Line::Menu(menu) => {
                json!({"kind": "submenu", "id": menu.id, "label": menu.label, "items": menu.lines.iter().map(written).collect::<Vec<_>>()})
            }
            Line::Group { label, lines } => {
                json!({"kind": "group", "label": label, "items": lines.iter().map(written).collect::<Vec<_>>()})
            }
            Line::Do { id, label, keys, on } => {
                let mut out = json!({"kind": "item", "id": id, "label": label});
                let more = [
                    ("keybinding", keys.as_ref().map(|keys| json!(keys))),
                    ("checked", on.map(|on| json!(on))),
                ];
                for (name, value) in more.into_iter().filter_map(|(name, value)| Some((name, value?))) {
                    out[name] = value;
                }
                out
            }
        }
    }

    #[test]
    fn the_menus_are_those_of_the_golden_files() {
        let pages = all_pages();
        let usual = || state(&pages);
        let nothing = |_: &str| None;
        for (name, state, golden) in [
            ("in the window", usual(), include_str!("../tests/golden/menus/menus-in-app.json")),
            (
                "on macOS",
                State { mac: true, ..usual() },
                include_str!("../tests/golden/menus/menus-native.json"),
            ),
            (
                "another state",
                State {
                    look: None,
                    dark: None,
                    colours: SourceColours::Instance,
                    perspective: Some(3),
                    utc: false,
                    marked_only: true,
                    explorer: false,
                    undo: None,
                    redo: Some("clear"),
                    projects: &[],
                    files: &[],
                    windows: &[("main", "Debrief", false), ("w2", "", true)],
                    popouts: &[("markers", "Markers")],
                    ..usual()
                },
                include_str!("../tests/golden/menus/menus-other.json"),
            ),
            (
                "nothing can be done",
                State {
                    command: &nothing,
                    pages: &[],
                    projects: &[],
                    files: &[],
                    ..usual()
                },
                include_str!("../tests/golden/menus/menus-empty.json"),
            ),
        ] {
            let golden: Vec<Value> = serde_json::from_str(golden).unwrap();
            let made = menus(&state);
            assert_eq!(
                made.iter().map(|menu| menu.id.as_str()).collect::<Vec<_>>(),
                golden.iter().map(|menu| menu["id"].as_str().unwrap()).collect::<Vec<_>>()
            );
            for (menu, want) in made.into_iter().zip(golden) {
                let mut got = written(&Line::Menu(menu));
                got.as_object_mut().unwrap().remove("kind");
                assert_eq!(got, want, "{name}");
            }
        }
    }

    /// All names in these lines, those of the menus in them too.
    fn names<'a>(lines: &'a [Line]) -> Vec<&'a str> {
        let of = |line: &'a Line| match line {
            Line::Do { id, .. } => vec![id.as_str()],
            Line::Menu(menu) => [vec![menu.id.as_str()], names(&menu.lines)].concat(),
            Line::Group { lines, .. } => names(lines),
            Line::Rule => Vec::new(),
        };
        lines.iter().flat_map(of).collect()
    }

    #[test]
    fn nothing_stands_twice_and_no_menu_is_too_long() {
        for mac in [false, true] {
            let pages = all_pages();
            let windows = [("a", "Debrief 0", true), ("b", "Debrief 1", false), ("c", "Debrief 2", false)];
            let all = menus(&State {
                mac,
                windows: &windows,
                ..state(&pages)
            });
            let mut all_names: Vec<&str> = all.iter().flat_map(|menu| names(&menu.lines)).collect();
            let count = all_names.len();
            all_names.sort_unstable();
            all_names.dedup();
            assert_eq!((all_names.len(), count > 120), (count, true));
            for menu in &all {
                let high = |line: &Line| if let Line::Group { lines, .. } = line { lines.len() + 1 } else { 1 };
                // On a small screen it must fit.
                assert!(menu.lines.iter().map(high).sum::<usize>() <= 30, "{}", menu.label);
            }
        }
    }

    #[test]
    fn what_was_opened_lately_is_bounded_and_short() {
        let files: Vec<String> = (0..13).map(|n| format!("C:\\logs\\web01\\app-{n}.log")).collect();
        let files: Vec<&str> = files.iter().map(String::as_str).collect();
        let labels = |projects: &[(&str, &str)], files: &[&str]| {
            let menu = recent(&State {
                projects,
                files,
                ..state(&[])
            });
            let label = |line| match line {
                Line::Do { label, .. } => label,
                _ => "-".into(),
            };
            menu.map(|menu| menu.lines.into_iter().map(label).collect::<Vec<_>>())
        };
        let many = labels(&[("/p", "P"); 7], &files).unwrap();
        assert_eq!(
            (many.len(), many[5].as_str(), many[6].as_str(), many[17].as_str()),
            (18, "-", "web01/app-0.log", "Clear recent")
        );
        assert_eq!(labels(&[], &["/a/b.log"]).unwrap(), ["a/b.log", "-", "Clear recent"]);
        assert_eq!(labels(&[], &[]), None);
        for (path, want) in [("single", "single"), ("", ""), ("/", "/"), ("/a/b/c/", "b/c")] {
            assert_eq!(end(path), want);
        }
    }
}
