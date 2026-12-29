//! The push row `unresolved-imports` (`./dev check unresolved --range <base>..<head>`; ER-21, ER-22, ER-33). ER-21 class: a spec with a
//! computed `import()` (landing run 11113, cc0675f344) is an unresolved reference of the planner's model, so the plan widens to everything
//! and four `tree::graph_` tests of paddock-dev fail; no check of the push saw it, because the push of a change with no Rust file ran
//! none of those tests and `./dev check --pre-push` does not run them (about 185 s plus a build).
//!
//! The row reads the planner's own model ([`crate::repo_model::build_world_with`], the answer `./dev plan --explain` uses; no second reader)
//! at the range's merge base and at its tip, and compares their unresolved references. A reference the tip has and the base has not is
//! red, with its file, line, the import and the next step; one main already has does not block. No compile, no test: the model is
//! built from git's objects. A side that cannot be read is not measured (exit 6), never a pass. One exception (roadmap 1869): a file that is no
//! text on the merge base and that the range changes. Else no branch could repair it. The base is read without the text of that file, so every
//! other file is compared as always; the file's own references at the tip can't be, so each is named in a warning. The tip must be whole.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::input_hash::{Exec, Real};
use crate::plan::read_graph;
use paddock_cli::{CliError, Exit, Report};
use paddock_repo_graph::GitHistory;
use paddock_repo_graph::model::Unresolved;
use paddock_repo_graph::model::extract::ExtractError;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// What to do about a computed `import()`: the one kind this advice is right for.
const NEXT_COMPUTED: &str = "write a literal import, or declare what it loads (`graph.reads` in the project's paddock.ci.json)";

/// The planner's reason for an import that names no tracked file (`repo_model/code.rs`, `unresolved_of`).
const NO_TRACKED_FILE: &str = "an import that resolves to no tracked file";

/// The planner's reference for a file its parser could not read.
const WHOLE_FILE: &str = "(the whole file)";

/// How many computed `import()`s of one file the planner reports: its reference is `N dynamic import(s) with a computed specifier`.
fn computed_count(u: &Unresolved) -> Option<usize> {
    let (n, rest) = u.reference.split_once(' ')?;
    rest.starts_with("dynamic import").then(|| n.parse().ok()).flatten()
}

/// What to do next for this kind of reference, by what the planner says it is; empty when only the reason can be given.
pub fn advice(u: &Unresolved) -> String {
    if computed_count(u).is_some() {
        format!(" - {NEXT_COMPUTED}")
    } else if u.reference == WHOLE_FILE {
        " - make the file readable as source text (the planner cannot read it, so it cannot tell what the file imports)".into()
    } else if u.why == NO_TRACKED_FILE {
        " - correct the import's path, or track the file it names".into()
    } else {
        String::new()
    }
}

/// The references of `head` that `base` does not have, in the model's order. Per file, computed imports are compared by their count (a
/// file with fewer than before is not new, one with more is); every other reference by file and text. `renames` maps a path the range
/// renamed to its new name, so a file that only moved keeps what main already knew of it.
pub fn new_unresolved<'a>(base: &[Unresolved], head: &'a [Unresolved], renames: &BTreeMap<String, String>) -> Vec<&'a Unresolved> {
    let moved = |f: &str| renames.get(f).cloned().unwrap_or_else(|| f.to_string());
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut known: BTreeSet<(String, &str)> = BTreeSet::new();
    for u in base {
        match computed_count(u) {
            Some(n) => *counts.entry(moved(&u.referrer)).or_default() += n,
            None => {
                known.insert((moved(&u.referrer), u.reference.as_str()));
            }
        }
    }
    head.iter()
        .filter(|u| match computed_count(u) {
            Some(n) => n > counts.get(&u.referrer).copied().unwrap_or(0),
            None => !known.contains(&(u.referrer.clone(), u.reference.as_str())),
        })
        .collect()
}

