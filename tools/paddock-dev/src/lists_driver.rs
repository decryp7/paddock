//! `./dev merge lists-driver <base> <ours> <theirs> <path>`: the git merge driver of the generated check lists (`merge=lists` in
//! .gitattributes; `./dev hooks install` sets `merge.lists.driver`; user decision 404, ER-40). The result is written to `<ours>`, as git's
//! drivers do, and the exit status says whether a conflict is left.
//!
//! The lists are written by `./dev check lists` from the checks' own declarations, so two branches that each retire a check change
//! neighbouring lines of the same file and git reports a conflict that has no real disagreement in it. The driver resolves exactly that
//! and nothing else (it never runs the generator: git also runs it where there is no checkout, `merge-tree` of the trial, and the files
//! of the other side of the merge are not all in place while it runs):
//!
//! - the JSON lists (`conformance/tooling-files.json`, `conformance/paddock.ci.json`) are merged by value, through the JSON parser (ER-42):
//!   an array of entries is a set (what either side removed stays removed, what either side added is kept, ours first), an object is merged
//!   key by key, and a scalar or a key the two sides changed differently is a conflict, left as ours;
//! - the generated text (`conformance/src/checks/index.mjs` as a whole, the two tables of `conformance/README.md` between their
//!   `checks:begin` and `checks:end` lines) takes ours for a conflict hunk inside it, and a hunk outside a generated region (the README's
//!   prose) stays a conflict with git's markers. What ours leaves stale is flagged by `./dev gen check` (entries `rust-check-lists` and
//!   `conformance-check-lists`) and written by `./dev check lists`; the merge commands run it after the merge.
//!
//! A path with no rule is refused, loud and fail-closed: a driver that does not know the file's shape must not merge it.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use paddock_cli::{CliError, Exit, Report};
use serde_json::Value;
use std::path::Path;

/// How one file is generated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A JSON list: merged by value.
    Json,
    /// Text that is generated as a whole: a conflict hunk takes ours.
    Generated,
    /// Text with generated regions between `<!-- ...checks:begin` and `<!-- ...checks:end` lines: a hunk inside one takes ours.
    Regions,
}

/// Every file with the lists driver. A new generated list is a new row (open/closed), never a branch in the code below.
pub const RULES: &[(&str, Kind)] = &[
    ("conformance/tooling-files.json", Kind::Json),
    ("conformance/paddock.ci.json", Kind::Json),
    ("conformance/src/checks/index.mjs", Kind::Generated),
    ("conformance/README.md", Kind::Regions),
];

/// The kind of `path`, if the driver knows the file.
pub fn kind_for(path: &str) -> Option<Kind> {
    RULES.iter().find(|(p, _)| *p == path).map(|(_, k)| *k)
}

const OURS: &str = "ours";
const BASE: &str = "base";
const THEIRS: &str = "theirs";

/// What the merge of three texts came to.
#[derive(Debug, PartialEq, Eq)]
pub struct Merged {
    /// The merged text.
    pub text: String,
    /// Conflict hunks left in `text`, with git's markers.
    pub conflicts: usize,
    /// Hunks inside a generated region that took ours (the list may be stale until `./dev check lists` runs).
    pub took_ours: usize,
}

fn begins_region(line: &str) -> bool {
    line.starts_with("<!-- checks:begin") || line.starts_with("<!-- rust-checks:begin")
}

fn ends_region(line: &str) -> bool {
    line.starts_with("<!-- checks:end") || line.starts_with("<!-- rust-checks:end")
}

/// Resolves `diff3` (the output of `git merge-file --diff3 -p`, labels [`OURS`], [`BASE`], [`THEIRS`]) for generated text: a hunk inside
/// a generated region (all of the file for [`Kind::Generated`]) becomes ours; any other hunk is written as git's own conflict (two
/// sections, no base).
pub fn resolve(diff3: &str, kind: Kind) -> Merged {
    #[derive(PartialEq)]
    enum Part {
        Outside,
        Ours,
        Base,
        Theirs,
    }
    let mut out = String::with_capacity(diff3.len());
    let (mut part, mut conflicts, mut took_ours) = (Part::Outside, 0, 0);
    let mut in_region = kind == Kind::Generated;
    let (mut ours, mut base, mut theirs) = (String::new(), String::new(), String::new());
    for raw in diff3.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\n', '\r']);
        match part {
            Part::Outside if line == format!("<<<<<<< {OURS}") => part = Part::Ours,
            Part::Outside => {
                if kind == Kind::Regions {
                    if begins_region(line) {
                        in_region = true;
                    } else if ends_region(line) {
                        in_region = false;
                    }
                }
                out.push_str(raw);
            }
            Part::Ours if line == format!("||||||| {BASE}") => part = Part::Base,
            Part::Ours => ours.push_str(raw),
            Part::Base if line == "=======" => part = Part::Theirs,
            Part::Base => base.push_str(raw),
            Part::Theirs if line == format!(">>>>>>> {THEIRS}") => {
                let marker_inside = [&ours, &base, &theirs]
                    .iter()
                    .any(|s| s.lines().any(|l| begins_region(l) || ends_region(l)));
                if in_region && !marker_inside {
                    took_ours += 1;
                    out.push_str(&ours);
                } else {
                    conflicts += 1;
                    out.push_str(&format!("<<<<<<< {OURS}\n{ours}"));
                    if !ours.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push_str("=======\n");
                    out.push_str(&theirs);
                    if !theirs.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push_str(&format!(">>>>>>> {THEIRS}\n"));
                }
                (part, ours, base, theirs) = (Part::Outside, String::new(), String::new(), String::new());
            }
            Part::Theirs => theirs.push_str(raw),
        }
    }
    Merged {
        text: out,
        conflicts,
        took_ours,
    }
}

