//! Debrief's sentences for the steps to reproduce; [`paddock_log::steps`] makes the numbered list of them. Pure: the same breadcrumbs always
//! give the same steps (golden tests below). Uses only what the breadcrumbs carry, so it is as private as they are.

use paddock_log::Breadcrumb;

fn quoted_or_hash(b: &Breadcrumb, text: &str, hash: &str) -> String {
    match (b.param(text), b.param(hash)) {
        (Some(t), _) => format!("\"{t}\""),
        (None, Some(h)) => format!("(hash {h})"),
        _ => String::new(),
    }
}

/// What Debrief says of an action it knows. `None`: the title of what was clicked, or the name of the operation.
fn says(b: &Breadcrumb) -> Option<String> {
    let op = b.operation.as_str();
    let panel = b.param("Panel").or(b.param("View"));
    let the_panel = panel.map(|v| format!("the {v} panel")).unwrap_or_else(|| "a panel".into());
    let view = panel.unwrap_or("a panel");
    Some(match op {
        "file.open" => {
            let what = file(b).unwrap_or_else(|| "files".into());
            match b.param("Files") {
                Some(n) => format!("Opened {what} ({n} files)"),
                None => format!("Opened {what}"),
            }
        }
        "file.save" => format!("Saved {}", file(b).unwrap_or_else(|| "a file".into())),
        "file.export" => format!(
            "Exported {}{}",
            b.param("Format").map(|f| format!("{f} ")).unwrap_or_default(),
            b.param("Path").map(|p| format!("to \"{p}\"")).unwrap_or_else(|| "events".into())
        ),
        "query.change" => format!("Applied query {}", quoted_or_hash(b, "Query", "QueryHash"))
            .trim_end()
            .to_string(),
        "search.change" => format!("Searched for {}", quoted_or_hash(b, "Search", "SearchHash"))
            .trim_end()
            .to_string(),
        "filter.change" => match b.param("Filters") {
            Some(n) => format!("Changed the filters ({n} active)"),
            None => "Changed the filters".into(),
        },
        "timeRange.change" => "Changed the time range".into(),
        "selection.change" => match b.param("RecordId") {
            Some(id) => format!("Selected event {id}"),
            None => "Changed the selection".into(),
        },
        "dock.open" => format!("Opened {the_panel}"),
        "dock.close" => format!("Closed {the_panel}"),
        "dock.popout" => format!("Popped out {view}"),
        "dock.dockBack" => format!("Docked {view} back"),
        "dock.autoHide" => format!("Auto-hid {view}"),
        "dock.layout" => "Applied a panel layout".into(),
        "settings.change" => match (b.param("Section"), b.param("Fields")) {
            (Some(s), Some(k)) => format!("Changed settings {s}: {k}"),
            (Some(s), None) => format!("Changed {s} settings"),
            _ => "Changed settings".into(),
        },
        "live.on" => "Turned live tail on".into(),
        "live.off" => "Turned live tail off".into(),
        "ai.ask" => "Asked the AI assistant".into(),
        "ai.applyProposal" => "Applied an AI proposal".into(),
        "browser.agent" => format!(
            "AI agent {} {} ({})",
            b.param("Action").unwrap_or("acted"),
            b.param("Site").filter(|s| !s.is_empty()).unwrap_or("in the browser"),
            b.param("Outcome").unwrap_or("done")
        ),
        "browser.agent.stop" => "Stopped the AI agent".into(),
        "browser.capture" => "Added a web page to the AI chat".into(),
        "edit.undo" => "Undid the last change".into(),
        "edit.redo" => "Redid the last change".into(),
        _ if op.starts_with("ipc.") => format!("Ran {}", b.param("Command").unwrap_or(&op[4..])),
        _ => return None,
    })
}

/// A file as it stands in a sentence: in quotes, because a report finds its name only so and leaves it out.
fn file(b: &Breadcrumb) -> Option<String> {
    b.param("Path").or(b.param("File")).map(|name| format!("\"{name}\""))
}

