//! The push row `unresolved-imports` (`./dev check unresolved --range <base>..<head>`; ER-21, ER-22, ER-33). ER-21 class: a spec with a
//! computed `import()` (landing run 11113, cc0675f344) is an unresolved reference of the planner's model, so the plan widens to everything
//! and four `tree::graph_` tests of paddock-dev fail; no check of the push saw it, because the push of a change with no Rust file ran
//! none of those tests and `./dev check --pre-push` does not run them (about 185 s plus a build).
//!
//! The row reads the planner's own model ([`crate::repo_model::build_world`], the answer `./dev plan --explain` uses; no second reader)
//! at the range's merge base and at its tip, and compares their unresolved references. A reference the tip has and the base has not is
//! red, with its file, line, the import and the next step; one main already has does not block. No compile, no test: the model is
//! built from git's objects. A side that cannot be read is not measured (exit 6), never a pass.

use crate::input_hash::{Exec, Real};
use crate::plan::read_graph;
use paddock_cli::{CliError, Exit, Report};
use paddock_repo_graph::GitHistory;
use paddock_repo_graph::model::Unresolved;
use serde_json::json;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The longest one git call of the model may take (the planner's own limit, `plan_cmd`).
const TIMEOUT: Duration = Duration::from_secs(120);

/// What to do next, said once.
const NEXT: &str = "write a literal import, or declare what it loads (`graph.reads` in the project's paddock.ci.json)";

/// What a reference is: the file, the import as written and the planner's reason, the identity a reference keeps from base to tip.
fn key(u: &Unresolved) -> (&str, &str) {
    (&u.referrer, &u.reference)
}

/// The references of `head` that `base` does not have (same file and same reference), in the model's order.
pub fn new_unresolved<'a>(base: &[Unresolved], head: &'a [Unresolved]) -> Vec<&'a Unresolved> {
    let old: BTreeSet<(&str, &str)> = base.iter().map(key).collect();
    head.iter().filter(|u| !old.contains(&key(u))).collect()
}

/// The 1-based line of `u` in `text`: the first computed `import(` for a computed import, else the first line that names the specifier,
/// else line 1 (a file the parser cannot read, or a reference the text no longer shows).
pub fn line_of(u: &Unresolved, text: &str) -> usize {
    let computed = u.reference.contains("dynamic import");
    text.lines()
        .position(|l| {
            if computed {
                l.match_indices("import(").any(|(i, m)| {
                    let rest = l[i + m.len()..].trim_start();
                    !(rest.starts_with('\'') || rest.starts_with('"') || rest.starts_with('`'))
                })
            } else {
                l.contains(u.reference.as_str())
            }
        })
        .map_or(1, |i| i + 1)
}

/// The verdict over what each side's model said: `Err` of a side is its reason for not being read.
pub fn judge(
    base: Result<Vec<Unresolved>, String>,
    head: Result<Vec<Unresolved>, String>,
    text_of: &dyn Fn(&str) -> Option<String>,
) -> Result<Report, CliError> {
    let not_measured = |side: &str, why: String| {
        CliError::new(
            Exit::NotMeasured,
            format!("::error::unresolved-imports: the model of the {side} could not be read: {why}"),
        )
        .with_hint("This is not a finding in your change; fix what the message names and push again.")
    };
    let base = base.map_err(|e| not_measured("merge base", e))?;
    let head = head.map_err(|e| not_measured("pushed tip", e))?;
    let fresh = new_unresolved(&base, &head);
    if fresh.is_empty() {
        return Ok(Report::new(
            json!({ "new": 0, "onBase": base.len(), "atTip": head.len() }),
            format!(
                "no new unresolved reference ({} on the base, {} at the tip)",
                base.len(),
                head.len()
            ),
        ));
    }
    let lines: Vec<String> = fresh
        .iter()
        // per-item: one finding names its own file and line, and there are only the new references (a few)
        .map(|u| {
            let line = text_of(&u.referrer).map_or(1, |t| line_of(u, &t));
            format!(
                "::error file={},line={line}::unresolved-imports: {} ({}) - {NEXT}",
                u.referrer, u.reference, u.why
            )
        })
        .collect();
    Err(CliError::refused(lines.join("\n")).with_hint("The plan runs everything for a reference it cannot resolve (ADR 0117 §4)."))
}

/// `a..b` or `a...b` as its two revisions.
fn ends(range: &str) -> Result<(&str, &str), CliError> {
    let (a, b) = range
        .split_once("...")
        .or_else(|| range.split_once(".."))
        .filter(|(a, b)| !a.is_empty() && !b.is_empty())
        .ok_or_else(|| CliError::usage(format!("`{range}` is no range; write <base>..<head>.")))?;
    Ok((a, b))
}

fn world_unresolved(root: &Path, history: &GitHistory, graph: &crate::plan::RepoGraph, rev: &str) -> Result<Vec<Unresolved>, String> {
    let world = crate::repo_model::build_world(root, history, graph, Some(rev))?;
    Ok(world.model.unresolved().into_iter().cloned().collect())
}