/// Merges one value of three. `None` when the two sides changed the same thing differently.
fn merge_value(base: Option<&Value>, ours: Option<&Value>, theirs: Option<&Value>) -> Option<Option<Value>> {
    if ours == theirs {
        return Some(ours.cloned());
    }
    if ours == base {
        return Some(theirs.cloned());
    }
    if theirs == base {
        return Some(ours.cloned());
    }
    match (base, ours, theirs) {
        (Some(Value::Array(b)), Some(Value::Array(o)), Some(Value::Array(t))) => {
            // A set: an entry either side removed stays removed, an entry either side added is kept (ours first).
            let removed = |e: &Value| (b.contains(e) && !o.contains(e)) || (b.contains(e) && !t.contains(e));
            let mut out: Vec<Value> = o.iter().filter(|e| !removed(e)).cloned().collect();
            for e in t {
                if !b.contains(e) && !out.contains(e) {
                    out.push(e.clone());
                }
            }
            Some(Some(Value::Array(out)))
        }
        (Some(Value::Object(b)), Some(Value::Object(o)), Some(Value::Object(t))) => {
            let mut keys: Vec<&String> = o.keys().collect();
            for k in t.keys() {
                if !o.contains_key(k) {
                    keys.push(k);
                }
            }
            let mut out = serde_json::Map::new();
            for k in keys {
                if let Some(v) = merge_value(b.get(k), o.get(k), t.get(k))? {
                    out.insert(k.clone(), v);
                }
            }
            Some(Some(Value::Object(out)))
        }
        (None, Some(Value::Object(o)), Some(Value::Object(t))) => merge_value(
            Some(&Value::Object(Default::default())),
            Some(&Value::Object(o.clone())),
            Some(&Value::Object(t.clone())),
        ),
        _ => None,
    }
}

/// The merge of three JSON texts, written the way the generators write it (pretty, one trailing newline, key order kept). An error
/// names why the merge is not exact.
pub fn merge_json(base: &str, ours: &str, theirs: &str) -> Result<String, String> {
    let parse =
        |what: &str, text: &str| crate::ci_run::contract::parse_text(text).map_err(|e| format!("the {what} version is refused: {e}"));
    let (b, o, t) = (parse(BASE, base)?, parse(OURS, ours)?, parse(THEIRS, theirs)?);
    let merged = merge_value(Some(&b), Some(&o), Some(&t))
        .flatten()
        .ok_or_else(|| "both sides changed the same value differently".to_string())?;
    let mut text = serde_json::to_string_pretty(&merged).map_err(|e| e.to_string())?;
    text.push('\n');
    Ok(text)
}

