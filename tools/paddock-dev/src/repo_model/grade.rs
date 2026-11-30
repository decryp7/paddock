//! The Cargo readers of the FLAKY grade (user decisions 95 and 173; ER-12): what a changed manifest or lockfile can alter, read from
//! its two texts with the TOML parser (ER-42) and handed to the model as [`Grade`] (`paddock_repo_graph::model::reach_graded`), so the
//! graph says which reasons alter a test and for which packages. One definition for the readers (ER-22): the rule tables' own
//! `lock_changed_crates` and manifest rule call these.

use crate::plan::RepoGraph;
use paddock_repo_graph::model::inputs::Inputs;
use paddock_repo_graph::model::{Grade, TextPair};
use std::collections::BTreeSet;

/// Whether a manifest's two revisions differ only in `package.metadata` and `workspace.metadata`: cargo ignores those tables, so such
/// an edit cannot alter what a crate builds or tests (a test-reads declaration, a tool's table). `false` whenever it cannot be told
/// (a side missing, not TOML): the edit then counts as altering (fail closed).
pub fn manifest_metadata_only((before, after): (Option<String>, Option<String>)) -> bool {
    let strip = |text: Option<String>| -> Option<toml::Table> {
        let mut t: toml::Table = text?.parse().ok()?;
        for k in ["package", "workspace"] {
            if let Some(toml::Value::Table(inner)) = t.get_mut(k) {
                inner.remove("metadata");
            }
        }
        Some(t)
    };
    match (strip(before), strip(after)) {
        (Some(b), Some(a)) => a == b,
        _ => false,
    }
}

/// The crate folders of the workspace of lockfile `file` whose resolved dependencies changed ([`crate::plan_cargo_lock`]); `None`
/// (fail closed) when a lock text is missing or unreadable, or a changed package is no crate of the graph's workspace.
pub fn lock_packages(file: &str, before: Option<&str>, after: Option<&str>, graph: &RepoGraph) -> Option<BTreeSet<String>> {
    let dir = file.rsplit_once('/').map_or("", |(d, _)| d);
    let names = crate::plan_cargo_lock::changed_members(before, after)?;
    let in_workspace: Vec<(&str, &str)> = graph
        .cargo
        .iter()
        .filter(|(_, n)| n.workspace == dir)
        .map(|(d, n)| (d, n.name.as_str()))
        .collect();
    names
        .iter()
        .map(|name| in_workspace.iter().find(|(_, n)| n == name).map(|(d, _)| (*d).to_string()))
        .collect()
}

/// The model's [`Grade`] reader over the changed files' texts: a crate's own manifest edited in its metadata tables only, and a
/// workspace lockfile (one no crate's folder holds) with the packages whose dependencies changed. Every other file alters. The file
/// names are the declared `[hash] workspace_files` (the lockfile first, the manifest second); with none declared nothing is read and
/// every file alters (fail closed).
pub fn grade_reader<'a>(graph: &'a RepoGraph, inputs: &'a Inputs, text: &'a dyn Fn(&str) -> TextPair) -> impl Fn(&str) -> Grade + 'a {
    move |f: &str| {
        let [lock, manifest, ..] = inputs.hash.workspace_files.as_slice() else {
            return Grade::Alters;
        };
        if let Some(c) = graph.cargo.node_of(f)
            && f == format!("{c}/{manifest}")
        {
            return if manifest_metadata_only(text(f)) {
                Grade::MetadataOnly
            } else {
                Grade::Alters
            };
        }
        if f.rsplit('/').next() == Some(lock.as_str()) && graph.cargo.node_of(f).is_none() {
            let (before, after) = text(f);
            return Grade::Lock(lock_packages(f, before.as_deref(), after.as_deref(), graph));
        }
        Grade::Alters
    }
}

/// How the graph's answer for one grade field stands against the rule tables' (decision 178 (a)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Relation {
    /// The same answer.
    Same,
    /// The graph grades at least as much: more packages touched, fewer projects narrowed to packages, docs run when the rule tables
    /// ran none. The safe direction (ER-33: unknown means touched).
    Wider,
    /// The graph grades less than the rule tables did: a FLAKY test they blocked on would not block. A defect until it is analysed.
    Narrower,
}

impl Relation {
    /// The word in the golden.
    pub fn name(self) -> &'static str {
        match self {
            Relation::Same => "same",
            Relation::Wider => "wider",
            Relation::Narrower => "narrower",
        }
    }
}

/// The relation of each grade field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parity {
    /// `gradePackages`.
    pub grade_packages: Relation,
    /// `packageGraded`.
    pub package_graded: Relation,
    /// `docs`.
    pub docs: Relation,
}

impl Parity {
    /// Every field has the same answer.
    pub fn same(&self) -> bool {
        self.worst() == Relation::Same && self.docs == Relation::Same
    }