/// The 1-based line of `u` in `text`: the first computed `import(` for a computed import, else the first line that names the specifier,
/// else line 1 (a file the parser cannot read, or a reference the text no longer shows).
pub fn line_of(u: &Unresolved, text: &str) -> usize {
    let computed = computed_count(u).is_some();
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

/// One side of the comparison from what the model said: its unresolved references, or why it cannot be trusted. The model builder does not
/// fail when one of its readers does; it lists the file in `errors` and returns a model without that part (planner: `repo_model.rs`, the
/// plan fails closed on them), so any error makes the side not measured (ER-33), never a model with a hole in it.
pub fn side_of(errors: &[ExtractError], unresolved: Vec<Unresolved>) -> Result<Vec<Unresolved>, String> {
    match crate::repo_model::hole(errors) {
        None => Ok(unresolved),
        Some(why) => Err(why),
    }
}

/// The holes that count. Cargo's answers come from the checkout, so a workspace the range removes has none for the merge base: what it held
/// is gone at the tip and cannot be new there. Every other hole stays, and so does one of a file `at_tip`. Where that is not known, the hole
/// stays too, and its reason says why.
pub fn holes(errors: Vec<ExtractError>, at_tip: &dyn Fn(&str) -> Result<bool, String>) -> Vec<ExtractError> {
    let counts = |e: ExtractError| {
        if e.extractor != "cargo" {
            return Some(e);
        }
        match at_tip(&e.file) {
            Ok(there) => there.then_some(e),
            Err(why) => Some(ExtractError {
                reason: format!("{}; whether the pushed tip still has this file is not known: {why}", e.reason),
                ..e
            }),
        }
    };
    errors.into_iter().filter_map(counts).collect()
}

/// What the model of one revision says: its unresolved references and the files its readers could not read ([`holes`]).
#[derive(Debug, Clone, Default)]
pub struct Read {
    /// The unresolved references of what could be read.
    pub unresolved: Vec<Unresolved>,
    /// The files that could not be read.
    pub holes: Vec<ExtractError>,
    /// The files that git did read and that are no text.
    pub no_text: BTreeSet<String>,
}

/// What the model says at a revision, read without the text of some files.
pub type ReadSide<'a> = dyn Fn(&str, &BTreeSet<String>) -> Result<Read, String> + 'a;

/// The merge base as a side.
#[derive(Debug)]
struct Base {
    known: Vec<Unresolved>,
    /// The files that are no text there and that the range changes, each with its reason: the model is one without what stands in them.
    repaired: BTreeMap<String, String>,
}

/// The merge base as a side. A file that could not be read there makes it not measured, unless git read it, it is no text and the range changes
/// it: then `read` is asked again without its text, since a reader that fails says nothing of any file. Where `changed` is not known, or a
/// file could not be read for another reason, the hole stays. A reader that needs the text (a workflow, `paddock.ci.json`) fails again, and the
/// first reason is the true one.
fn base_side(
    read: &dyn Fn(&BTreeSet<String>) -> Result<Read, String>,
    changed: &dyn Fn() -> Result<Vec<String>, String>,
) -> Result<Base, String> {
    let mut repaired: BTreeMap<String, String> = BTreeMap::new();
    // Ends: each turn adds a file of the range, or is the last one.
    loop {
        let side = read(&repaired.keys().cloned().collect())?;
        let Some(hole) = crate::repo_model::hole(&side.holes) else {
            return Ok(Base {
                known: side.unresolved,
                repaired,
            });
        };
        let no_way = |file: &str, why: &str| {
            format!(
                "{why}, and this check can't compare the rest of the tree without {file}. So a branch that repairs it can't pass here: push again, and if it says the same, ask the user how the repair may land"
            )
        };
        if let Some((file, why)) = side.holes.iter().find_map(|e| repaired.get_key_value(&e.file)) {
            return Err(no_way(file, why));
        }
        let changed = changed().map_err(|why| format!("{hole}; whether the range changes that file is not known: {why}"))?;
        let repairs = |e: &ExtractError| changed.contains(&e.file) && side.no_text.contains(&e.file);
        if !side.holes.iter().all(repairs) {
            let stuck = side.holes.iter().find(|e| changed.contains(&e.file) && !repairs(e));
            return Err(stuck.map_or(hole, |e| no_way(&e.file, &e.reason)));
        }
        repaired.extend(side.holes.into_iter().map(|e| (e.file, e.reason)));
    }
}

/// The warnings about the files that the range repairs: one for each, then one for each reference in them that resolves to nothing at the tip.
fn repaired_text(repaired: &BTreeMap<String, String>, apart: &[Unresolved], text_of: &dyn Fn(&str) -> Option<String>) -> String {
    let mut lines: Vec<String> = repaired
        .iter()
        .map(|(file, why)| {
            format!("::warning::unresolved-imports: on the merge base {why}, so what {file} referred to there is not known. Every other file is compared.")
        })
        .collect();
    // per-item: one finding names its own file and line, and these are the references of the few files that a range repairs
    lines.extend(apart.iter().map(|u| {
        let line = text_of(&u.referrer).map_or(1, |t| line_of(u, &t));
        format!(
            "::warning file={},line={line}::unresolved-imports: not compared, so it may be new: {} ({}){}",
            u.referrer,
            u.reference,
            u.why,
            advice(u)
        )
    }));
    lines.join("\n")
}

/// Whether the tree of `rev` has `file`; `Err`: git's own words.
fn in_tree(root: &Path, rev: &str, file: &str) -> Result<bool, String> {
    let listed = Real.run("git", &["ls-tree", "--name-only", rev, "--", file], root, None);
    listed.map(|out| !out.trim().is_empty()).map_err(|e| e.to_string())
}

/// The verdict over what each side's model said: `Err` of a side is its reason for not being read.
pub fn judge(
    base: Result<Vec<Unresolved>, String>,
    head: Result<Vec<Unresolved>, String>,
    renames: &BTreeMap<String, String>,
    text_of: &dyn Fn(&str) -> Option<String>,
) -> Result<Report, CliError> {
    let not_measured = |side: &str, why: String| {
        CliError::new(
            Exit::NotMeasured,
            format!("::error::unresolved-imports: the model of the {side} could not be read: {why}"),
        )
        .with_hint("This is not a finding in your change. Take the step that the message names; where it names none, repair what it names and push again.")
    };
    let base = base.map_err(|e| not_measured("merge base", e))?;
    let head = head.map_err(|e| not_measured("pushed tip", e))?;
    let fresh = new_unresolved(&base, &head, renames);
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
                "::error file={},line={line}::unresolved-imports: {} ({}){}",
                u.referrer,
                u.reference,
                u.why,
                advice(u)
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

fn world_unresolved(
    root: &Path,
    history: &GitHistory,
    graph: &crate::plan::RepoGraph,
    rev: &str,
    at_tip: &dyn Fn(&str) -> Result<bool, String>,
    without: &BTreeSet<String>,
) -> Result<Read, String> {
    let bulk = crate::repo_model::GitBulk::new(root, Some(rev)).reading_as_empty(without);
    let (world, _) = crate::repo_model::build_world_with(root, history, graph, Some(rev), &bulk)?;
    let unresolved = world.model.unresolved().into_iter().cloned().collect();
    Ok(Read {
        unresolved,
        holes: holes(world.errors, at_tip),
        no_text: bulk.no_text(),
    })
}

/// The check over the checkout at `root`: the range's merge base and tip, the files the range renamed (one `git diff -M`), and `read_side`,
/// which gives what the model says at a revision (the planner's own, [`world_unresolved`]).
pub fn command_with(root: &Path, range: &str, read_side: &ReadSide<'_>) -> Result<Report, CliError> {
    let (a, b) = ends(range)?;
    let git = crate::git::Git::new(root);
    let merge_base = git
        .merge_base(a, b)
        .and_then(|found| found.ok_or_else(|| format!("{a} and {b} have no common commit")));
    let tip = git.known_commit(b);
    let changed = || match (&merge_base, &tip) {
        (Ok(m), Ok(t)) => git.changed_paths(m, t),
        (Err(e), _) | (_, Err(e)) => Err(e.clone()),
    };
    let base = merge_base
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|r| base_side(&|without| read_side(r, without), &changed));
    let mut tip_side = tip
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|r| read_side(r, &BTreeSet::new()))
        .and_then(|read| side_of(&read.holes, read.unresolved));
    // The renames of the range, one call: a file that only moved keeps what the base knew of it. Unreadable: not measured.
    let renames: Result<BTreeMap<String, String>, String> = match (&merge_base, &tip) {
        (Ok(m), Ok(t)) => git
            .moves(&[m.as_str(), t.as_str()])
            .map(|v| {
                v.into_iter()
                    .filter_map(|m| match m {
                        crate::git::Moved::Renamed { from, to } => Some((from, to)),
                        crate::git::Moved::Deleted(_) => None,
                    })
                    .collect()
            })
            .map_err(|e| format!("the renames of {range} could not be read: {e}")),
        _ => Ok(BTreeMap::new()),
    };
    let renames = match renames {
        Ok(r) => r,
        Err(why) => {
            return Err(CliError::new(Exit::NotMeasured, format!("::error::unresolved-imports: {why}"))
                .with_hint("This is not a finding in your change. Take the step that the message names; where it names none, repair what it names and push again."));
        }
    };
    let at = tip.unwrap_or_else(|_| b.to_string());
    let text_of = |f: &str| {
        let text = Real.run("git", &["show", &format!("{at}:{f}")], root, None);
        crate::log_text::or_warn(
            text,
            &format!("unresolved-imports: the line in {f} is not known, so line 1 is named"),
        )
    };
    let (known, repaired) = match base {
        Ok(base) => (Ok(base.known), base.repaired),
        Err(why) => (Err(why), BTreeMap::new()),
    };
    if repaired.is_empty() {
        return judge(known, tip_side, &renames, &text_of);
    }
    let now: BTreeSet<&str> = repaired.keys().map(|f| renames.get(f).unwrap_or(f).as_str()).collect();
    let apart: Vec<Unresolved> = match &mut tip_side {
        Ok(at_tip) => at_tip.extract_if(.., |u| now.contains(u.referrer.as_str())).collect(),
        Err(_) => Vec::new(),
    };
    let warning = repaired_text(&repaired, &apart, &text_of);
    judge(known, tip_side, &renames, &text_of)
        .map(|report| {
            let mut data = report.json().clone();
            data["notCompared"] = json!(apart.len());
            Report::new(data, format!("{warning}\n{}, {} not compared", report.text, apart.len()))
        })
        .map_err(|e| CliError {
            message: format!("{warning}\n{}", e.message),
            ..e
        })
}

