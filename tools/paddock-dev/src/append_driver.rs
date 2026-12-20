//! `./dev merge append-driver <base> <ours> <theirs> <path>`: the strict git merge driver of the append-only files (`merge=append` in
//! .gitattributes; `./dev hooks install` sets `merge.append.driver`; user decision 258, 2026-12-04). The result is written to `<ours>`,
//! as git's drivers do, and the exit status says whether a conflict is left.
//!
//! Two branches that each add an entry at the same place are one conflict hunk to git (both sides inserted at one point). The driver
//! runs `git merge-file` and resolves a conflict hunk only when its base side is empty, which means both sides only added lines: ours
//! then theirs are kept. Every other hunk stays a conflict with git's own markers: the same entry edited, a heading changed, an entry
//! deleted beside an append. Nothing is dropped or reordered silently. Git's union merge keeps both versions of an edited line without a
//! conflict, so a line main corrected came back beside an appended entry (merge cc0675f344, decision 408); `docs/lessons.md` and
//! `docs/benchmarks.md` took this driver in place of the union-based `lessons` driver, which is gone. A path with no rule in [`RULES`] is refused, loud
//! and fail-closed: a driver that does not know the file's entry shape must not merge it.

use paddock_cli::{CliError, Report};
use std::path::Path;

/// How one file is made of entries. A new append-only file is a new row (open/closed), never a branch in the code below.
pub struct Rule {
    /// The repository path as git hands it to the driver (`%P`).
    pub path: &'static str,
    /// The start of the first line of an entry heading. Two entries added at one point are separated by a blank line before the
    /// second one's heading, so the first one's last line never glues to it.
    pub entry_start: &'static str,
}

/// Every file with the append driver. CHANGELOG.md: entries are `### ` blocks under `## Unreleased`, newest first. docs/rules.md: a
/// new rule is a `## ` section at the end, written with `NEW-<slug>.` for its number until a train numbers it (user decision 417).
pub const RULES: &[Rule] = &[
    Rule {
        path: "CHANGELOG.md",
        entry_start: "### ",
    },
    Rule {
        path: "docs/rules.md",
        entry_start: "## ",
    },
    // The lessons log and the benchmarks file only gain sections (a `## ` heading or a plain first line, so any non-blank start is one):
    // an empty `entry_start` keeps the blank line between two sections added at one point, which git's union merge dropped.
    Rule {
        path: "docs/lessons.md",
        entry_start: "",
    },
    Rule {
        path: "docs/benchmarks.md",
        entry_start: "",
    },
];

/// The rule of `path`, if the driver knows the file.
pub fn rule_for(path: &str) -> Option<&'static Rule> {
    RULES.iter().find(|r| r.path == path)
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
}

