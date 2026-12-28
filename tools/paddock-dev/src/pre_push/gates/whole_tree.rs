//! Which tests a developer's push leaves out of `tests tools/paddock-dev` (user decision 450, 2026-12-16; build decision 481b; cost-vs-catch
//! item 4): the whole-repository cost classes of ADR 0121 (`graph_` runs `cargo metadata`, `tree_` reads every tracked file). They are 36%
//! of the row's test time. The member gate (and `ready-check`) keeps them, so a whole-tree red still stops a train; a developer's push
//! runs them again only when the change reaches what they judge.

use super::{Change, Facts, Gate};
use paddock_repo_graph::model::inputs::{Input, Inputs, Target};

/// The Cargo workspaces whose tests declare the cost classes by name prefix (`test_cost.rs`). A workspace is added here with its
/// `.config/nextest.toml` class table, never by a name guess. LIST GROWN: none (new in decision 450).
pub const COST_CLASS_WORKSPACES: &[&str] = &["tools/paddock-dev"];

/// Paths of paddock-dev and of the graph crates that are the code the whole-tree tests judge, and that no named input of
/// `docs/repo-graph.toml` declares (they sit in a project's own folder): the planner and the repository model, the cost classes
/// themselves, the planner's recorded answers, the nextest class table, the tool's manifests and the two graph crates. Every other
/// input comes from the declarations ([`reaches_whole_tree`], ER-42). LIST GROWN: none (new in decision 450); it only shrinks.
pub const WHOLE_TREE_INPUTS: &[&str] = &[
    "tools/paddock-dev/src/plan",
    "tools/paddock-dev/src/repo_",
    "tools/paddock-dev/src/test_cost",
    "tools/paddock-dev/tests/golden/",
    "tools/paddock-dev/.config/",
    "tools/paddock-dev/Cargo.",
    "tools/paddock-dev/inputs.txt",
    "crates/paddock-repo-graph/",
    "crates/paddock-repo-files/",
];

/// File names (any folder) that are graph inputs: `cargo metadata` and npm read them.
const MANIFEST_NAMES: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    "package.json",
    "package-lock.json",
    "angular.json",
    "paddock.ci.json",
];

/// True when a declared input reaches every project, every Cargo workspace or paddock-dev itself: a change to one of its files can
/// alter what a whole-tree test of paddock-dev judges.
fn reaches_dev(i: &Input) -> bool {
    i.reaches
        .iter()
        .any(|t| matches!(t, Target::All | Target::Cargo) || *t == Target::Project("paddock-dev".into()))
}

/// True when `file` is a declared input that reaches the project `paddock-dev` itself (not merely every project), or when the declarations
/// cannot be read (fail closed).
pub fn reaches_dev_project(file: &str, declared: &Result<Inputs, String>) -> bool {
    // conformance: dropped-error — the tests run then, and they read the same declarations
    let Ok(declared) = declared else { return true };
    declared
        .inputs_of(file)
        .into_iter()
        .any(|i| i.reaches.iter().any(|t| *t == Target::Project("paddock-dev".into())))
}

/// True when the change may alter what the whole-tree tests judge, or when nothing is known about it (no base, no files, a rename or a
/// delete, declarations that cannot be read): then the classes run (ER-33, fail closed). A file counts when it is one of
/// [`WHOLE_TREE_INPUTS`], a manifest, or a file of a declared input of `docs/repo-graph.toml` that reaches paddock-dev, Cargo or all.
pub fn reaches_whole_tree(change: &Change, declared: &Result<Inputs, String>) -> bool {
    // conformance: dropped-error — the tests run then, and they read the same declarations
    let Ok(declared) = declared else { return true };
    change.base.is_none()
        || change.files.is_empty()
        || change.moved
        || change.files.iter().any(|f| {
            WHOLE_TREE_INPUTS.iter().any(|p| f.starts_with(p))
                || f.rsplit('/').next().is_some_and(|name| MANIFEST_NAMES.contains(&name))
                || declared.inputs_of(f).into_iter().any(reaches_dev)
        })
}

/// `filter` (a nextest filterset, empty for every test) less the cost classes, by their one definition ([`crate::test_cost::Class`]).
pub fn without_classes(filter: &str) -> String {
    let classes: Vec<String> = crate::test_cost::Class::ALL.iter().map(|c| c.filter()).collect();
    let rest = format!("not ({})", classes.join(" | "));
    if filter.trim().is_empty() {
        rest
    } else {
        format!("({}) & {rest}", filter.trim())
    }
}

/// The filter the `tests <ws>` row runs under: narrowed in a developer's push of a workspace with the classes when the change reaches no
/// input of theirs, and the line the push prints for it (a narrowed row is never a plain pass, ER-33).
pub fn narrowed(ws: &str, filter: &str, change: &Change, facts: &Facts) -> Option<(String, String)> {
    if facts.member_gate || !COST_CLASS_WORKSPACES.contains(&ws) || reaches_whole_tree(change, &facts.repo_inputs) {
        return None;
    }
    let names: Vec<&str> = crate::test_cost::Class::ALL.iter().map(|c| c.prefix()).collect();
    let note = format!(
        "tests {ws}: the {} whole-repository test classes (ADR 0121) are left out of this push, since no planner, graph or manifest input changed (user decision 450); the member gate runs them",
        names.join(" and ")
    );
    Some((without_classes(filter), note))
}

/// Puts the narrowing on `g`: the notice the push prints.
pub fn mark(g: &mut Gate, note: String) {
    g.notice = Some(note);
}