    /// The most worrying relation of the two grade fields. `docs` is a presentation flag (the summary's "Docs only" line), not part
    /// of the grade: it has its own relation and never counts here.
    pub fn worst(&self) -> Relation {
        self.grade_packages.max(self.package_graded)
    }
}

fn pairs(v: &serde_json::Value) -> BTreeSet<(String, String)> {
    v.as_object()
        .into_iter()
        .flatten()
        .flat_map(|(ws, names)| {
            names
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(serde_json::Value::as_str)
                .map(|n| (ws.clone(), n.to_string()))
        })
        .collect()
}

fn ids(v: &serde_json::Value) -> BTreeSet<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .map(str::to_string)
        .collect()
}

/// The projects the graph grades by package that the rule tables reached for a reason that alters tests and did not narrow: the
/// graph reads fewer tests there. One the rule tables did not reach at all is the graph reaching more (wider: it was untouched
/// before), and one they narrowed by Cargo reasons alone (`cargoOnly`) is graded by package there too.
pub fn narrower_graded(rules: &serde_json::Value, graph: &serde_json::Map<String, serde_json::Value>) -> Vec<String> {
    let null = serde_json::Value::Null;
    let (r, g) = (ids(&rules["packageGraded"]), ids(graph.get("packageGraded").unwrap_or(&null)));
    let cargo_only = ids(&rules["cargoOnly"]);
    g.difference(&r)
        .filter(|p| rules["why"].as_object().is_none_or(|w| w.contains_key(*p)) && !cargo_only.contains(*p))
        .cloned()
        .collect()
}

/// The graph's `gradePackages`, `packageGraded` and `docs` ([`crate::plan_graph::grade_fields`]) against the rule tables' plan.
pub fn parity(rules: &serde_json::Value, graph: &serde_json::Map<String, serde_json::Value>) -> Parity {
    let null = serde_json::Value::Null;
    let (r, g) = (pairs(&rules["gradePackages"]), pairs(graph.get("gradePackages").unwrap_or(&null)));
    let grade_packages = match (r == g, g.is_superset(&r)) {
        (true, _) => Relation::Same,
        (_, true) => Relation::Wider,
        _ => Relation::Narrower,
    };
    let package_graded = if ids(&rules["packageGraded"]) == ids(graph.get("packageGraded").unwrap_or(&null)) {
        Relation::Same
    } else if !narrower_graded(rules, graph).is_empty() {
        Relation::Narrower
    } else {
        Relation::Wider
    };
    let docs = match (
        rules["docs"].as_bool().unwrap_or(false),
        graph.get("docs").and_then(|d| d.as_bool()).unwrap_or(false),
    ) {
        (a, b) if a == b => Relation::Same,
        (false, true) => Relation::Wider,
        _ => Relation::Narrower,
    };
    Parity {
        grade_packages,
        package_graded,
        docs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn graph(v: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn parity_names_each_field_and_the_narrower_direction_is_the_worst() {
        let rules = json!({"gradePackages": {"crates": ["a", "b"]}, "packageGraded": ["crates", "conformance"], "docs": false});
        let same = graph(json!({"gradePackages": {"crates": ["b", "a"]}, "packageGraded": ["conformance", "crates"], "docs": false}));
        assert!(parity(&rules, &same).same());
        // The graph touches more packages, grades fewer projects, runs docs the rule tables did not: all wider.
        let wider = graph(json!({"gradePackages": {"crates": ["a", "b", "c"]}, "packageGraded": ["crates"], "docs": true}));
        let p = parity(&rules, &wider);
        assert_eq!(
            (p.grade_packages, p.package_graded, p.docs),
            (Relation::Wider, Relation::Wider, Relation::Wider)
        );
        assert_eq!(p.worst(), Relation::Wider);
        // Narrower: fewer packages, a project graded that the rule tables reached and did not grade, docs missed.
        let narrower = graph(json!({"gradePackages": {"crates": ["a"]}, "packageGraded": ["crates", "ui"], "docs": false}));
        let reached = json!({"gradePackages": {"crates": ["a", "b"]}, "packageGraded": ["crates"], "docs": false, "why": {"crates": ["x"], "ui": ["y"]}});
        let p = parity(&reached, &narrower);
        assert_eq!((p.grade_packages, p.package_graded), (Relation::Narrower, Relation::Narrower));
        // Control: the same extra project is wider when the rule tables never reached it (it was untouched, so the graph reads more).
        let unreached = json!({"gradePackages": {"crates": ["a"]}, "packageGraded": ["crates"], "docs": false, "why": {"crates": ["x"]}});
        assert_eq!(parity(&unreached, &narrower).package_graded, Relation::Wider);
        let missed = parity(&json!({"docs": true}), &graph(json!({"docs": false})));
        assert_eq!(missed.docs, Relation::Narrower);
        // An absent `packageGraded` is the empty set on both sides.
        assert!(
            parity(
                &json!({"gradePackages": {}, "docs": false}),
                &graph(json!({"gradePackages": {}, "docs": false}))
            )
            .same()
        );
    }
}
