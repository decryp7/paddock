//! The one reader of the workflow and shared action files of a checkout (ER-22): the job checks, the gate register and the tests list them here.
//! Gitea reads both spellings and every folder below (`ListWorkflows`, modules/actions/workflows.go, v28.5.0), so a list of its own that stops at
//! the first folder or at `.yml` passes over a file that runs.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use std::collections::BTreeMap;
use std::path::Path;

/// Where the workflows are, from the root.
pub const WORKFLOWS: &str = ".gitea/workflows";
/// Where the shared actions are, from the root.
pub const ACTIONS: &str = ".gitea/actions";

/// Every `.yml` and `.yaml` file below `dir`, by its path from there with `/`, its line ends as `\n`. A folder or file that cannot be read is an
/// error, never an empty answer (ER-33).
pub fn yaml_below(dir: &Path) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    collect(dir, "", &mut out)?;
    Ok(out)
}

fn collect(dir: &Path, prefix: &str, out: &mut BTreeMap<String, String>) -> Result<(), String> {
    let failed = |path: &Path, e: std::io::Error| format!("{} cannot be read: {e}", path.display());
    for entry in std::fs::read_dir(dir).map_err(|e| failed(dir, e))? {
        let path = entry.map_err(|e| failed(dir, e))?.path();
        let name = format!("{prefix}{}", path.file_name().unwrap_or_default().to_string_lossy());
        if path.metadata().map_err(|e| failed(&path, e))?.is_dir() {
            collect(&path, &format!("{name}/"), out)?;
        } else if path.extension().is_some_and(|e| e == "yml" || e == "yaml") {
            let text = std::fs::read_to_string(&path).map_err(|e| failed(&path, e))?;
            out.insert(name, text.replace("\r\n", "\n"));
        }
    }
    Ok(())
}

/// Every workflow by its path below the folder: `ci.yml`, `sub/x.yaml`.
pub fn workflows(root: &Path) -> Result<BTreeMap<String, String>, String> {
    yaml_below(&root.join(WORKFLOWS))
}

/// Every shared action by its folder: `setup-rust`, `group/x`. With both spellings `action.yml` counts, as in the runner.
pub fn actions(root: &Path) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for (path, text) in yaml_below(&root.join(ACTIONS))? {
        if let Some(name) = path.strip_suffix("/action.yaml").or_else(|| path.strip_suffix("/action.yml")) {
            out.insert(name.to_string(), text);
        }
    }
    Ok(out)
}

/// The shared action a `uses:` names, as [`actions`] names it: by its folder in any checkout (`./.gitea/actions/x`, `./kit/.gitea/actions/x`) or
/// by repository and tag. A local path to anywhere else is given whole, which is the name of no action. `None`: an action of someone else.
pub fn action_name(uses: &str) -> Option<&str> {
    match uses.split_once(".gitea/actions/") {
        Some((_, name)) => name.split('@').next(),
        None => is_local(uses).then_some(uses),
    }
}

/// Whether a `uses:` is a path, read from what a step before it checked out.
pub fn is_local(uses: &str) -> bool {
    uses.starts_with('.')
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn tree(files: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for file in files {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, format!("name: {file}\r\n")).unwrap();
        }
        dir
    }

    #[test]
    fn both_spellings_and_every_folder_below_are_read() {
        let dir = tree(&[
            ".gitea/workflows/a.yml",
            ".gitea/workflows/sub/b.yaml",
            ".gitea/workflows/sub/deeper/c.yml",
            ".gitea/workflows/sub/notes.md",
            ".gitea/actions/one/action.yml",
            ".gitea/actions/one/action.yaml",
            ".gitea/actions/one/run.sh",
            ".gitea/actions/group/two/action.yaml",
        ]);
        let found = workflows(dir.path()).unwrap();
        assert_eq!(found.keys().collect::<Vec<_>>(), ["a.yml", "sub/b.yaml", "sub/deeper/c.yml"]);
        assert_eq!(found["a.yml"], "name: .gitea/workflows/a.yml\n");
        let found = actions(dir.path()).unwrap();
        assert_eq!(found.keys().collect::<Vec<_>>(), ["group/two", "one"]);
        assert!(found["one"].ends_with("action.yml\n"), "{found:?}");
    }

    #[test]
    fn a_folder_that_is_not_there_is_an_error() {
        assert!(workflows(tree(&["x"]).path()).unwrap_err().contains("cannot be read"));
    }

    #[test]
    fn a_shared_action_is_named_by_its_folder_in_any_checkout() {
        for (uses, name) in [
            ("./.gitea/actions/x", Some("x")),
            ("./.paddock/.gitea/actions/group/x", Some("group/x")),
            ("owner/repo/.gitea/actions/x@v1", Some("x")),
            ("./tools/x", Some("./tools/x")),
            ("actions/checkout@v4", None),
        ] {
            assert_eq!(action_name(uses), name, "{uses}");
        }
    }
}
