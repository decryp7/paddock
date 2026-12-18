//! C198: an accepted ADR's decision changes only by an amendment or a superseding ADR (ER-6's sentence of decision 761; user decision
//! 762, 2026-12-18). Rule 8 is Paddock's copy of ER-6.
//!
//! For each family ADR `docs/adr/NNNN-*.md` that the change (merge base to the work tree) modifies, renames or deletes, and whose Status
//! at the merge base starts with "Accepted": when the text of its Decision sections (every heading whose words hold "decision", up to the
//! next heading of the same or a higher level; whitespace runs count as one space, so a re-wrap is no change) differs from the merge base,
//! the change must also add a file `docs/adr/amendments/NNNN-*.md`, or set the ADR's Status to "superseded by MMMM" with
//! `docs/adr/MMMM-*.md` present in the tree. Otherwise it is one unwaivable error at the ADR.
//!
//! Passes: a new ADR (absent at the merge base), a proposed, deferred, withdrawn or retired one, a change outside the Decision sections
//! (the Status line, Related, a typo elsewhere), the README index and the amendments themselves. Not read: an app's own ADRs
//! (`apps/<app>/docs/adr`, numbered per app) and the unnumbered `NEW-*.md` ADRs (no number to name an amendment by).
//!
//! The same run checks its own precondition on the tree: an accepted ADR `docs/adr/NNNN-*.md` with no Decision section is an error,
//! because the check could not see its decision (ER-33). That half reads only the tree, so it is the positive control. An amendment
//! under a number with no ADR is not judged (main has five: four for the withdrawn ADR 0087, one named by date).
//!
//! A merge base that cannot be found, or a diff or file at the base that cannot be read, is not measured: an error in CI (ADR 0089),
//! a warning elsewhere, never a pass (ER-33). **Errors (mode `Gate`) from its first run (ER-41).**

use super::baseline;
use super::finding::Finding;
use super::jsre::rx;
use super::outcome::Outcome;
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx};
use regex::Regex;
use std::collections::BTreeSet;
use std::sync::LazyLock;

const ID: &str = "C198";
const RULE: u32 = 8;
const ADR_DIR: &str = "docs/adr";
const AMENDMENTS: &str = "docs/adr/amendments/";

static ADR: LazyLock<Regex> = LazyLock::new(|| rx(r"^docs/adr/(\d{4})-[^/]+\.md$"));
static AMENDMENT: LazyLock<Regex> = LazyLock::new(|| rx(r"^docs/adr/amendments/(\d{4})-[^/]+\.md$"));
static STATUS: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*(?:-\s*)?\**[Ss]tatus\**\s*:\s*(.*)$"));
static SUPERSEDED_BY: LazyLock<Regex> = LazyLock::new(|| rx(r"(?i)superseded\s+by\s+(?:ADR\s+)?\[?(\d{4})"));
static HEADING: LazyLock<Regex> = LazyLock::new(|| rx(r"^(#{1,6})\s+(.*)$"));

const FIX_CHANGE: &str = "An accepted ADR is not edited (ER-6, rule 8). Undo the edit of its Decision text and record the change as a dated \
amendment `docs/adr/amendments/NNNN-<what>-<YYYY-MM-DD>.md` with a pointer line under the ADR's Status, or write a new ADR and set this \
one's Status to \"superseded by MMMM\".";
const FIX_NO_DECISION: &str = "Give the accepted ADR a `## Decision` heading over the decision it records, so C198 can see its text.";
const FIX_BASE: &str =
    "Fetch the target branch (`git fetch origin main`, full history), or set PADDOCK_BASE_REF to the ref to compare with.";

/// The text after `Status:` on the first status line, if any.
pub fn status(text: &str) -> Option<&str> {
    text.lines()
        .find_map(|l| STATUS.captures(l).and_then(|c| c.get(1)).map(|m| m.as_str()))
}

/// Whether a status says the ADR is accepted (its first word, bold or not, is "Accepted").
pub fn is_accepted(status: &str) -> bool {
    status
        .trim_start_matches(|c: char| c == '*' || c.is_whitespace())
        .to_ascii_lowercase()
        .starts_with("accepted")
}