/// Runs the driver over the three files git hands it, and the path (`%P`).
pub fn command(base: &Path, ours: &Path, theirs: &Path, path: &str) -> Result<Report, CliError> {
    let fail = |why: String| {
        // Not 1: that is a conflict it leaves.
        CliError::new(
            Exit::NotMeasured,
            format!("::error::lists-driver: {why}. Next step: merge {path} by hand, then run `./dev check lists`."),
        )
    };
    let kind = kind_for(path).ok_or_else(|| {
        fail(format!(
            "{path} has no rule (known: {})",
            RULES.iter().map(|(p, _)| *p).collect::<Vec<_>>().join(", ")
        ))
    })?;
    let read = |p: &Path| std::fs::read_to_string(p).map_err(|e| fail(format!("{} could not be read ({e})", p.display())));
    if kind == Kind::Json {
        let text = merge_json(&read(base)?, &read(ours)?, &read(theirs)?).map_err(|e| {
            CliError::failure(format!(
                "lists-driver: {path}: {e}; resolve the conflict by hand, then run `./dev check lists`."
            ))
        })?;
        std::fs::write(ours, text).map_err(|e| fail(format!("{} could not be written ({e})", ours.display())))?;
        return Ok(Report::new(serde_json::json!({"conflicts": 0}), String::new()));
    }
    let mut cmd = crate::git_env::git();
    cmd.arg("merge-file")
        .args(["-L", OURS, "-L", BASE, "-L", THEIRS, "--diff3", "-p"])
        .arg(ours)
        .arg(base)
        .arg(theirs);
    let diff3 = cmd.output().map_err(|e| fail(format!("git could not be started ({e})")))?;
    if diff3.status.code().is_none_or(|c| !(0..128).contains(&c)) {
        return Err(fail(format!(
            "git merge-file failed: {}",
            String::from_utf8_lossy(&diff3.stderr).trim()
        )));
    }
    let text = String::from_utf8(diff3.stdout).map_err(|_| fail("the merge is not UTF-8 text".to_string()))?;
    let merged = resolve(&text, kind);
    std::fs::write(ours, &merged.text).map_err(|e| fail(format!("{} could not be written ({e})", ours.display())))?;
    if merged.conflicts > 0 {
        return Err(CliError::failure(format!(
            "lists-driver: {path} has {} conflict(s) outside its generated lists; resolve them by hand.",
            merged.conflicts
        )));
    }
    let note = if merged.took_ours > 0 {
        format!(
            "lists-driver: {path}: {} hunk(s) of a generated list took ours; run `./dev check lists` after the merge.",
            merged.took_ours
        )
    } else {
        String::new()
    };
    Ok(Report::new(serde_json::json!({"conflicts": 0, "tookOurs": merged.took_ours}), note))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff3(ours: &str, base: &str, theirs: &str) -> String {
        format!("<<<<<<< ours\n{ours}||||||| base\n{base}=======\n{theirs}>>>>>>> theirs\n")
    }

    #[test]
    fn a_hunk_inside_a_generated_region_takes_ours() {
        let text = format!(
            "prose\n<!-- checks:begin x -->\n{}<!-- checks:end -->\nmore\n",
            diff3("| C1 |\n", "| C1 |\n| C2 |\n| C3 |\n", "| C1 |\n| C3 |\n")
        );
        let m = resolve(&text, Kind::Regions);
        assert_eq!(m.text, "prose\n<!-- checks:begin x -->\n| C1 |\n<!-- checks:end -->\nmore\n");
        assert_eq!((m.conflicts, m.took_ours), (0, 1));
    }

    #[test]
    fn a_hunk_in_the_prose_stays_a_conflict() {
        let text = format!("<!-- checks:begin x -->\n<!-- checks:end -->\n{}", diff3("a\n", "x\n", "b\n"));
        let m = resolve(&text, Kind::Regions);
        assert_eq!(m.conflicts, 1);
        assert!(m.text.ends_with("<<<<<<< ours\na\n=======\nb\n>>>>>>> theirs\n"), "{}", m.text);
    }

    #[test]
    fn generated_text_takes_ours_everywhere() {
        assert_eq!(
            resolve(&diff3("a\n", "x\n", "b\n"), Kind::Generated),
            Merged {
                text: "a\n".into(),
                conflicts: 0,
                took_ours: 1
            }
        );
    }

    #[test]
    fn two_sides_that_each_retire_an_entry_leave_neither() {
        let base = r#"{"entries":[{"path":"a"},{"path":"b"},{"path":"c"}],"skip":{"C1":"x","C2":"y"}}"#;
        let ours = r#"{"entries":[{"path":"b"},{"path":"c"}],"skip":{"C1":"x","C2":"y"}}"#;
        let theirs = r#"{"entries":[{"path":"a"},{"path":"c"}],"skip":{"C2":"y"}}"#;
        let merged: Value = serde_json::from_str(&merge_json(base, ours, theirs).unwrap()).unwrap();
        assert_eq!(merged, serde_json::json!({"entries":[{"path":"c"}],"skip":{"C2":"y"}}));
    }

    #[test]
    fn a_value_both_sides_changed_differently_is_a_conflict() {
        assert!(merge_json(r#"{"a":1}"#, r#"{"a":2}"#, r#"{"a":3}"#).is_err());
    }

    #[test]
    fn only_known_paths_have_a_rule() {
        assert_eq!(kind_for("conformance/tooling-files.json"), Some(Kind::Json));
        assert!(kind_for("docs/lessons.md").is_none());
    }
}
