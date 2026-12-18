//! C198: an accepted ADR's decision changes only by an amendment or a superseding ADR (ER-6's sentence of decision 761; user decision
//! 762, 2026-12-18). Rule 8 is Paddock's copy of ER-6.
//!
//! Every ADR folder counts: the family's `docs/adr` and each app's `apps/<app>/docs/adr` (decision 762 has no scope limit). For each
//! ADR `<folder>/NNNN-*.md` that the change (merge base to the work tree) modifies, renames or deletes, and whose Status at the merge
//! base starts with "Accepted": when the text of its Decision sections (every heading of level 2 or deeper whose words hold "decision",
//! up to the next heading of the same or a higher level; whitespace runs count as one space, so a re-wrap is no change) differs from the
//! merge base, the same change must record it, else it is one unwaivable error at the ADR. A record is one of:
//! - a file `<folder>/amendments/NNNN-*.md` that the change adds;
//! - Dyno's form, `<folder>/NNNN-amendments.md` beside the ADR, added or changed by the change;
//! - the ADR's Status saying "superseded by MMMM", where `<folder>/MMMM-*.md` exists, MMMM is newer than NNNN, and that ADR is added by
//!   the same change or names NNNN in its own Status.
//!
//! Passes: a new ADR, a proposed, deferred, withdrawn or retired one, and every edit outside the Decision sections: the Status, pointer
//! lines and the Enforcing checks list are updated in place (the Upkeep line of ADRs 0128 to 0132). The README index and the
//! amendments themselves are not ADRs. The unnumbered `NEW-*.md` ADRs are not read (no number to name an amendment by).
//!
//! The check's precondition is checked on the tree: an accepted ADR with no Decision section is an error, because the check could not see
//! its decision (ER-33); that half is also the in-memory positive control. On a real tree the precondition is NOT met whenever the decision
//! half did not run or could not measure (no work tree, no merge base, a diff or base file that cannot be read): never a pass.
//! **Errors (mode `Gate`) from its first run (ER-41).**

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
/// The pathspecs of every ADR folder, for the one `git diff`.
const PATHSPECS: [&str; 2] = ["docs/adr", ":(glob)apps/*/docs/adr/**"];

/// An ADR: (folder, number). `NNNN-amendments.md` is Dyno's amendment file, not an ADR.
static ADR: LazyLock<Regex> = LazyLock::new(|| rx(r"^((?:apps/[^/]+/)?docs/adr)/(\d{4})-[^/]+\.md$"));
static DYNO_AMENDMENTS: LazyLock<Regex> = LazyLock::new(|| rx(r"^((?:apps/[^/]+/)?docs/adr)/(\d{4})-amendments\.md$"));
static AMENDMENT: LazyLock<Regex> = LazyLock::new(|| rx(r"^((?:apps/[^/]+/)?docs/adr)/amendments/(\d{4})-[^/]+\.md$"));
static STATUS: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*(?:-\s*)?\**[Ss]tatus\**\s*:\s*(.*)$"));
static SUPERSEDED_BY: LazyLock<Regex> = LazyLock::new(|| rx(r"(?i)superseded\s+by\s+(?:ADR\s+)?\[?(\d{4})"));
static HEADING: LazyLock<Regex> = LazyLock::new(|| rx(r"^(#{1,6})\s+(.*)$"));

const FIX_CHANGE: &str = "The Decision of an accepted ADR is not edited (ER-6, rule 8). Undo the edit of its Decision text and record the \
change as a dated amendment `<folder>/amendments/NNNN-<what>-<YYYY-MM-DD>.md` (Dyno: `NNNN-amendments.md`) with a pointer line under the \
ADR's Status, or write a newer ADR that names this one and set this one's Status to \"superseded by MMMM\".";
const FIX_NO_DECISION: &str = "Give the accepted ADR a `## Decision` heading over the decision it records, so C198 can see its text.";
const FIX_BASE: &str =
    "Fetch the target branch (`git fetch origin main`, full history), or set PADDOCK_BASE_REF to the ref to compare with.";

/// An ADR's folder and number, from its path.
pub fn adr_key(path: &str) -> Option<(String, String)> {
    if DYNO_AMENDMENTS.is_match(path) {
        return None;
    }
    ADR.captures(path).map(|c| (c[1].to_string(), c[2].to_string()))
}

