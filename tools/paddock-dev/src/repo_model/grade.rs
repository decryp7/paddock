//! The Cargo readers of the FLAKY grade (user decisions 95 and 173; ER-12): what a changed manifest or lockfile can alter, read from
//! its two texts with the TOML parser (ER-42) and handed to the model as [`Grade`] (`paddock_repo_graph::model::reach_graded`), so the
//! graph says which reasons alter a test and for which packages.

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

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_repo_graph::{Graph, Node};
    use std::collections::BTreeMap;

    fn node(name: &str, deps: &[&str]) -> Node {
        Node {
            name: name.into(),
            workspace: "crates".into(),
            deps: deps.iter().map(|d| d.to_string()).collect(),
        }
    }

    /// Three crates in the workspace `crates`: `paddock-kit` and `paddock-k` use `paddock-core`.
    fn sample() -> RepoGraph {
        let mut cargo = Graph::new();
        cargo.insert("crates/core", node("paddock-core", &[]));
        cargo.insert("crates/ui-kit", node("paddock-kit", &["crates/core"]));
        cargo.insert("crates/kit", node("paddock-k", &["crates/core"]));
        RepoGraph {
            cargo,
            configs: BTreeMap::new(),
            ..Default::default()
        }
    }

    /// A `crates/Cargo.lock` of the sample graph: paddock-core uses `serde`; paddock-kit and paddock-k use paddock-core and `log`.
    fn sample_lock(serde: &str, log: &str) -> String {
        format!(
            "version = 4\n\
             [[package]]\nname = \"paddock-core\"\nversion = \"0.1.0\"\ndependencies = [\"serde\"]\n\
             [[package]]\nname = \"paddock-kit\"\nversion = \"0.1.0\"\ndependencies = [\"log\", \"paddock-core\"]\n\
             [[package]]\nname = \"paddock-k\"\nversion = \"0.1.0\"\ndependencies = [\"paddock-core\"]\n\
             [[package]]\nname = \"serde\"\nversion = \"{serde}\"\nsource = \"s\"\nchecksum = \"s{serde}\"\n\
             [[package]]\nname = \"log\"\nversion = \"{log}\"\nsource = \"s\"\nchecksum = \"l{log}\"\n"
        )
    }

    fn lock(before: Option<String>, after: Option<String>) -> Option<Vec<String>> {
        lock_packages("crates/Cargo.lock", before.as_deref(), after.as_deref(), &sample()).map(|s| s.into_iter().collect())
    }

    #[test]
    fn a_lockfile_names_the_crates_whose_resolved_dependencies_changed() {
        // log moves: paddock-kit uses it, paddock-core and paddock-k do not.
        assert_eq!(
            lock(Some(sample_lock("1", "1")), Some(sample_lock("1", "2"))),
            Some(vec!["crates/ui-kit".to_string()])
        );
        // serde moves: paddock-core uses it, and paddock-k and paddock-kit use paddock-core.
        assert_eq!(
            lock(Some(sample_lock("1", "1")), Some(sample_lock("2", "1"))),
            Some(vec![
                "crates/core".to_string(),
                "crates/kit".to_string(),
                "crates/ui-kit".to_string()
            ])
        );
        // Only a registry entry nobody uses moved: no package.
        let extra = format!(
            "{}[[package]]\nname = \"unused\"\nversion = \"1\"\nsource = \"s\"\nchecksum = \"u\"\n",
            sample_lock("1", "1")
        );
        assert_eq!(lock(Some(sample_lock("1", "1")), Some(extra)), Some(Vec::new()));
    }

    #[test]
    fn a_lockfile_that_cannot_be_read_names_no_packages_and_so_alters_everything() {
        // Fail closed (ER-33): no text on one side, an unreadable text, or a changed package that is no crate of the graph.
        for (b, a) in [
            (None, Some(sample_lock("1", "1"))),
            (Some(sample_lock("1", "1")), Some("not toml [".to_string())),
            (
                Some(sample_lock("1", "1")),
                Some(sample_lock("1", "1") + "[[package]]\nname = \"ghost\"\nversion = \"1\"\n"),
            ),
        ] {
            assert_eq!(lock(b, a), None);
        }
    }

    const MANIFEST: &str = "[package]\nname = \"paddock-core\"\n[dependencies]\na = \"1\"\n";

    #[test]
    fn a_manifest_edit_that_changes_only_metadata_alters_no_test() {
        // Train aa's `test-reads = []` declarations (ER-12, ER-21).
        let with_meta = format!("{MANIFEST}[package.metadata.paddock]\ntest-reads = []\n");
        assert!(manifest_metadata_only((Some(MANIFEST.to_string()), Some(with_meta))));
        // Controls (ER-33): a dependency edit, a metadata edit next to one, an unparsable side and a missing side all alter.
        let bumped = MANIFEST.replace("\"1\"", "\"2\"");
        assert!(!manifest_metadata_only((Some(MANIFEST.to_string()), Some(bumped.clone()))));
        assert!(!manifest_metadata_only((
            Some(MANIFEST.to_string()),
            Some(format!("{bumped}[package.metadata.x]\ny = 1\n"))
        )));
        assert!(!manifest_metadata_only((
            Some(MANIFEST.to_string()),
            Some("[package\nname =".to_string())
        )));
        assert!(!manifest_metadata_only((Some(MANIFEST.to_string()), None)));
    }
}
