//! Whether an app's licence list is looked at in this run (roadmap 2065). The step takes about a minute of the app's Linux job, and its answer can
//! only change with the files the list is made from. `docs/generators.toml` names them (`notices-<app>`), and the same question decides the push check's
//! row ([`crate::generators::row_due_in`]). The run's base was green for its own changes and the nightly makes every list anew, so a list that is left out
//! rests on a real look. Whatever is not known makes the list run: no base, a register or a model that cannot be read, an app without an entry.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

/// The id of an app's licence list in `docs/generators.toml`.
pub fn entry_of(app: &str) -> String {
    format!("notices-{app}")
}

/// What the register says of a change.
#[derive(Debug, Default)]
pub struct Looked {
    /// The entries the change makes due.
    pub due: Vec<String>,
    /// Each entry's id with how many files of the tree its `paths` name.
    pub files: BTreeMap<String, usize>,
}

/// Asks the register about `changed`. An error says why it cannot tell.
pub fn look(
    root: &Path,
    history: &dyn paddock_repo_graph::History,
    graph: &crate::plan::RepoGraph,
    changed: &[String],
) -> Result<Looked, String> {
    // The kind of the error and no path: a log line is compared with a recorded one on every system.
    std::fs::metadata(root.join(crate::generators::registry::PATH)).map_err(|e| format!("it cannot be read: {}", e.kind()))?;
    let reg = crate::generators::load(root).map_err(|e| e.text())?;
    let tracked = history.tracked_files().map_err(|e| e.to_string())?;
    Ok(Looked {
        due: crate::generators::row_due_in(root, history, graph, changed)?,
        files: reg
            .generators
            .iter()
            .map(|g| (g.id.clone(), tracked.iter().filter(|f| g.marks(f)).count()))
            .collect(),
    })
}

/// The apps of the plan whose contract has a `notices` block.
pub fn apps_with_a_list(plan: &Value, graph: &crate::plan::RepoGraph) -> Vec<String> {
    let apps = plan["apps"].as_array().into_iter().flatten().filter_map(Value::as_str);
    apps.filter(|a| graph.config(a).get("notices").is_some_and(|n| !n.is_null()))
        .map(str::to_string)
        .collect()
}

/// Writes into the plan which of `apps` make their licence list (`notices`) and returns a line for each that doesn't and for each whose answer is
/// not known. `resumed`: the apps that were not in work at the base, whose changes lie before it.
pub fn annotate(plan: &mut Value, apps: &[String], resumed: &[String], looked: &Result<Looked, String>, base: &str) -> Vec<String> {
    let mut lines = Vec::new();
    if let Err(why) = looked {
        lines.push(format!(
            "::warning::licence lists: {} cannot say which are due ({why}), so each is made. Next step: fix the cause",
            crate::generators::registry::PATH
        ));
    }
    let mut due: Vec<&String> = Vec::new();
    for app in apps {
        let id = entry_of(app);
        let make = match looked {
            _ if resumed.contains(app) => true,
            Err(_) => true,
            Ok(l) => match l.files.get(&id) {
                None => {
                    lines.push(format!(
                        "::warning::{app}: licence list made, because {} has no entry {id}. Next step: add it, like the other apps'",
                        crate::generators::registry::PATH
                    ));
                    true
                }
                Some(_) if l.due.contains(&id) => true,
                Some(n) => {
                    lines.push(format!(
                        "::notice::{app}: licence list not looked at: none of its {n} files ({} {id}), nor of its script's, changed since {base}",
                        crate::generators::registry::PATH
                    ));
                    false
                }
            },
        };
        if make {
            due.push(app);
        }
    }
    plan["notices"] = json!(due);
    lines
}

/// Whether the plan has `app` make its licence list. A plan that says nothing of the lists makes each.
pub fn is_due(plan: &Value, app: &str) -> bool {
    plan["notices"].as_array().is_none_or(|due| due.iter().any(|a| a == app))
}