/// Merges `diff3` (the output of `git merge-file --diff3 -p`, labels [`OURS`], [`BASE`], [`THEIRS`]): a hunk with an empty base side
/// becomes ours then theirs; a hunk with a base side is written as git's own conflict (two sections, no base), so the user sees the
/// usual markers.
pub fn resolve(diff3: &str, rule: &Rule) -> Merged {
    #[derive(PartialEq)]
    enum Part {
        Outside,
        Ours,
        Base,
        Theirs,
    }
    let mut out = String::with_capacity(diff3.len());
    let (mut part, mut conflicts) = (Part::Outside, 0);
    let (mut ours, mut base, mut theirs) = (String::new(), String::new(), String::new());
    for raw in diff3.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\n', '\r']);
        match part {
            Part::Outside if line == format!("<<<<<<< {OURS}") => part = Part::Ours,
            Part::Outside => out.push_str(raw),
            Part::Ours if line == format!("||||||| {BASE}") => part = Part::Base,
            Part::Ours => ours.push_str(raw),
            Part::Base if line == "=======" => part = Part::Theirs,
            Part::Base => base.push_str(raw),
            Part::Theirs if line == format!(">>>>>>> {THEIRS}") => {
                if base.is_empty() {
                    push_both(&mut out, &ours, &theirs, rule);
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
    Merged { text: out, conflicts }
}

/// Ours then theirs, with a blank line between when ours ends on a text line and theirs starts an entry.
fn push_both(out: &mut String, ours: &str, theirs: &str, rule: &Rule) {
    out.push_str(ours);
    if !ours.is_empty() && !ours.ends_with('\n') {
        out.push('\n');
    }
    let ends_blank = ours.lines().next_back().is_none_or(|l| l.trim().is_empty());
    let starts_blank = theirs.lines().next().is_some_and(|l| l.trim().is_empty());
    if !ends_blank && !starts_blank && theirs.starts_with(rule.entry_start) {
        out.push('\n');
    }
    out.push_str(theirs);
}

/// Runs the driver over the three files git hands it, and the path (`%P`).
pub fn command(base: &Path, ours: &Path, theirs: &Path, path: &str) -> Result<Report, CliError> {
    let fail = |why: String| {
        CliError::failure(format!(
            "::error::append-driver: {why}. Next step: merge {path} by hand and keep both sides' entries."
        ))
    };
    let rule = rule_for(path).ok_or_else(|| {
        fail(format!(
            "{path} has no rule (known: {})",
            RULES.iter().map(|r| r.path).collect::<Vec<_>>().join(", ")
        ))
    })?;
    let merge_file = |extra: &[&str], write: bool| {
        let mut cmd = crate::git_env::git();
        cmd.arg("merge-file").args(["-L", OURS, "-L", BASE, "-L", THEIRS]).args(extra);
        if !write {
            cmd.arg("-p");
        }
        cmd.arg(ours).arg(base).arg(theirs);
        cmd.output().map_err(|e| fail(format!("git could not be started ({e})")))
    };
    let git_failed = |out: &std::process::Output| out.status.code().is_none_or(|c| !(0..128).contains(&c));
    let diff3 = merge_file(&["--diff3"], false)?;
    if git_failed(&diff3) {
        return Err(fail(format!(
            "git merge-file failed: {}",
            String::from_utf8_lossy(&diff3.stderr).trim()
        )));
    }
    let text = String::from_utf8(diff3.stdout).map_err(|_| fail("the merge is not UTF-8 text".to_string()))?;
    let merged = resolve(&text, rule);
    std::fs::write(ours, &merged.text).map_err(|e| fail(format!("{} could not be written ({e})", ours.display())))?;
    if merged.conflicts > 0 {
        return Err(CliError::failure(format!(
            "append-driver: {path} has {} conflict(s) where the two sides changed the same lines; resolve them by hand.",
            merged.conflicts
        )));
    }
    Ok(Report::new(serde_json::json!({"conflicts": 0}), String::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULE: Rule = Rule {
        path: "x.md",
        entry_start: "### ",
    };

    fn diff3(ours: &str, base: &str, theirs: &str) -> String {
        format!("<<<<<<< ours\n{ours}||||||| base\n{base}=======\n{theirs}>>>>>>> theirs\n")
    }

    #[test]
    fn a_hunk_with_an_empty_base_keeps_ours_then_theirs() {
        let m = resolve(&format!("a\n{}z\n", diff3("### A\n- a\n\n", "", "### B\n- b\n\n")), &RULE);
        assert_eq!(
            m,
            Merged {
                text: "a\n### A\n- a\n\n### B\n- b\n\nz\n".into(),
                conflicts: 0
            }
        );
    }

    #[test]
    fn an_entry_heading_never_glues_to_the_text_before_it() {
        let m = resolve(&diff3("### A\n- a\n", "", "### B\n- b\n"), &RULE);
        assert_eq!(
            m,
            Merged {
                text: "### A\n- a\n\n### B\n- b\n".into(),
                conflicts: 0
            }
        );
        let m = resolve(&diff3("\n### A\n- a\n", "", "\n### B\n- b\n"), &RULE);
        assert_eq!(m.text, "\n### A\n- a\n\n### B\n- b\n");
    }

    #[test]
    fn a_hunk_with_a_base_side_stays_a_conflict_without_the_base_section() {
        let m = resolve(&diff3("- a\n", "- x\n", "- b\n"), &RULE);
        assert_eq!(
            m,
            Merged {
                text: "<<<<<<< ours\n- a\n=======\n- b\n>>>>>>> theirs\n".into(),
                conflicts: 1
            }
        );
    }

    #[test]
    fn text_without_a_conflict_is_unchanged() {
        assert_eq!(
            resolve("a\nb", &RULE),
            Merged {
                text: "a\nb".into(),
                conflicts: 0
            }
        );
    }

    #[test]
    fn only_known_paths_have_a_rule() {
        for known in ["CHANGELOG.md", "docs/rules.md", "docs/lessons.md", "docs/benchmarks.md"] {
            assert!(rule_for(known).is_some(), "{known}");
        }
        assert!(rule_for("docs/other.md").is_none());
    }

    /// The blank line union dropped: a section that starts with a plain line, or a `## ` heading, never glues to the text before it.
    #[test]
    fn a_lessons_section_never_glues_to_the_text_before_it() {
        let rule = rule_for("docs/lessons.md").unwrap();
        for second in ["## B\n- b\n", "Measuring (2026-11-24)\n- m\n"] {
            let m = resolve(&diff3("## A\n- a\n", "", second), rule);
            assert_eq!(m.text, format!("## A\n- a\n\n{second}"), "{second:?}");
        }
    }
}
