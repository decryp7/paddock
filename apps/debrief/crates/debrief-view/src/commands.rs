//! All commands: their names, their texts and their keys. A name stays for good, because saved keys and arrangements hold it.
//!
//! Where a command stands in the menus is in `menus.rs`. Finding one by what somebody types is the kit's palette, and so is the refusal of keys
//! that a system doesn't know.

use crate::menus::Known;

/// A command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Command {
    /// Its name.
    pub id: &'static str,
    /// What it is called, in the palette and in the menus.
    pub title: &'static str,
    /// Where the palette says it belongs when no menu has it.
    pub group: &'static str,
    /// Its keys, as somebody finds them at the beginning. `Mod` is Cmd on macOS and Ctrl elsewhere.
    pub keys: Option<&'static str>,
}

/// The commands of each group: name, title and keys.
type Group = (&'static str, &'static [(&'static str, &'static str, &'static str)]);

const ALL: [Group; 21] = [
    (
        "AI",
        &[
            ("ai.chat.show", "AI: Open the assistant chat", ""),
            ("ai.explain", "AI: Explain the selected event", ""),
            ("ai.image.open", "AI: Open an image…", ""),
            ("ai.image.related", "AI: Find logs related to an image…", ""),
            ("ai.propose.extractors", "AI: Propose extractors…", ""),
            ("ai.propose.markers", "AI: Propose markers…", ""),
            ("ai.propose.pipeline", "AI: Propose pipeline steps…", ""),
            ("ai.query", "AI: Ask AI to write a query…", ""),
            ("ai.rootCauses", "AI: Find likely root causes", ""),
            ("ai.setup", "AI: Connect to Pitwall…", ""),
            ("ai.summarize", "AI: Summarize this range", ""),
        ],
    ),
    (
        "Analyze",
        &[
            ("analyze.back", "Previous time range", ""),
            ("analyze.clearFilters", "Clear all filters", ""),
            ("analyze.fit", "Fit time range", ""),
            ("analyze.forward", "Next time range", ""),
            ("analyze.local", "Time in local zone", ""),
            ("analyze.markedOnly", "Marked events only", ""),
            ("analyze.search", "Search events", ""),
            ("analyze.toggleUtc", "Toggle UTC / local time", ""),
            ("analyze.utc", "Time in UTC", ""),
            ("anomalies.show", "Show anomalies", ""),
            ("compare.beforeAfter", "Compare: before / after selected time", ""),
            ("compare.previous", "Compare: current range vs previous", ""),
            ("compare.show", "Compare time ranges", ""),
            ("exceptions.show", "Show exceptions", ""),
            ("fieldstats.show", "Field statistics…", ""),
            ("incident.build", "Report: Incident summary…", ""),
            ("live.resume", "Resume following", ""),
            ("live.rules", "Edit live alert rules…", ""),
            ("moment.analyse", "Analyse this moment", "Mod+Shift+M"),
            ("moment.selected", "Moment: selected range", ""),
            ("outliers.show", "Show error outliers", ""),
            ("patterns.show", "Show patterns", ""),
            ("query.clear", "Query: clear applied query", ""),
            ("query.focus", "Query: focus the search field", "Mod+/"),
            ("query.results", "Query: show results", ""),
            ("query.run", "Query: run", ""),
            ("report.addAnnotations", "Add annotations to report", ""),
            ("report.addAnomalies", "Add anomalies to report as findings", ""),
            ("report.addFindings", "Add health-check findings to report", ""),
            ("report.addNotes", "Add notes to report", ""),
            ("report.addQueryTable", "Add query result to report", ""),
            ("report.addSelected", "Add selected event to report", ""),
            ("report.addTimeline", "Add timeline to report", ""),
            ("report.new", "New incident report", ""),
            ("report.show", "Show report builder", ""),
            ("savedQueries.show", "Show saved queries", ""),
            ("traces.show", "Show traces and requests", ""),
        ],
    ),
    (
        "App",
        &[
            ("app.quit", "Quit Debrief", "Mod+Q"),
            ("app.restartElevated", "Restart as administrator", ""),
            ("app.restartKeepingSession", "Restart and reopen this session", ""),
            ("app.restartNormally", "Restart normally", ""),
            ("app.restartSafeMode", "Restart in safe mode", ""),
        ],
    ),
    (
        "Dumps",
        &[
            ("dumps.show", "Dumps: show the dump", ""),
            ("dumps.showUmdh", "Dumps: UMDH heap growth", ""),
        ],
    ),
    (
        "Edit",
        &[
            ("edit.copy", "Copy", ""),
            ("edit.copyJson", "Copy as JSON", ""),
            ("edit.find", "Find", "Mod+F"),
            ("edit.pasteLog", "Paste as log…", "Mod+Shift+V"),
            ("edit.redo", "Redo", "Mod+Shift+Z"),
            ("edit.undo", "Undo", "Mod+Z"),
        ],
    ),
    (
        "Events",
        &[
            ("skew.adjust", "Adjust clock of the selected event's source…", ""),
            ("skew.reference", "Use selected event as clock reference", ""),
        ],
    ),
    (
        "File",
        &[
            ("dumps.open", "Open dump…", ""),
            ("dumps.openUmdh", "Open UMDH snapshots…", ""),
            ("file.close", "Close workspace", ""),
            ("file.export", "Export events…", "Mod+Shift+E"),
            ("file.openFiles", "Open files…", "Mod+O"),
            ("file.openFolder", "Open folder…", "Mod+Shift+O"),
            ("file.reimport", "Re-import all", ""),
            ("folder.setupAnalysis", "Set up analysis for this folder…", ""),
            ("live.open", "Open for live tail…", ""),
            ("live.toggle", "Toggle live tail", ""),
            ("profiling.etl", "Open process from .etl…", ""),
            ("profiling.open", "Open performance capture…", ""),
            ("project.new", "New project", ""),
            ("project.open", "Open project…", ""),
            ("project.openLast", "Open last project", ""),
            ("project.recent", "Open recent project…", ""),
            ("project.save", "Save project", "Mod+S"),
            ("project.saveAs", "Save project as…", "Mod+Shift+S"),
            ("report.export", "Export report…", ""),
            ("share.bundle.create", "Share as project file…", ""),
            ("share.bundle.open", "Open bundle…", ""),
            ("share.redactedCopy", "Share redacted copy…", ""),
            ("video.open", "Open video…", ""),
            ("visuals.timelinePng", "Export timeline as PNG…", ""),
            ("visuals.timelineSvg", "Export timeline as SVG…", ""),
        ],
    ),
    (
        "Go",
        &[("nav.back", "Go back", "Alt+Left"), ("nav.forward", "Go forward", "Alt+Right")],
    ),
    (
        "Help",
        &[
            ("diagnostics.saveDiagnostics", "Save diagnostics…", ""),
            ("help.about", "About Debrief", ""),
            ("help.activityLog", "Show activity log", ""),
            ("help.checkForUpdates", "Check for updates…", ""),
            ("help.clearCache", "Clear cache…", ""),
            ("help.demo", "Try the demo", ""),
            ("help.editShortcuts", "Edit keyboard shortcuts…", ""),
            ("help.notices", "Third-party notices", ""),
            ("help.reportProblem", "Report a problem…", ""),
            ("help.shortcuts", "Keyboard shortcuts", "F1"),
            ("help.tour", "Take the tour", ""),
            ("help.welcome", "Show welcome", ""),
            ("help.whatsNew", "What's new", ""),
        ],
    ),
    (
        "Markers",
        &[
            ("markers.highlight", "Highlight lines…", ""),
            ("markers.infer", "Infer pattern from selected lines…", ""),
            ("markers.manage", "Manage markers", ""),
        ],
    ),
    (
        "Notes",
        &[
            ("notes.addProject", "Add note to the project…", ""),
            ("notes.addRange", "Add note to the time range…", ""),
            ("notes.addSelected", "Add note to the selected event…", "Mod+D"),
            ("notes.image", "Mark up an image…", ""),
            ("notes.show", "Show notes", ""),
        ],
    ),
    ("Profile", &[("parsers.manage", "Manage parsers…", "")]),
    (
        "Profiling",
        &[
            ("profiling.butterfly", "Profiling: callers and callees", ""),
            ("profiling.captures", "Profiling: show captures", ""),
            (
                "profiling.compare",
                "Profiling: compare with a baseline (differential flame graph)",
                "",
            ),
            ("profiling.findings", "Profiling: findings", ""),
            ("profiling.flame", "Profiling: flame graph", ""),
            ("profiling.heap", "Profiling: memory (heap snapshots)", ""),
            ("profiling.hotspots", "Profiling: hotspots", ""),
            ("profiling.inverted", "Profiling: inverted tree (bottom-up)", ""),
            ("profiling.threads", "Profiling: thread timeline", ""),
            ("profiling.tree", "Profiling: call tree", ""),
        ],
    ),
    ("Registry", &[("registry.show", "Show registry viewer", "")]),
    (
        "Runs",
        &[
            ("runs.setUp", "Set up runs between start and stop markers…", ""),
            ("runs.show", "Show runs", ""),
        ],
    ),
    (
        "Tools",
        &[
            ("diagnostics.capture", "Capture diagnostic screenshot", "Mod+Shift+F12"),
            ("diagnostics.snapshots.show", "Show error snapshots", ""),
            ("dumps.capture", "Create dump of process…", ""),
            ("profiling.dotnet", "Profile .NET process…", ""),
            ("profiling.native", "Profile native process…", ""),
            ("tools.collect", "Collect diagnostics bundle…", ""),
            ("tools.configDiff.show", "Compare configuration files…", ""),
            ("tools.eventlog.show", "Open Event Log Follower", ""),
            ("tools.health.show", "Open plugin health", ""),
            ("tools.monitor.show", "Open Process Monitor", ""),
            ("tools.perfmon.show", "Open Performance Monitor", ""),
            ("tools.runs.show", "Open collection runs", ""),
            ("tools.schedules.show", "Open collection schedules", ""),
        ],
    ),
    ("Video", &[("video.show", "Video: show", "")]),
    (
        "View",
        &[
            ("dashboards.addTile", "Dashboard: add tile…", ""),
            ("dashboards.edit", "Dashboard: toggle edit mode", ""),
            ("dashboards.show", "Show dashboards", ""),
            ("dashboards.wall", "Dashboard: wall mode", ""),
            ("jobs.clearFinished", "Jobs: Clear finished", ""),
            ("jobs.show", "View: Jobs", ""),
            ("knownIssues.check", "Problems: Check known issues", ""),
            ("live.alerts", "Show live alerts", ""),
            ("live.status", "Show tail status", ""),
            ("notifications.markAllRead", "Notifications: Mark all read", ""),
            ("notifications.show", "View: Notifications", ""),
            ("palette.open", "Show all commands", "Mod+K"),
            ("playbooks.new", "Playbooks: New playbook", ""),
            ("playbooks.show", "View: Playbooks", ""),
            ("problems.refresh", "Problems: Refresh", ""),
            ("problems.show", "View: Problems", ""),
            ("search.everything", "Search everything…", "Mod+Shift+F"),
            ("settings.appearance", "Open settings: Appearance", ""),
            ("settings.diagnostics", "Open settings: Diagnostics", ""),
            ("settings.open", "Open settings", "Mod+,"),
            ("share.redactedView.toggle", "Toggle redacted view", "Mod+Shift+X"),
            ("share.redaction.settings", "Redaction settings…", ""),
            ("store.show", "Open Store", ""),
            ("store.sql", "Open SQL console", ""),
            ("timeline.new", "New timeline", ""),
            ("view.focusEvents", "Focus events grid", "Mod+Shift+G"),
            ("view.focusNextRegion", "Focus next region", "F6"),
            ("view.focusPreviousRegion", "Focus previous region", "Shift+F6"),
            ("view.focusSidebar", "Focus side bar", "Mod+0"),
            ("view.home", "Show Home", ""),
            ("view.resetLayout", "Reset layout", ""),
            ("view.scheme.dark", "Colour scheme: dark", ""),
            ("view.scheme.light", "Colour scheme: light", ""),
            ("view.scheme.system", "Colour scheme: system", ""),
            ("view.sourceColors.instance", "Source colours: by instance", ""),
            ("view.sourceColors.off", "Source colours: off", ""),
            ("view.sourceColors.source", "Source colours: by file", ""),
            ("view.theme.calm", "Theme: Calm", ""),
            ("view.theme.console", "Theme: Console", ""),
            ("view.theme.contrast", "Theme: High contrast", ""),
            ("view.theme.precision", "Theme: Precision", ""),
            ("view.theme.system", "Theme: Follow system", ""),
            ("view.toggleSidebar", "Toggle sidebar", "Mod+B"),
        ],
    ),
    (
        "Web",
        &[("browser.searchSelected", "Web: Search the web for the selected event…", "")],
    ),
    (
        "Window",
        &[
            ("window.autoHide", "Auto hide / pin tool window", "Ctrl+Alt+H"),
            ("window.autoHideAll", "Auto hide all tool windows", ""),
            ("window.close", "Close window", ""),
            ("window.closeAllDocuments", "Close all documents", ""),
            ("window.float", "Float panel", ""),
            ("window.fullScreen", "Full screen", "Shift+Alt+Enter"),
            (
                "window.fullScreenMode.both",
                "Full screen does: hide tool windows and chrome, and OS full screen",
                "",
            ),
            (
                "window.fullScreenMode.chrome",
                "Full screen does: hide tool windows and chrome only",
                "",
            ),
            ("window.fullScreenMode.os", "Full screen does: OS full screen only", ""),
            ("window.layout.manage", "Manage perspectives…", ""),
            ("window.layout.reset", "Reset perspective", ""),
            ("window.layout.save", "Save current as perspective…", ""),
            ("window.new", "New window", "Mod+Shift+N"),
            ("window.next", "Switch to next window", ""),
            ("window.panelMenu", "Panel menu (window position)", "Alt+-"),
            ("window.perspective.1", "Perspective: Investigate", "Mod+1"),
            ("window.perspective.2", "Perspective: Profiling", "Mod+2"),
            ("window.perspective.3", "Perspective: Live", "Mod+3"),
            ("window.perspective.4", "Perspective: Diagnostics", "Mod+4"),
            ("window.perspective.5", "Perspective: 5", "Mod+5"),
            ("window.perspective.6", "Perspective: 6", "Mod+6"),
            ("window.perspective.7", "Perspective: 7", "Mod+7"),
            ("window.perspective.8", "Perspective: 8", "Mod+8"),
            ("window.perspective.9", "Perspective: 9", "Mod+9"),
            ("window.pinAll", "Pin all tool windows", ""),
            ("window.popOut", "Pop out to window", "Ctrl+Alt+O"),
            ("window.switcher", "Switch panel (Ctrl+Tab)", ""),
        ],
    ),
    ("Workspace", &[("watched.show", "Show watched folders", "")]),
];

/// All commands.
pub fn all() -> impl Iterator<Item = Command> {
    ALL.iter().flat_map(|(group, commands)| {
        commands.iter().map(|(id, title, keys)| Command {
            id,
            title,
            group,
            keys: Some(*keys).filter(|keys| !keys.is_empty()),
        })
    })
}

/// The command with this name.
pub fn of(id: &str) -> Option<Command> {
    all().find(|command| command.id == id)
}

/// The same, for the menus.
pub fn known(id: &str) -> Option<Known> {
    of(id).map(|command| Known {
        title: command.title.into(),
        keys: command.keys.map(Into::into),
    })
}

/// What is said when somebody starts a command that no page carries out yet. It is never silent.
pub fn not_yet(command: &Command) -> String {
    format!("\u{201c}{}\u{201d} isn't there yet.", command.title.trim_end_matches('…'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menus::placed;
    use std::collections::{BTreeMap, BTreeSet};

    /// Keys as both systems see them: `Mod` is the command key on one and Ctrl on the other.
    fn pressed(keys: &str, main: &str) -> BTreeSet<String> {
        keys.split('+')
            .map(|key| if key == "Mod" { main } else { key }.to_lowercase())
            .collect()
    }

    /// Commands that would have the same keys on a system.
    fn clashes(commands: &[Command]) -> Vec<[&'static str; 2]> {
        let mut out = Vec::new();
        for main in ["Cmd", "Ctrl"] {
            let mut by: BTreeMap<BTreeSet<String>, &str> = BTreeMap::new();
            for command in commands {
                let Some(keys) = command.keys else { continue };
                if let Some(other) = by.insert(pressed(keys, main), command.id) {
                    out.push([other, command.id]);
                }
            }
        }
        out
    }

    #[test]
    fn every_name_stands_once_and_has_its_words() {
        let names: BTreeSet<&str> = all().map(|command| command.id).collect();
        // `commands.txt` holds the names that were ever given, those of Debrief 1 too: saved keys and arrangements know them.
        let given: BTreeSet<&str> = include_str!("commands.txt").lines().collect();
        assert_eq!(given.difference(&names).collect::<Vec<_>>(), [&""; 0], "these are missing");
        assert_eq!(
            names.difference(&given).collect::<Vec<_>>(),
            [&""; 0],
            "these belong into the list too"
        );
        assert_eq!(all().count(), names.len());
        for command in all() {
            assert!(!command.title.is_empty() && command.title.trim() == command.title, "{}", command.id);
        }
    }

    #[test]
    fn every_command_of_the_menus_is_known() {
        let lost: Vec<String> = placed().into_iter().filter(|id| of(id).is_none()).collect();
        assert_eq!(lost, [""; 0]);
    }

    #[test]
    fn no_two_commands_have_the_same_keys() {
        let all: Vec<Command> = all().collect();
        assert_eq!(clashes(&all), [[""; 2]; 0]);
        // It sees one, also when only one system has it.
        let with = |id, keys| Command {
            id,
            title: "x",
            group: "x",
            keys: Some(keys),
        };
        assert_eq!(clashes(&[with("a", "Mod+Shift+F"), with("b", "Shift+Mod+F")]), [["a", "b"]; 2]);
        assert_eq!(clashes(&[with("a", "Mod+F"), with("b", "Ctrl+F")]), [["a", "b"]]);
        assert_eq!(clashes(&[with("a", "Mod+F"), with("b", "Alt+F")]), [[""; 2]; 0]);
    }

    #[test]
    fn a_command_without_a_page_says_so() {
        let said = of("video.open").map(|command| not_yet(&command));
        assert_eq!(said.as_deref(), Some("\u{201c}Open video\u{201d} isn't there yet."));
        assert_eq!(of("video.nothing"), None);
    }
}