/// `./dev check unresolved`.
pub fn command(range: &str, root: Option<PathBuf>) -> Result<Report, CliError> {
    let (a, b) = ends(range)?;
    let root = match root {
        Some(r) => r,
        None => {
            let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("The current folder cannot be read: {e}.")))?;
            PathBuf::from(Real.run("git", &["rev-parse", "--show-toplevel"], &cwd, None)?.trim())
        }
    };
    let merge_base = Real.run("git", &["merge-base", a, b], &root, None).map(|s| s.trim().to_string());
    let tip = Real
        .run("git", &["rev-parse", "--verify", b], &root, None)
        .map(|s| s.trim().to_string());
    let history = GitHistory::new(&root, TIMEOUT);
    let graph = read_graph(&root, &history).map_err(|e| e.to_string());
    let side = |rev: Result<String, CliError>| match (&graph, rev) {
        (Ok(g), Ok(r)) => world_unresolved(&root, &history, g, &r),
        (Err(e), _) => Err(format!("the repository graph: {e}")),
        (_, Err(e)) => Err(e.to_string()),
    };
    let (base, head) = (side(merge_base), side(tip.clone()));
    let at = tip.unwrap_or_else(|_| b.to_string());
    judge(base, head, &|f| Real.run("git", &["show", &format!("{at}:{f}")], &root, None).ok())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::repo_model::code::{CodeExtractor, TestDecl};
    use paddock_repo_graph::Graph;
    use paddock_repo_graph::model::extract::{Extractor, MemoryRead, build};
    use std::collections::BTreeMap;

    /// The unresolved references the planner's code adapter finds in one Vitest spec of a project (the shape of cc0675f344).
    fn found_in(spec: &str) -> Vec<Unresolved> {
        let m = MemoryRead::new()
            .with("ui/package.json", "{}")
            .with("ui/src/a.spec.ts", spec)
            .with("ui/src/real.ts", "export const real = 1;\n");
        let mut npm = Graph::new();
        npm.insert(
            "ui",
            paddock_repo_graph::Node {
                name: "ui".into(),
                workspace: String::new(),
                deps: vec![],
            },
        );
        let decl = TestDecl {
            project: "ui".into(),
            dir: "ui".into(),
            runners: [("vitest".to_string(), vec!["ui/src/**/*.spec.ts".to_string()])]
                .into_iter()
                .collect(),
            helpers: vec![],
        };
        let adapter = CodeExtractor {
            root: std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
            cargo: Graph::new(),
            npm,
            scripts: Default::default(),
            tests: vec![decl],
            dynamic: BTreeMap::new(),
            rev: None,
            spawned: Default::default(),
            memo: Default::default(),
        };
        let adapters: Vec<Box<dyn Extractor>> = vec![Box::new(adapter)];
        let b = build(&m.paths(), &m, &adapters);
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        b.model.unresolved().into_iter().cloned().collect()
    }

    const COMPUTED: &str =
        "const NAME_VAR = 'jsdom';\nit('x', async () => {\n  const m = await import(/* @vite-ignore */ NAME_VAR);\n});\n";
    const LITERAL: &str = "import { JSDOM } from 'jsdom-not-tracked-but-bare';\nimport { real } from './real';\n";

    fn no_text(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn a_computed_import_the_base_lacks_is_red_with_file_line_and_next_step() {
        let head = found_in(COMPUTED);
        assert_eq!(head.len(), 1, "the planner calls the computed import unresolved: {head:?}");
        let e = judge(Ok(vec![]), Ok(head), &|_| Some(COMPUTED.to_string())).err().unwrap();
        assert_eq!(e.exit, Exit::Refused);
        let said = format!("{e:?}{e}");
        assert!(said.contains("ui/src/a.spec.ts"), "{said}");
        assert!(said.contains("line=3"), "{said}");
        assert!(said.contains("write a literal import, or declare what it loads"), "{said}");
    }

    #[test]
    fn a_literal_import_is_green() {
        let head = found_in(LITERAL);
        // Control: the same file with a computed import is red above, so the literal one being green is a verdict and not blindness.
        assert!(head.is_empty(), "{head:?}");
        let ok = judge(Ok(vec![]), Ok(head), &no_text).unwrap();
        assert_eq!(ok.json()["new"], 0);
    }

    #[test]
    fn an_unresolved_reference_main_already_has_does_not_block() {
        let on_main = found_in(COMPUTED);
        let ok = judge(Ok(on_main.clone()), Ok(on_main), &no_text).unwrap();
        assert_eq!(ok.json()["new"], 0);
        assert_eq!(ok.json()["onBase"], 1);
        // Control: a second computed import in the same file is a different reference and is new.
        let two = found_in(&format!("{COMPUTED}const n = await import(OTHER);\n"));
        assert_eq!(new_unresolved(&found_in(COMPUTED), &two).len(), 1, "{two:?}");
    }

    #[test]
    fn a_side_that_cannot_be_read_is_not_measured_never_a_pass() {
        for (b, h) in [(Err("no tree".to_string()), Ok(vec![])), (Ok(vec![]), Err("no tree".to_string()))] {
            let e = judge(b, h, &no_text).err().unwrap();
            assert_eq!(e.exit, Exit::NotMeasured);
        }
    }

    #[test]
    fn the_line_is_the_import_that_names_the_reference() {
        let u = Unresolved {
            referrer: "a.ts".into(),
            node: None,
            reference: "./gone".into(),
            why: "w".into(),
        };
        assert_eq!(line_of(&u, "a\nimport x from './gone';\n"), 2);
        assert_eq!(line_of(&u, "nothing"), 1);
        // A literal `import('x')` is not the computed one.
        let c = Unresolved {
            reference: "1 dynamic import(s) with a computed specifier".into(),
            ..u
        };
        assert_eq!(line_of(&c, "import('x');\nimport(y);\n"), 2);
    }

    #[test]
    fn ranges_are_two_or_three_dots() {
        assert_eq!(ends("a..b").unwrap(), ("a", "b"));
        assert_eq!(ends("a...b").unwrap(), ("a", "b"));
        assert!(ends("a").is_err() && ends("..b").is_err());
    }
}