/// `./dev check unresolved`.
pub fn command(range: &str, root: Option<PathBuf>) -> Result<Report, CliError> {
    let root = match root {
        Some(r) => r,
        None => {
            let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("The current folder cannot be read: {e}.")))?;
            PathBuf::from(Real.run("git", &["rev-parse", "--show-toplevel"], &cwd, None)?.trim())
        }
    };
    let history = GitHistory::new(&root);
    let graph = read_graph(&root, &history).map_err(|e| e.to_string());
    let tip = ends(range)?.1;
    // per-item: one question for each hole, and a range removes a workspace once in months
    let at_tip = |file: &str| in_tree(&root, tip, file);
    command_with(&root, range, &|rev, without| match &graph {
        Ok(g) => world_unresolved(&root, &history, g, rev, &at_tip, without),
        Err(e) => Err(format!("the repository graph: {e}")),
    })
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

    const NO_RENAMES: BTreeMap<String, String> = BTreeMap::new();

    fn no_text(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn a_computed_import_the_base_lacks_is_red_with_file_line_and_next_step() {
        let head = found_in(COMPUTED);
        assert_eq!(head.len(), 1, "the planner calls the computed import unresolved: {head:?}");
        let e = judge(Ok(vec![]), Ok(head), &NO_RENAMES, &|_| Some(COMPUTED.to_string()))
            .err()
            .unwrap();
        assert_eq!(e.exit, Exit::Refused);
        let said = format!("{e:?}{e}");
        assert!(said.contains("ui/src/a.spec.ts"), "{said}");
        assert!(said.contains("line=3"), "{said}");
        assert!(said.contains("write a literal import, or declare what it loads"), "{said}");
        // The advice is for this kind only: an import of a missing file and an unreadable file get their own text.
        let gone = Unresolved {
            referrer: "a.ts".into(),
            node: None,
            reference: "./gone".into(),
            why: NO_TRACKED_FILE.into(),
        };
        assert!(advice(&gone).contains("correct the import's path") && !advice(&gone).contains("literal import"));
        let whole = Unresolved {
            reference: WHOLE_FILE.into(),
            why: "not UTF-8".into(),
            ..gone.clone()
        };
        assert!(advice(&whole).contains("readable as source") && !advice(&whole).contains("literal import"));
        let other = Unresolved {
            reference: "scripts/x.sh".into(),
            why: "a path that resolves to nothing".into(),
            ..gone
        };
        assert_eq!(advice(&other), "", "only the reason when the kind is unknown");
    }

    #[test]
    fn a_literal_import_is_green() {
        let head = found_in(LITERAL);
        // Control: the same file with a computed import is red above, so the literal one being green is a verdict and not blindness.
        assert!(head.is_empty(), "{head:?}");
        let ok = judge(Ok(vec![]), Ok(head), &NO_RENAMES, &no_text).unwrap();
        assert_eq!(ok.json()["new"], 0);
    }

    #[test]
    fn an_unresolved_reference_main_already_has_does_not_block() {
        let on_main = found_in(COMPUTED);
        let ok = judge(Ok(on_main.clone()), Ok(on_main), &NO_RENAMES, &no_text).unwrap();
        assert_eq!(ok.json()["new"], 0);
        assert_eq!(ok.json()["onBase"], 1);
        // Control: a second computed import in the same file makes the count grow, and that is new.
        let two = found_in(&format!("{COMPUTED}const n = await import(OTHER);\n"));
        assert_eq!(new_unresolved(&found_in(COMPUTED), &two, &NO_RENAMES).len(), 1, "{two:?}");
        // Removing one of two is an improvement, never red.
        assert!(new_unresolved(&two, &found_in(COMPUTED), &NO_RENAMES).is_empty());
    }

    #[test]
    fn a_side_that_cannot_be_read_is_not_measured_never_a_pass() {
        for (b, h) in [(Err("no tree".to_string()), Ok(vec![])), (Ok(vec![]), Err("no tree".to_string()))] {
            let e = judge(b, h, &NO_RENAMES, &no_text).err().unwrap();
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
    #[test]
    fn a_model_with_a_failed_reader_is_not_a_side_never_a_green_one() {
        let hole = ExtractError {
            extractor: "code",
            file: "crates/a/src/lib.rs".into(),
            reason: "not UTF-8".into(),
        };
        // The base had no computed import and the tip has one, but a reader failed at the tip: the side is Err, so the row is not measured.
        let tip = side_of(std::slice::from_ref(&hole), found_in(COMPUTED));
        assert!(tip.as_ref().is_err_and(|e| e.contains("crates/a/src/lib.rs")), "{tip:?}");
        let e = judge(Ok(vec![]), tip, &NO_RENAMES, &no_text).err().unwrap();
        assert_eq!(e.exit, Exit::NotMeasured);
        // Control: the same references with no failed reader are red.
        let ok = side_of(&[], found_in(COMPUTED)).unwrap();
        assert_eq!(judge(Ok(vec![]), Ok(ok), &NO_RENAMES, &no_text).err().unwrap().exit, Exit::Refused);
    }

    /// The range of feat/run removed `tools/throttle`: the merge base has its manifest and the checkout has no answer for it.
    #[test]
    fn a_workspace_the_range_removes_is_no_hole_in_the_merge_base() {
        let hole = |extractor, file: &str| ExtractError {
            extractor,
            file: file.into(),
            reason: "not recorded in this run".into(),
        };
        let all = || {
            vec![
                hole("cargo", "tools/gone/Cargo.toml"),
                hole("cargo", "crates/Cargo.toml"),
                hole("code", "tools/gone/x.ts"),
            ]
        };
        let left = holes(all(), &|f| Ok(!f.starts_with("tools/gone/")));
        let files: Vec<&str> = left.iter().map(|e| e.file.as_str()).collect();
        assert_eq!(
            files,
            ["crates/Cargo.toml", "tools/gone/x.ts"],
            "what the tip has, and what no removal explains"
        );
        assert_eq!(holes(all(), &|_| Ok(true)).len(), 3);
    }

    #[test]
    fn a_pure_rename_of_a_file_main_already_has_is_not_new() {
        let on_main = found_in(COMPUTED);
        let mut moved = on_main.clone();
        moved[0].referrer = "ui/src/b.spec.ts".into();
        let renames: BTreeMap<String, String> = [("ui/src/a.spec.ts".to_string(), "ui/src/b.spec.ts".to_string())].into();
        assert!(new_unresolved(&on_main, &moved, &renames).is_empty());
        // Control: without the rename list the moved file reads as new.
        assert_eq!(new_unresolved(&on_main, &moved, &NO_RENAMES).len(), 1);
    }

    /// A repository of four commits made by one `git fast-import` (two git starts): c0 a spec with no computed import; c1 adds one;
    /// c2 renames the file; c3 drops the computed import.
    fn history() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str], stdin: Option<&[u8]>| {
            Real.run("git", args, dir.path(), stdin).unwrap();
        };
        git(&["init", "-q", "-b", "main"], None);
        let file = |m: &mut String, path: &str, body: &str| m.push_str(&format!("M 100644 inline {path}\ndata {}\n{body}\n", body.len()));
        let commit = |m: &mut String, mark: u32, from: Option<u32>, body: &dyn Fn(&mut String)| {
            m.push_str(&format!(
                "commit refs/heads/main\nmark :{mark}\ncommitter t <t@t> {mark} +0000\ndata 2\nc{}\n",
                mark - 1
            ));
            if let Some(f) = from {
                m.push_str(&format!("from :{f}\n"));
            }
            body(m);
            m.push('\n');
        };
        let plain = "it('a', () => {});\nconst x = 1;\nconst y = 2;\nconst z = 3;\n";
        let computed = format!("{plain}export const l = () => import(NAME);\n");
        let mut s = String::new();
        commit(&mut s, 1, None, &|m| file(m, "a.spec.ts", plain));
        commit(&mut s, 2, Some(1), &|m| file(m, "a.spec.ts", &computed));
        commit(&mut s, 3, Some(2), &|m| {
            m.push_str("D a.spec.ts\n");
            file(m, "b.spec.ts", &computed);
        });
        commit(&mut s, 4, Some(3), &|m| file(m, "b.spec.ts", plain));
        for (n, name) in [(1, "c0"), (2, "c1"), (3, "c2"), (4, "c3")] {
            s.push_str(&format!("reset refs/tags/{name}\nfrom :{n}\n\n"));
        }
        git(&["fast-import", "--quiet"], Some(s.as_bytes()));
        dir
    }

    /// The model of the checkout at a revision as the check reads it, over a stand-in that counts each spec's computed imports there
    /// (the planner's own count is tested above): `git ls-tree` and `git show` of that revision, so base and tip really are two trees.
    fn read_at(root: &Path) -> impl Fn(&str, &BTreeSet<String>) -> Result<Read, String> + '_ {
        move |rev, _| {
            let names = Real
                .run("git", &["ls-tree", "-r", "--name-only", rev], root, None)
                .map_err(|e| e.to_string())?;
            let mut out = Vec::new();
            for name in names.lines() {
                let text = Real
                    .run("git", &["show", &format!("{rev}:{name}")], root, None)
                    .map_err(|e| e.to_string())?;
                let n = text.lines().filter(|l| l.contains("import(NAME)")).count();
                if n > 0 {
                    out.push(Unresolved {
                        referrer: name.to_string(),
                        node: None,
                        reference: format!("{n} dynamic import(s) with a computed specifier"),
                        why: NO_TRACKED_FILE.into(),
                    });
                }
            }
            Ok(Read {
                unresolved: out,
                ..Read::default()
            })
        }
    }

    #[test]
    fn the_command_reads_the_merge_base_and_the_tip_apart() {
        let dir = history();
        let read = read_at(dir.path());
        let run = |range: &str| command_with(dir.path(), range, &read);
        // Only at the tip: red, naming the file and its line.
        let e = run("c0..c1").err().unwrap();
        assert_eq!(e.exit, Exit::Refused);
        assert!(format!("{e:?}{e}").contains("a.spec.ts,line=5"), "{e:?}");
        // Only at the base: the change removes it, so it is green (and not the tip compared with itself, which would also be green:
        // the controls above and below tell the two apart).
        assert_eq!(run("c1..c3").unwrap().json()["new"], 0);
        assert_eq!(run("c1..c3").unwrap().json()["onBase"], 1);
        // On both sides: green.
        assert_eq!(run("c1..c1").unwrap().json()["new"], 0);
        // A pure rename of a file the base already has it for: green, by git's rename list for the range.
        assert_eq!(run("c1..c2").unwrap().json()["new"], 0);
        // Control: the same range read the other way round (the tip is the older commit) is green too, which is why the first line
        // needs the tip to be the one that is read for the finding.
        assert_eq!(run("c1..c0").unwrap().json()["new"], 0);
        // Not measured: a revision git does not know.
        assert_eq!(run("c0..nope").err().unwrap().exit, Exit::NotMeasured);
    }

    /// The finding stands when the file's text can't be had; that its line is a guess is said.
    #[test]
    fn a_line_that_cannot_be_looked_up_is_said() {
        let dir = history();
        let tip = crate::git::Git::new(dir.path()).known_commit("c1").unwrap();
        let read = |rev: &str, _: &BTreeSet<String>| {
            let found = Unresolved {
                referrer: "ghost.ts".into(),
                node: None,
                reference: "./gone".into(),
                why: NO_TRACKED_FILE.into(),
            };
            Ok(Read {
                unresolved: if rev == tip { vec![found] } else { vec![] },
                ..Read::default()
            })
        };
        let (answer, said) = crate::log_text::heard(|| command_with(dir.path(), "c0..c1", &read));
        assert_eq!(answer.err().unwrap().exit, Exit::Refused);
        assert!(said.contains("the line in ghost.ts is not known"), "{said}");
    }

    /// Where git does not say whether the tip has the file, the hole stays, and git's words stand beside cargo's.
    #[test]
    fn a_question_that_git_cannot_answer_keeps_the_hole_and_says_why() {
        let dir = history();
        let hole = ExtractError {
            extractor: "cargo",
            file: "a.spec.ts".into(),
            reason: "not recorded in this run".into(),
        };
        let left = |rev: &str| holes(vec![hole.clone()], &|f| in_tree(dir.path(), rev, f));
        assert_eq!(left("c1"), std::slice::from_ref(&hole), "the tip has it");
        assert_eq!(left("c2"), [], "the tip has it no longer");
        let said = side_of(&left("nope"), vec![]).unwrap_err();
        assert!(
            said.contains("not recorded in this run") && said.contains("Not a valid object name nope"),
            "{said}"
        );
    }

    /// The whole command over a repository whose second commit removes a workspace.
    #[test]
    fn graph_the_command_measures_a_range_that_removes_a_workspace_and_no_other_hole() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let mut all = vec!["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"];
            all.extend(args);
            Real.run("git", &all, dir.path(), None).unwrap();
        };
        let put = |path: &str, text: &str| {
            let file = dir.path().join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        put("docs/repo-graph.toml", include_str!("../../../docs/repo-graph.toml"));
        for name in ["gone", "stays"] {
            put(
                &format!("tools/{name}/Cargo.toml"),
                &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace]\n"),
            );
            put(&format!("tools/{name}/src/lib.rs"), "");
        }
        git(&["init", "-q", "-b", "main"]);
        git(&["add", "-A"]);
        git(&["commit", "-qm", "one"]);
        git(&["rm", "-rq", "tools/gone"]);
        git(&["commit", "-qm", "two"]);
        let run = |range: &str| command(range, Some(dir.path().to_path_buf()));
        assert_eq!(run("HEAD~1..HEAD").unwrap().json()["new"], 0);
        // Control: this tip has the workspace, and the checkout has no answer for it.
        let e = run("HEAD~1..HEAD~1").err().unwrap();
        assert_eq!(e.exit, Exit::NotMeasured);
        assert!(format!("{e:?}{e}").contains("tools/gone/Cargo.toml"), "{e:?}");
    }

    /// Roadmap 1869: main holds a file that its reader can't read. The branch that repairs it passes with a warning; one that leaves it, or
    /// whose own tip has such a file, is not measured.
    #[test]
    fn graph_a_range_that_repairs_an_unreadable_file_of_the_base_passes_with_a_warning() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let mut all = vec!["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"];
            all.extend(args);
            Real.run("git", &all, dir.path(), None).unwrap();
        };
        let put = |path: &str, bytes: &[u8]| {
            let file = dir.path().join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, bytes).unwrap();
        };
        let commit = |tag: &str| {
            git(&["add", "-A"]);
            git(&["commit", "-qm", tag]);
            git(&["tag", tag]);
        };
        put("docs/repo-graph.toml", include_bytes!("../../../docs/repo-graph.toml"));
        put(
            "tools/x/Cargo.toml",
            b"[package]\nname = \"x\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace]\n",
        );
        let lib = "tools/x/src/lib.rs";
        // Only a source that names a file is read.
        put(lib, b"const T: &str = include_str!(\"lib.rs\"); // \xff\n");
        // Main has a reference that resolves to nothing already; it stays known although the base's reader failed.
        put("tools/x/src/old.rs", b"const T: &str = include_str!(\"gone.txt\");\n");
        put(
            "tools/x/src/user.rs",
            b"const T: &str = include_str!(\"data.txt\");\nconst L: &str = include_str!(\"lib.rs\");\n",
        );
        put("tools/x/src/data.txt", b"text\n");
        git(&["init", "-q", "-b", "main"]);
        commit("broken");
        put("README.md", b"text\n");
        commit("untouched");
        put(lib, b"const T: &str = include_str!(\"lib.rs\"); // \xff\xff\n");
        commit("still-broken");
        put(lib, b"const T: &str = include_str!(\"lib.rs\");\n");
        commit("repaired");
        put(lib, b"const T: &str = include_str!(\"nowhere.txt\");\n");
        commit("with-an-odd-one");
        // Beside the repair: a file that the range doesn't touch loses what it names, and one that it touches keeps its old fault.
        git(&["checkout", "-q", "repaired"]);
        git(&["rm", "-q", "tools/x/src/data.txt"]);
        put("tools/x/src/old.rs", b"const T: &str = include_str!(\"gone.txt\"); // touched\n");
        commit("repaired-and-deleted");
        // A workflow that is text and no YAML: only a file that is no text is left out.
        let flow = ".gitea/workflows/x.yml";
        put(flow, b"jobs: [\n");
        commit("no-yaml");
        put(flow, b"jobs: {}\n");
        commit("yaml");
        // Repaired under another name.
        let odd = |name: &str, end: &[u8]| {
            let body = "// a line that both have, so that git sees a rename\n".repeat(9);
            put(
                &format!("tools/x/src/{name}.rs"),
                &[body.as_bytes(), b"const T: &str = include_str!(\"gone.txt\"); // ", end].concat(),
            );
        };
        odd("before", b"\xff\n");
        commit("odd");
        std::fs::remove_file(dir.path().join("tools/x/src/before.rs")).unwrap();
        odd("after", b"\n");
        commit("renamed");
        // A workflow that is no text: without its text it is no workflow either.
        put(flow, b"jobs: {} # \xff\n");
        commit("no-text-flow");
        put(flow, b"jobs: {}\n");
        commit("text-flow");
        // The same unreadable text with another mode: the range changes the file and repairs nothing.
        git(&["checkout", "-q", "broken"]);
        git(&["update-index", "--chmod=+x", lib]);
        git(&["commit", "-q", "-m", "x"]);
        git(&["branch", "other-mode"]);
        let run = |range: &str| command(range, Some(dir.path().to_path_buf()));
        let counts = |r: &Report| ["new", "onBase", "notCompared"].map(|k| r.json()[k].as_u64());
        let ok = run("broken..repaired").unwrap();
        assert_eq!(counts(&ok), [Some(0), Some(1), Some(0)]);
        assert!(ok.text.contains("::warning::") && ok.text.contains(lib), "{}", ok.text);
        // A reference in the repaired file itself may stand on main: it is named, and counted apart.
        let odd = run("broken..with-an-odd-one").unwrap();
        assert_eq!(counts(&odd), [Some(0), Some(1), Some(1)]);
        assert!(
            odd.text.contains("::warning file=tools/x/src/lib.rs,line=1::") && odd.text.contains("nowhere.txt"),
            "{}",
            odd.text
        );
        let e = run("no-text-flow..text-flow").err().unwrap();
        assert_eq!(e.exit, Exit::NotMeasured);
        let says = |what: &str| e.message.contains(what);
        assert!(
            says("x.yml is not UTF-8 text") && says("ask the user") && !says("empty"),
            "{}",
            e.message
        );
        assert_eq!(counts(&run("odd..renamed").unwrap()), [Some(0), Some(2), Some(1)]);
        // Every other file is judged as without a repair, and the refusal still names the repair first.
        let e = run("broken..repaired-and-deleted").err().unwrap();
        assert_eq!(e.exit, Exit::Refused);
        let says = |what: &str| e.message.contains(what);
        assert!(e.message.starts_with("::warning::") && says(lib), "{}", e.message);
        assert!(says("user.rs") && says("data.txt") && !says("gone.txt"), "{}", e.message);
        assert_eq!(e.message.matches("::error ").count(), 1, "{}", e.message);
        for (range, named) in [
            ("broken..untouched", lib),
            ("broken..still-broken", lib),
            ("broken..other-mode", lib),
            ("no-yaml..yaml", flow),
        ] {
            let e = run(range).err().unwrap_or_else(|| panic!("{range} passed"));
            assert_eq!(e.exit, Exit::NotMeasured, "{range}: {}", e.message);
            assert!(e.message.contains(named), "{range}: {}", e.message);
        }
    }

    #[test]
    fn a_hole_of_the_base_stays_unless_the_range_changes_every_file_that_is_no_text() {
        // The base holds `broken`: one reader names the first of them that is not left out, or several name theirs at once. Those in `unread`
        // git could not read.
        let asked = |at_once: bool, broken: &[&str], unread: &[&str], changed: Result<Vec<String>, String>| {
            let read = |without: &BTreeSet<String>| {
                let most = if at_once { broken.len() } else { 1 };
                let named: Vec<&&str> = broken.iter().filter(|f| !without.contains(**f)).take(most).collect();
                let hole = |f: &&&str| ExtractError {
                    extractor: "code",
                    file: f.to_string(),
                    reason: "a reason".into(),
                };
                Ok(Read {
                    holes: named.iter().map(hole).collect(),
                    no_text: named.iter().filter(|f| !unread.contains(f)).map(|f| f.to_string()).collect(),
                    ..Read::default()
                })
            };
            base_side(&read, &|| changed.clone())
        };
        let files = |f: &[&str]| Ok(f.iter().map(|f| f.to_string()).collect::<Vec<_>>());
        for at_once in [false, true] {
            let both = asked(at_once, &["a.rs", "b.rs"], &[], files(&["b.rs", "a.rs"])).unwrap();
            assert_eq!(both.repaired.into_keys().collect::<Vec<_>>(), ["a.rs", "b.rs"]);
            for (broken, unread, changed, named) in [
                (&["a.rs"][..], &[][..], files(&["b.rs"]), "a.rs"),
                (&["a.rs", "b.rs"], &[], files(&["a.rs"]), "b.rs"),
                (&["a.rs"], &["a.rs"], files(&["a.rs"]), "a.rs"),
                (&["a.rs"], &[], Err("git gave no answer".into()), "git gave no answer"),
            ] {
                let why = asked(at_once, broken, unread, changed).unwrap_err();
                assert!(why.contains(named), "{at_once}: {why}");
                // The range changes the file and it stays a hole (a workflow with broken YAML): no push of it helps.
                assert_eq!(why.contains("ask the user"), !unread.is_empty(), "{at_once}: {why}");
            }
        }
    }
}