/// The steps, numbered, oldest first. `failure`, when given, is the last one (e.g. "Error E_IO: disk full").
pub fn steps(crumbs: &[Breadcrumb], failure: Option<&str>) -> Vec<String> {
    paddock_log::steps(crumbs, says, failure)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(op: &str, trigger: &str, params: &[(&str, &str)]) -> Breadcrumb {
        let params = params.iter().copied().chain([("Trigger", trigger)]);
        Breadcrumb {
            time: "2026-10-17T08:00:00Z".into(),
            operation: op.into(),
            operation_id: None,
            window: "main".into(),
            params: params.map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        }
    }

    #[test]
    fn agent_steps_say_what_the_ai_did() {
        let crumbs = vec![
            b(
                "browser.agent",
                "engine",
                &[("Action", "navigate"), ("Site", "learn.example.org"), ("Outcome", "approved")],
            ),
            b(
                "browser.agent",
                "engine",
                &[("Action", "click"), ("Site", ""), ("Outcome", "denied")],
            ),
            b("browser.agent.stop", "button", &[]),
            b("browser.capture", "button", &[]),
        ];
        let s = steps(&crumbs, None);
        assert!(s[0].starts_with("1. AI agent navigate learn.example.org (approved)"), "{s:?}");
        assert!(s[1].starts_with("2. AI agent click in the browser (denied)"), "{s:?}");
        assert!(
            s[2].starts_with("3. Stopped the AI agent") && s[3].starts_with("4. Added a web page to the AI chat"),
            "{s:?}"
        );
    }

    #[test]
    fn golden_journey() {
        let failed = [("Title", "Export CSV"), ("Outcome", "error"), ("ErrorCode", "E_IO")];
        let export = b("export.csv", "menu", &failed);
        let cancelled = b("file.export", "dialog", &[("Format", "csv"), ("Outcome", "cancelled")]);
        let crumbs = vec![
            b("file.open", "drag-drop", &[("Path", "<dir#1a2b3c4d>/samples"), ("Files", "3")]),
            b("query.change", "unknown", &[("QueryHash", "9f86d081"), ("QueryLength", "12")]),
            b("selection.change", "unknown", &[("RecordId", "42")]),
            b("selection.change", "unknown", &[("RecordId", "42")]),
            b("dock.popout", "button", &[("Panel", "Inspector")]),
            b("settings.change", "dialog", &[("Section", "diagnostics"), ("Fields", "logLevel")]),
            export,
            cancelled,
        ];
        assert_eq!(
            steps(&crumbs, Some("Error E_IO: disk full")),
            vec![
                "1. Opened \"<dir#1a2b3c4d>/samples\" (3 files) by drag and drop",
                "2. Applied query (hash 9f86d081)",
                "3. Selected event 42 (×2)",
                "4. Popped out Inspector",
                "5. Changed settings diagnostics: logLevel in a dialog",
                "6. Clicked 'Export CSV' from the menu → error E_IO",
                "7. Exported csv events in a dialog (cancelled)",
                "8. Error E_IO: disk full",
            ]
        );
    }

    #[test]
    fn golden_detailed_and_fallbacks() {
        let crumbs = vec![
            b("query.change", "palette", &[("Query", "level:error"), ("QueryHash", "x")]),
            b("search.change", "unknown", &[("SearchHash", "abcd1234")]),
            b("ipc.save_profile", "program", &[("Command", "save_profile")]),
            b("ipc.reload", "program", &[]),
            b("plugin.thing", "shortcut", &[]),
            b("dock.close", "shortcut", &[]),
            b("timeRange.change", "unknown", &[]),
            b("filter.change", "unknown", &[("Filters", "2")]),
            b("live.on", "button", &[]),
            b("edit.undo", "shortcut", &[]),
            b("file.open", "native-menu", &[]),
            b("file.save", "context-menu", &[("File", "p.debriefproj")]),
            b("dock.layout", "menu", &[]),
            b("ai.ask", "button", &[]),
        ];
        assert_eq!(
            steps(&crumbs, None),
            vec![
                "1. Applied query \"level:error\" from the command palette",
                "2. Searched for (hash abcd1234)",
                "3. Ran save_profile",
                "4. Ran reload",
                "5. Ran plugin.thing with a keyboard shortcut",
                "6. Closed a panel with a keyboard shortcut",
                "7. Changed the time range",
                "8. Changed the filters (2 active)",
                "9. Turned live tail on with a button",
                "10. Undid the last change with a keyboard shortcut",
                "11. Opened files from the app menu",
                "12. Saved \"p.debriefproj\" from a context menu",
                "13. Applied a panel layout from the menu",
                "14. Asked the AI assistant with a button",
            ]
        );
        assert!(steps(&[], None).is_empty());
        let e = b("x", "unknown", &[("Outcome", "error")]);
        assert_eq!(steps(&[e], None), vec!["1. Ran x → error E_UNKNOWN"]);
    }
}