/// The folder and number an amendment file records: `<folder>/amendments/NNNN-*.md` or Dyno's `<folder>/NNNN-amendments.md`.
pub fn amendment_key(path: &str) -> Option<(String, String)> {
    AMENDMENT
        .captures(path)
        .or_else(|| DYNO_AMENDMENTS.captures(path))
        .map(|c| (c[1].to_string(), c[2].to_string()))
}

/// The text after `Status:` on the first status line, if any.
pub fn status(text: &str) -> Option<&str> {
    text.lines()
        .find_map(|l| STATUS.captures(l).and_then(|c| c.get(1)).map(|m| m.as_str()))
}

/// The whole Status bullet: its first line and the indented lines that continue it (a status often wraps), joined with spaces.
pub fn status_block(text: &str) -> Option<String> {
    let mut lines = text.lines().skip_while(|l| !STATUS.is_match(l));
    let first = STATUS.captures(lines.next()?)?.get(1)?.as_str().to_string();
    let rest = lines.take_while(|l| l.starts_with(' ') || l.starts_with('\t')).map(str::trim);
    Some(std::iter::once(first.as_str()).chain(rest).collect::<Vec<_>>().join(" "))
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

/// The text of every Decision section (a heading of level 2 or deeper whose words hold "decision", to the next heading of the same or a
/// higher level), headings included, with whitespace runs folded to one space. Lines inside code fences are never headings. `None` when
/// there is none.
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
            if open.is_none() && level >= 2 && h[2].to_ascii_lowercase().contains("decision") {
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
    /// The Decision text changed and the change records it.
    Recorded,
    /// The Decision text changed with no record.
    Unrecorded,
}

/// What the tree says about a possible superseding ADR `MMMM` of the same folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Successor {
    /// `<folder>/MMMM-*.md` exists in the tree.
    pub exists: bool,
    /// The change adds it.
    pub added: bool,
    /// Its own Status names this ADR's number.
    pub names_this: bool,
}

