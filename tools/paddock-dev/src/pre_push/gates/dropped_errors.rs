//! The row `dropped-errors <workspace>`: C202 for the forms that need the types (`./dev check dropped-errors`, CI's own step). On 28 December
//! 2026 a landing stopped on it, because only CI asked. For what this system builds; the Windows form stays with CI.

use super::{DEV_TOOL_WORKSPACE, Facts, Gate, Planned, dev_run, gate, named_build_dir, strs, workspaces};
use crate::kept_folders::DROPPED_ERRORS;
use serde_json::Value;
use std::collections::BTreeSet;

/// One row for each of the two workspaces whose own code changed (`own`), and the tool's too when a crate that it uses changed.
pub(super) fn dropped_errors(plan: &Value, own: &BTreeSet<String>, facts: &Facts) -> Vec<Planned> {
    let crates = own.contains("crates");
    let tool = own.contains(DEV_TOOL_WORKSPACE) || crates && workspaces(plan).iter().any(|w| w == DEV_TOOL_WORKSPACE);
    let mut out = Vec::new();
    for (ws, due, more) in [("crates", crates, None), (DEV_TOOL_WORKSPACE, tool, Some("--tool"))] {
        if !due {
            continue;
        }
        let mut args = strs(&["check", "dropped-errors"]);
        args.extend(more.map(String::from));
        // A folder of its own in the one of the workspace, so whoever clears that one clears this too. Without one the command takes cargo's.
        let dir = named_build_dir(facts, ws).map(|d| format!("{d}/{DROPPED_ERRORS}"));
        if let Some(dir) = &dir {
            args.extend(["--target-dir".into(), dir.clone()]);
        }
        let next = "read the error in the place that the line above names, or say beside it why it doesn't matter: `// conformance: dropped-error — <why>`";
        out.push(dev_run(
            facts,
            Gate {
                args,
                heavy: true,
                child_builds: true,
                build_dir: Some(dir.unwrap_or_else(|| format!("{ws}/target/{DROPPED_ERRORS}"))),
                ..gate(format!("dropped-errors {ws}"), "", "", &[], 2, next.into())
            },
        ));
    }
    out
}