/// The ADR number a status says supersedes this one, if any.
pub fn superseded_by(status: &str) -> Option<String> {
    SUPERSEDED_BY.captures(status).map(|c| c[1].to_string())
}

/// The text of every Decision section (a heading whose words hold "decision", to the next heading of the same or a higher level),
/// headings included, with whitespace runs folded to one space. Lines inside code fences are never headings. `None` when there is none.
pub fn decision_text(text: &str) -> Option<String> {
    let mut out: Vec<&str> = Vec::new();
    let mut open: Option<usize> = None;
    let mut fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fence = !fence;
        }
        let heading = if fence { None } else { HEADING.captures(line) };
        if let Some(h) = heading {
            let level = h[1].len();
            if open.is_some_and(|o| level <= o) {
                open = None;
            }
            if open.is_none() && h[2].to_ascii_lowercase().contains("decision") {
                open = Some(level);
            }
        }
        if open.is_some() {
            out.push(line);
        }
    }
    if out.is_empty() {
        return None;
    }
    Some(out.join(" ").split_whitespace().collect::<Vec<_>>().join(" "))
}

/// What the change did to one accepted ADR's decision.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The Decision text is the same (or the ADR was not accepted at the base, or is new).
    Unchanged,
    /// The Decision text changed and an added amendment or a present superseding ADR records it.
    Recorded,
    /// The Decision text changed with no record.
    Unrecorded,
}

/// The pure judgement for one ADR: `base` is its text at the merge base (`None`: new), `now` its text in the tree (`None`: deleted),
/// `amended` whether the change adds an amendment under its number, `exists(n)` whether `docs/adr/n-*.md` is in the tree.
pub fn judge(base: Option<&str>, now: Option<&str>, amended: bool, exists: &dyn Fn(&str) -> bool) -> Verdict {
    let Some(base) = base else { return Verdict::Unchanged };
    if !status(base).is_some_and(is_accepted) {
        return Verdict::Unchanged;
    }
    if now.and_then(decision_text) == decision_text(base) {
        return Verdict::Unchanged;
    }
    let superseded = now.and_then(status).and_then(superseded_by).is_some_and(|n| exists(&n));
    if amended || superseded {
        Verdict::Recorded
    } else {
        Verdict::Unrecorded
    }
}

/// The check.
pub struct C198;