/// The pure judgement for ADR `number`: `base` is its text at the merge base (`None`: new), `now` its text in the tree (`None`: deleted),
/// `amended` whether the change adds or changes an amendment of it, `successor(m)` what the tree says about ADR `m` of the same folder.
pub fn judge(number: &str, base: Option<&str>, now: Option<&str>, amended: bool, successor: &dyn Fn(&str) -> Successor) -> Verdict {
    let Some(base) = base else { return Verdict::Unchanged };
    if !status(base).is_some_and(is_accepted) {
        return Verdict::Unchanged;
    }
    if now.and_then(decision_text) == decision_text(base) {
        return Verdict::Unchanged;
    }
    let superseded = now.and_then(status_block).and_then(|s| superseded_by(&s)).is_some_and(|m| {
        let s = successor(&m);
        m.as_str() > number && s.exists && (s.added || s.names_this)
    });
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
                (
                    "apps/dyno/docs/adr/0004-e.md",
                    "# 4. E\n\n- Status: Accepted\n\n## Context\n\nAn app's ADR counts too.\n",
                ),
                (
                    "apps/dyno/docs/adr/0004-amendments.md",
                    "# Amendments to ADR 0004\n\n- Status: Accepted\n",
                ),
            ],
            expect: vec![("apps/dyno/docs/adr/0004-e.md", 1), ("docs/adr/0002-b.md", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let files = ctx.tree_files();
        let mut findings = Vec::new();
        let mut accepted = 0;
        // per-item: one read of each ADR in the tree (a file read, no process).
        for f in files.iter().filter(|f| adr_key(f).is_some()) {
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
        let mut met = true;
        if ctx.is_in_memory() {
            detail.push_str("in-memory control: the tree half only");
        } else if !baseline::is_work_tree(ctx.root()) {
            met = false;
            detail.push_str("not measured: the decision half needs a git work tree");
        } else {
            match self.decisions(ctx) {
                Ok((judged, mut found)) => {
                    probes += judged;
                    detail.push_str(&format!("{judged} changed accepted ADRs judged against the merge base"));
                    findings.append(&mut found);
                }
                Err(why) => {
                    met = false;
                    detail.push_str(&format!("not measured: {why}"));
                    let f = if ctx.in_ci() {
                        Finding::error(ID, RULE, "docs/adr", 1, format!("not measured: {why}"), FIX_BASE)
                            .unwaivable()
                            .with_outcome(Outcome::NotMeasured)
                    } else {
                        Finding::warn(ID, RULE, "docs/adr", 1, format!("not measured here: {why}"), FIX_BASE)
                    };
                    findings.push(f.as_base_note());
                }
            }
        }
        CheckOutput {
            findings,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition { met, detail },
        }
    }
}

impl C198 {
    /// The decision half: the ADRs the change touched, each judged against its text at the merge base. Returns how many accepted ADRs
    /// were judged and the findings, or why it could not look.
    fn decisions(&self, ctx: &Ctx) -> Result<(usize, Vec<Finding>), String> {
        let root = ctx.root();
        let target = ctx.base_ref();
        let base = baseline::merge_base(root, &target).map_err(|(m, w)| format!("no merge base with {target}: {m} {}", w.trim()))?;
        let short = &base[..base.len().min(9)];
        let mut args = vec!["diff"];
        args.extend(crate::git_diff::DIFF_FLAGS);
        args.extend([base.as_str(), "--"]);
        args.extend(PATHSPECS);
        let diff = baseline::git(root, &args).map_err(|(m, w)| format!("{m}: {}", w.trim()))?;
        let changed = crate::git_diff::parse(&diff)?;
        // `ls-tree` takes no pathspec magic, so it lists `docs/adr` and `apps` and keeps the ADR folders' files.
        let at_base_text = baseline::git(root, &["ls-tree", "-r", "--name-only", base.as_str(), "--", "docs/adr", "apps"])
            .map_err(|(m, w)| format!("{m}: {}", w.trim()))?;
        let at_base: BTreeSet<&str> = at_base_text
            .lines()
            .filter(|l| l.starts_with("docs/adr/") || l.contains("/docs/adr/"))
            .collect();
        let tree = ctx.tree_files();
        let touched: BTreeSet<&str> = changed.iter().map(|f| f.path.as_str()).collect();
        // An amendment the change adds, or Dyno's amendment file it adds or changes.
        let amended: BTreeSet<(String, String)> = tree
            .iter()
            .filter(|f| !at_base.contains(f.as_str()) || (DYNO_AMENDMENTS.is_match(f) && touched.contains(f.as_str())))
            .filter_map(|f| amendment_key(f))
            .collect();
        let mut judged = 0;
        let mut findings = Vec::new();
        // per-item: one `git show` per changed ADR at the merge base; a change touches a handful of ADRs, never the whole folder.
        for f in &changed {
            let base_path = f.old_path.as_deref().unwrap_or(&f.path);
            let Some((folder, number)) = adr_key(base_path) else { continue };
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
            let successor = |m: &str| {
                let prefix = format!("{folder}/{m}-");
                let path = tree.iter().find(|p| p.starts_with(&prefix) && adr_key(p).is_some());
                Successor {
                    exists: path.is_some(),
                    added: path.is_some_and(|p| !at_base.contains(p.as_str())),
                    names_this: path
                        .and_then(|p| ctx.read(p))
                        .is_some_and(|t| status_block(&t).is_some_and(|s| s.contains(number.as_str()))),
                }
            };
            let is_amended = amended.contains(&(folder.clone(), number.clone()));
            if judge(
                &number,
                base_text.as_deref(),
                now.as_deref().map(String::as_str),
                is_amended,
                &successor,
            ) == Verdict::Unrecorded
            {
                let at = if f.deleted { base_path } else { f.path.as_str() };
                findings.push(
                    Finding::error(
                        ID,
                        RULE,
                        at,
                        1,
                        format!(
                            "ADR {number} of {folder} was accepted at the merge base {short} and this change edits its Decision text, \
                             with no amendment of it added and no \"superseded by\" a newer ADR that records it"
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
    const NONE: Successor = Successor {
        exists: false,
        added: false,
        names_this: false,
    };

    fn none(_: &str) -> Successor {
        NONE
    }

    fn edited() -> String {
        BASE.replace("permanent exclusion", "exclusion until tree-keyed")
    }

    #[test]
    fn an_edit_of_the_decision_text_of_an_accepted_adr_is_unrecorded_without_an_amendment() {
        assert_eq!(judge("0125", Some(BASE), Some(&edited()), false, &none), Verdict::Unrecorded);
        assert_eq!(
            judge("0125", Some(BASE), None, false, &none),
            Verdict::Unrecorded,
            "a deleted accepted ADR loses its decision"
        );
    }

    #[test]
    fn an_amendment_or_a_newer_superseding_adr_that_is_added_or_names_it_records_the_change() {
        assert_eq!(judge("0125", Some(BASE), Some(&edited()), true, &none), Verdict::Recorded);
        let sup = |m: &str| edited().replace("- Status: **Accepted**", &format!("- Status: Accepted, superseded by {m}"));
        let added = |_: &str| Successor {
            exists: true,
            added: true,
            names_this: false,
        };
        let names = |_: &str| Successor {
            exists: true,
            added: false,
            names_this: true,
        };
        let old_silent = |_: &str| Successor {
            exists: true,
            added: false,
            names_this: false,
        };
        assert_eq!(judge("0125", Some(BASE), Some(&sup("0132")), false, &added), Verdict::Recorded);
        assert_eq!(judge("0125", Some(BASE), Some(&sup("0132")), false, &names), Verdict::Recorded);
        assert_eq!(
            judge("0125", Some(BASE), Some(&sup("0132")), false, &old_silent),
            Verdict::Unrecorded,
            "neither added nor naming it"
        );
        assert_eq!(
            judge("0125", Some(BASE), Some(&sup("0132")), false, &none),
            Verdict::Unrecorded,
            "it must exist"
        );
        assert_eq!(
            judge("0125", Some(BASE), Some(&sup("0125")), false, &added),
            Verdict::Unrecorded,
            "not itself"
        );
        assert_eq!(
            judge("0125", Some(BASE), Some(&sup("0100")), false, &added),
            Verdict::Unrecorded,
            "not an older one"
        );
    }

    #[test]
    fn the_status_pointer_lines_enforcing_checks_a_rewrap_a_new_or_a_proposed_adr_pass() {
        let in_place = BASE.replace("D1 = permanent.", "D1 = permanent; amended 2026-12-18.").replace(
            "- Date:",
            "- Amendment 2026-12-18: see amendments.\n- Enforcing checks: built on main: C198.\n- Date:",
        );
        assert_eq!(judge("0125", Some(BASE), Some(&in_place), false, &none), Verdict::Unchanged);
        let later = BASE.replace("WP-1.", "WP-1, fixed typo.");
        assert_eq!(judge("0125", Some(BASE), Some(&later), false, &none), Verdict::Unchanged);
        let rewrap = BASE.replace("- **D1 = permanent exclusion.**", "- **D1 =\n  permanent   exclusion.**");
        assert_eq!(judge("0125", Some(BASE), Some(&rewrap), false, &none), Verdict::Unchanged);
        assert_eq!(judge("0125", None, Some(&edited()), false, &none), Verdict::Unchanged, "new");
        let proposed = BASE.replace("**Accepted**", "proposed");
        assert_eq!(
            judge(
                "0125",
                Some(&proposed),
                Some(&edited().replace("**Accepted**", "proposed")),
                false,
                &none
            ),
            Verdict::Unchanged
        );
    }

    #[test]
    fn sections_open_at_level_two_or_deeper_and_a_fenced_heading_is_text() {
        let t = "# Decision record title\n\n## Decision\n\nA\n\n### Sub\n\nB\n\n```\n# not a heading\n```\n\n## Next\n\nC\n";
        let d = decision_text(t).unwrap();
        assert!(
            d.contains('B') && d.contains("# not a heading") && !d.contains('C') && !d.contains("record title"),
            "{d}"
        );
        assert_eq!(decision_text("# A decision in the title only\n\nno sections\n"), None);
    }

    #[test]
    fn paths_name_family_and_app_adrs_and_both_amendment_forms() {
        assert_eq!(adr_key("docs/adr/0125-x.md"), Some(("docs/adr".into(), "0125".into())));
        assert_eq!(
            adr_key("apps/dyno/docs/adr/0027-x.md"),
            Some(("apps/dyno/docs/adr".into(), "0027".into()))
        );
        assert_eq!(adr_key("apps/dyno/docs/adr/0027-amendments.md"), None);
        assert_eq!(adr_key("docs/adr/NEW-x.md"), None);
        assert_eq!(
            amendment_key("apps/dyno/docs/adr/0027-amendments.md"),
            Some(("apps/dyno/docs/adr".into(), "0027".into()))
        );
        assert_eq!(
            amendment_key("docs/adr/amendments/0125-y-2026-12-18.md"),
            Some(("docs/adr".into(), "0125".into()))
        );
        assert_eq!(amendment_key("docs/adr/amendments/rule-54-2026-12-16.md"), None);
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
        let wrapped = "- Status: **Accepted** 2026-12-18; it\n  supersedes D1 of ADR 0125.\n- Date: x\n";
        assert_eq!(
            status_block(wrapped).as_deref(),
            Some("**Accepted** 2026-12-18; it supersedes D1 of ADR 0125.")
        );
    }
}