impl Check for C198 {
    fn id(&self) -> &'static str {
        ID
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "an accepted ADR's decision changes only by an amendment or a superseding ADR"
    }

    fn origin(&self) -> super::Origin {
        super::Origin::BornInRust
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn mode(&self) -> super::Mode {
        super::Mode::Gate
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                ("docs/adr/0001-a.md", "# 0001. A\n\n- Status: Accepted\n\n## Decision\n\nOne.\n"),
                (
                    "docs/adr/0002-b.md",
                    "# 0002. B\n\n- Status: **Accepted** 2026-12-18\n\n## Context\n\nNo decision heading.\n",
                ),
                (
                    "docs/adr/0003-c.md",
                    "# 0003. C\n\n- Status: proposed\n\n## Context\n\nNot accepted.\n",
                ),
                ("docs/adr/NEW-d.md", "# NEW. D\n\n- Status: Accepted\n\nUnnumbered: not read.\n"),
            ],
            expect: vec![("docs/adr/0002-b.md", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let files = ctx.tree_files();
        let numbers: BTreeSet<String> = files.iter().filter_map(|f| ADR.captures(f).map(|c| c[1].to_string())).collect();
        let mut findings = Vec::new();
        let mut accepted = 0;
        // per-item: one read of each numbered ADR in the tree (a file read, no process).
        for f in files.iter().filter(|f| ADR.is_match(f)) {
            let Some(text) = ctx.read(f) else { continue };
            if !status(&text).is_some_and(is_accepted) {
                continue;
            }
            accepted += 1;
            if decision_text(&text).is_none() {
                findings.push(
                    Finding::error(
                        ID,
                        RULE,
                        f,
                        1,
                        "an accepted ADR with no Decision section: C198 cannot see its decision",
                        FIX_NO_DECISION,
                    )
                    .unwaivable(),
                );
            }
        }
        let mut probes = accepted;
        let mut detail = format!("{accepted} accepted ADRs read; ");
        if ctx.is_in_memory() || !baseline::is_work_tree(ctx.root()) {
            detail.push_str("the decision half needs a git work tree and did not run");
        } else {
            match self.decisions(ctx, &numbers) {
                Ok((judged, mut found)) => {
                    probes += judged;
                    detail.push_str(&format!("{judged} changed accepted ADRs judged against the merge base"));
                    findings.append(&mut found);
                }
                Err(why) => {
                    detail.push_str(&format!("not measured: {why}"));
                    let f = if ctx.in_ci() {
                        Finding::error(ID, RULE, ADR_DIR, 1, format!("not measured: {why}"), FIX_BASE)
                            .unwaivable()
                            .with_outcome(Outcome::NotMeasured)
                    } else {
                        Finding::warn(ID, RULE, ADR_DIR, 1, format!("not measured here: {why}"), FIX_BASE)
                    };
                    findings.push(f.as_base_note());
                }
            }
        }
        CheckOutput {
            findings,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition { met: true, detail },
        }
    }
}

impl C198 {
    /// The decision half: the ADRs the change touched, each judged against its text at the merge base. Returns how many accepted ADRs
    /// were judged and the findings, or why it could not look.
    fn decisions(&self, ctx: &Ctx, numbers: &BTreeSet<String>) -> Result<(usize, Vec<Finding>), String> {
        let root = ctx.root();
        let target = ctx.base_ref();
        let base = baseline::merge_base(root, &target).map_err(|(m, w)| format!("no merge base with {target}: {m} {}", w.trim()))?;
        let short = &base[..base.len().min(9)];
        let mut args = vec!["diff"];
        args.extend(crate::git_diff::DIFF_FLAGS);
        args.extend([base.as_str(), "--", ADR_DIR]);
        let diff = baseline::git(root, &args).map_err(|(m, w)| format!("{m}: {}", w.trim()))?;
        let changed = crate::git_diff::parse(&diff)?;
        let at_base = baseline::git(root, &["ls-tree", "-r", "--name-only", &base, "--", AMENDMENTS])
            .map_err(|(m, w)| format!("{m}: {}", w.trim()))?;
        let old_amendments: BTreeSet<&str> = at_base.lines().collect();
        let added: BTreeSet<String> = ctx
            .tree_files()
            .iter()
            .filter(|f| !old_amendments.contains(f.as_str()))
            .filter_map(|f| AMENDMENT.captures(f).map(|c| c[1].to_string()))
            .collect();
        let exists = |n: &str| numbers.contains(n);
        let mut judged = 0;
        let mut findings = Vec::new();
        // per-item: one `git show` per changed ADR at the merge base; a change touches a handful of ADRs, never the whole folder.
        for f in &changed {
            let base_path = f.old_path.as_deref().unwrap_or(&f.path);
            let Some(number) = ADR.captures(base_path).map(|c| c[1].to_string()) else {
                continue;
            };
            let base_text = match baseline::git(root, &["show", &format!("{base}:{base_path}")]) {
                Ok(t) => Some(t),
                Err((_, e)) if e.contains("does not exist") || e.contains("exists on disk, but not in") => None,
                Err((m, e)) => return Err(format!("{base_path} at {short} cannot be read: {m}: {}", e.trim())),
            };
            if !base_text.as_deref().and_then(status).is_some_and(is_accepted) {
                continue;
            }
            judged += 1;
            let now = if f.deleted { None } else { ctx.read(&f.path) };
            let amended = added.contains(&number);
            if judge(base_text.as_deref(), now.as_deref().map(String::as_str), amended, &exists) == Verdict::Unrecorded {
                let at = if f.deleted { base_path } else { f.path.as_str() };
                findings.push(
                    Finding::error(
                        ID,
                        RULE,
                        at,
                        1,
                        format!(
                            "ADR {number} was accepted at the merge base {short} and this change edits its Decision text, with no amendment \
                             `docs/adr/amendments/{number}-*.md` added and no \"superseded by\" an existing ADR"
                        ),
                        FIX_CHANGE,
                    )
                    .unwaivable()
                    .as_base_growth(),
                );
            }
        }
        Ok((judged, findings))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "# 0125. X\n\n- Status: **Accepted** 2026-11-27: D1 = permanent.\n- Date: 2026-11-27\n\n## Decision\n\n- **D1 = permanent exclusion.**\n\n## Work packages\n\nWP-1.\n";

    fn none(_: &str) -> bool {
        false
    }

    #[test]
    fn an_edit_of_the_decision_text_of_an_accepted_adr_is_unrecorded_without_an_amendment() {
        let now = BASE.replace("permanent exclusion", "exclusion until tree-keyed");
        assert_eq!(judge(Some(BASE), Some(&now), false, &none), Verdict::Unrecorded);
        assert_eq!(
            judge(Some(BASE), None, false, &none),
            Verdict::Unrecorded,
            "a deleted accepted ADR loses its decision"
        );
    }

    #[test]
    fn an_added_amendment_or_an_existing_superseding_adr_records_the_change() {
        let now = BASE.replace("permanent exclusion", "exclusion until tree-keyed");
        assert_eq!(judge(Some(BASE), Some(&now), true, &none), Verdict::Recorded);
        let sup = now.replace("- Status: **Accepted**", "- Status: Accepted, superseded by 0132");
        assert_eq!(judge(Some(BASE), Some(&sup), false, &|n| n == "0132"), Verdict::Recorded);
        assert_eq!(
            judge(Some(BASE), Some(&sup), false, &none),
            Verdict::Unrecorded,
            "the superseding ADR must exist"
        );
    }

    #[test]
    fn edits_outside_the_decision_a_rewrap_a_new_or_a_proposed_adr_pass() {
        let pointer = BASE.replace("- Date:", "- Amendment 2026-12-18: see amendments.\n- Date:");
        assert_eq!(judge(Some(BASE), Some(&pointer), false, &none), Verdict::Unchanged);
        let later = BASE.replace("WP-1.", "WP-1, fixed typo.");
        assert_eq!(judge(Some(BASE), Some(&later), false, &none), Verdict::Unchanged);
        let rewrap = BASE.replace("- **D1 = permanent exclusion.**", "- **D1 =\n  permanent   exclusion.**");
        assert_eq!(judge(Some(BASE), Some(&rewrap), false, &none), Verdict::Unchanged);
        let edited = BASE.replace("permanent exclusion", "other");
        assert_eq!(judge(None, Some(&edited), false, &none), Verdict::Unchanged, "new");
        let proposed = BASE.replace("**Accepted**", "proposed");
        assert_eq!(
            judge(Some(&proposed), Some(&edited.replace("**Accepted**", "proposed")), false, &none),
            Verdict::Unchanged
        );
    }

    #[test]
    fn a_heading_inside_a_code_fence_is_not_a_section_and_a_lower_heading_stays_inside() {
        let t = "## Decision\n\nA\n\n### Sub\n\nB\n\n```\n# not a heading\n```\n\n## Next\n\nC\n";
        let d = decision_text(t).unwrap();
        assert!(d.contains('B') && d.contains("# not a heading") && !d.contains('C'), "{d}");
        assert_eq!(decision_text("# Title\n\nno sections\n"), None);
    }

    #[test]
    fn statuses_read_as_the_repository_writes_them() {
        for s in [
            "Accepted 2026-11-10",
            "**Accepted** (user)",
            "**Accepted 2026-12-04 (user)**",
            "accepted; built",
        ] {
            assert!(is_accepted(s), "{s}");
        }
        for s in ["proposed (2026-10-23)", "**Proposed**", "Deferred", "withdrawn", "**retired"] {
            assert!(!is_accepted(s), "{s}");
        }
        assert_eq!(status("# T\n\n- Status: **Accepted** x\n"), Some("**Accepted** x"));
        assert_eq!(
            superseded_by("Accepted; superseded by ADR [0140](0140-x.md)"),
            Some("0140".to_string())
        );
    }
}
