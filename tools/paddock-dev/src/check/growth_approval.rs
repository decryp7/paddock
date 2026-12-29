//! The user's approval of growth of a shrink-only list (ER-46), read by every list's growth check: a thin adapter over
//! [`paddock_approvals`] (the one reader, verdict and stage policy; ER-22). C155 first carried it, then C53, C139 and the allow lists
//! each had only a warning or an unlandable error.
//!
//! The approval is one `[[register_growth]]` record in docs/gates.toml (the register of gates), made by the user and never by an agent;
//! it names the `count` and the SHA-256 digest of exactly the added keys ([`paddock_approvals::growth_line`]). The added keys come
//! from [`super::baseline::Growth::Added`]'s `fresh`; a broken register approves nothing. What a missing approval counts as depends on
//! the run's [`Stage`]: a warning at a push, an error at a landing ([`paddock_approvals::severity`]).

use super::Ctx;
use super::base_register::BASE_FIX;
use super::finding::{Finding, Severity as FindingSeverity};
use super::undone::{self, Back, List};
use crate::log_text::or_warn;
use paddock_approvals::{Severity, Verdict, judge_growth, parse_gates, severity};
use paddock_ci_config::settings::{PADDOCK_APPROVAL_STAGE, PADDOCK_APPROVAL_STAGE_FROM_REF};

/// The register of the user's approvals of growth: docs/gates.toml.
pub const REGISTER: &str = "docs/gates.toml";

/// What a growth check does with its finding.
#[derive(Debug, PartialEq, Eq)]
pub enum Standing {
    /// The user approved exactly these additions: no finding.
    Approved,
    /// The finding stands. `detail` (empty, or a parenthesis starting with a space) goes on its message, `ask` (a sentence) on its fix,
    /// `severity` says whether it is a warning or an error at this run's stage.
    Stands {
        /// Why a present entry does not match, or empty when there is none.
        detail: String,
        /// The exact line the user adds.
        ask: String,
        /// How it counts at the stage of the run.
        severity: Severity,
    },
}

/// Whether an entry that a revert brings back needs no approval (ER-41). Each list says it; there is no default.
pub enum Reverts<'a> {
    /// It needs none when it comes back by undoing commits of main exactly ([`undone`]); this is the list.
    Count(&'a List<'a>),
    /// It needs the user's approval like any other: a list of known security holes, secrets or rights.
    NeedTheUser,
}

/// What a finding says where an undo is no exception.
pub const UNDO_NEEDS_THE_USER: &str = "This holds for the undo of a landing too: it never brings back an approval, a right or a known hole \
by itself (ER-41). Leave the entry out in a commit of its own, or ask the user, who decides again.";

/// Whether the user approved exactly `fresh`, for a list that a test judges and no check; `Err` says what the user would record.
pub fn approved_for_a_test(root: &std::path::Path, list: &str, fresh: &[String]) -> Result<(), String> {
    let line = paddock_approvals::growth_line(list, fresh);
    let ask = format!("Growth needs the user, the undo of a landing too: the user records it in {REGISTER}: {line} (ER-46).");
    let text = std::fs::read_to_string(root.join(REGISTER)).map_err(|e| format!("{REGISTER} can't be read ({e}). {ask}"))?;
    let gates = parse_gates(&text).map_err(|e| format!("{REGISTER} can't be used ({e:?}). {ask}"))?;
    match judge_growth(&gates.growth, list, fresh) {
        Verdict::Approved => Ok(()),
        _ => Err(ask),
    }
}

/// The growth records of the register of this run's tree; a register that cannot be read approves nothing.
fn records(ctx: &Ctx) -> Vec<paddock_approvals::GrowthRecord> {
    let Some(text) = ctx.read(REGISTER) else {
        return Vec::new();
    };
    let gates = parse_gates(&text).map_err(|why| format!("{why:?}"));
    or_warn(gates, &format!("{REGISTER} can't be used, so it approves nothing")).map_or(Vec::new(), |g| g.growth)
}

/// The bytes of `path` at the plain merge base of HEAD and the run's target ([`crate::base_ref::plain_merge_base`]): on main, HEAD itself.
/// `None` for a tree in memory, a folder that is no work tree, or a file the base lacks.
///
/// # Errors
/// Git can't give the base or the file.
pub fn register_at_merge_base(ctx: &Ctx, path: &str) -> Result<Option<Vec<u8>>, String> {
    if ctx.is_in_memory() || !super::baseline::is_work_tree(ctx.root()) {
        return Ok(None);
    }
    let base = crate::base_ref::plain_merge_base(ctx.root(), &ctx.base_ref()).map_err(|e| format!("{}: {}", e.command, e.why))?;
    crate::git::Git::new(ctx.root()).file_at(&base, path)
}

/// Why it is not known which records are used up, and the step that helps.
struct NotKnown {
    why: String,
    next: String,
}

impl NotKnown {
    /// Git can't give what stands at the base.
    fn unread(why: String) -> NotKnown {
        let next = crate::base_ref::NOT_READ.to_string();
        NotKnown { why, next }
    }

    /// It is there, in a form that the reader doesn't know: no fetch helps, and no new record either.
    fn form(why: String) -> NotKnown {
        let next = format!("{BASE_FIX} Land that first, without a growth record; the growth and its record come after it.");
        NotKnown { why, next }
    }
}

/// What `check`'s growth finding does given the additions (`fresh` of the growth, their exact keys) and the register of this run's tree.
pub fn standing(ctx: &Ctx, check: &str, added: &[String], reverts: &Reverts<'_>) -> Standing {
    // Not known which of them are used up: none counts.
    let (own, not_known) = match own_records(ctx) {
        Ok(own) => (own, None),
        Err(not_known) => (Vec::new(), Some(not_known)),
    };
    // The step that helps stands in place of "the user records it": the record may be there already.
    let told = |detail: String, ask: String| match &not_known {
        None => (detail, ask),
        Some(NotKnown { why, next }) => (
            format!("{detail} (not measured: which records of {REGISTER} are used up, so none counts: {why})"),
            next.clone(),
        ),
    };
    let standing = judged(check, added, &own, ctx.stage());
    let list = match (standing, reverts) {
        (Standing::Stands { detail, ask, severity }, Reverts::NeedTheUser) => {
            let (detail, ask) = told(detail, ask);
            return Standing::Stands {
                detail,
                ask: format!("{ask} {UNDO_NEEDS_THE_USER}"),
                severity,
            };
        }
        (Standing::Stands { .. }, Reverts::Count(list)) => list,
        (approved, _) => return approved,
    };
    let back = undone::comes_back(ctx, list, added);
    if !back.keys.is_empty() {
        crate::log_text::eline(&said(check, &back));
    }
    let left: Vec<String> = added.iter().filter(|k| !back.keys.contains(*k)).cloned().collect();
    if left.is_empty() {
        return Standing::Approved;
    }
    match judged(check, &left, &own, ctx.stage()) {
        Standing::Stands { detail, ask, severity } => {
            let (detail, ask) = told(detail, ask);
            Standing::Stands {
                detail: format!("{detail}{}", why_not(&back, added.len() - left.len())),
                ask: format!("{ask} {}", undone::HOW_TO_UNDO),
                severity,
            }
        }
        Standing::Approved => Standing::Approved,
    }
}

/// The line that says which entries came back, and what is left to the landing.
fn said(check: &str, back: &Back) -> String {
    let commits: Vec<&str> = back.undone.iter().map(|c| crate::git::short(c)).collect();
    let left = if back.left_to_the_landing {
        " This machine has no list of what stood on main; the landing judges that."
    } else {
        ""
    };
    format!(
        "::notice::{check}: {} added entr{} came back by undoing {} exactly, so no approval is needed for {}.{left}",
        back.keys.len(),
        if back.keys.len() == 1 { "y" } else { "ies" },
        commits.join(", "),
        if back.keys.len() == 1 { "it" } else { "them" },
    )
}

/// Why the entries that are left didn't come back by a revert.
fn why_not(back: &Back, came_back: usize) -> String {
    let some = if came_back > 0 {
        format!("{came_back} came back by an exact undo; ")
    } else {
        String::new()
    };
    let why: Vec<&str> = back.why_not.iter().map(String::as_str).collect();
    format!(" ({some}not taken as a revert: {})", why.join("; "))
}

/// The commit that this tree is compared with, and the growth records of its register: those are used up. `None` for a tree in memory and a
/// folder that is no work tree.
///
/// # Errors
/// It is not known which records are used up.
fn used_up_at_base(ctx: &Ctx) -> Result<Option<(String, Vec<paddock_approvals::GrowthRecord>)>, NotKnown> {
    if ctx.is_in_memory() || !super::baseline::is_work_tree(ctx.root()) {
        return Ok(None);
    }
    let base = crate::base_ref::plain_merge_base(ctx.root(), &ctx.base_ref())
        .map_err(|e| NotKnown::unread(format!("{}: {}", e.command, e.why)))?;
    let growth = match super::base_register::register_to_compare(ctx.root(), &base).map_err(NotKnown::unread)? {
        Some(text) => {
            parse_gates(&text)
                .map_err(|e| NotKnown::form(format!("{REGISTER} at {}: {e}", crate::git::short(&base))))?
                .growth
        }
        None => Vec::new(),
    };
    Ok(Some((base, growth)))
}

/// The growth records of this tree that still count. On a branch (HEAD is not its own merge base) a record that the base already carries is
/// spent: it approved growth that landed, and the same digest (a count going 2 to 3 on the same key) must not approve a repeat. On main the
/// record landed with its growth, so all of them count there.
fn own_records(ctx: &Ctx) -> Result<Vec<paddock_approvals::GrowthRecord>, NotKnown> {
    let all = records(ctx);
    if all.is_empty() {
        return Ok(all);
    }
    let Some((base, used)) = used_up_at_base(ctx)? else {
        return Ok(all);
    };
    let head = super::baseline::git(ctx.root(), &["rev-parse", "HEAD"])
        .map_err(|(asked, why)| NotKnown::unread(format!("{asked}: {}", why.trim())))?;
    Ok(if head.trim() == base {
        all
    } else {
        paddock_approvals::not_used_up(&used, &all)
    })
}

/// [`standing`] over `records` at `stage`.
fn judged(check: &str, added: &[String], records: &[paddock_approvals::GrowthRecord], stage: paddock_approvals::Stage) -> Standing {
    let verdict = judge_growth(records, check, added);
    // The additions are the branch's by construction: the growth is measured against the target branch.
    let Some(severity) = severity(stage, &verdict, true) else {
        return Standing::Approved;
    };
    match verdict {
        Verdict::Missing { line_to_add } => Standing::Stands {
            detail: String::new(),
            ask: format!("The user records it in {REGISTER}: {line_to_add} (ER-46)."),
            severity,
        },
        Verdict::Mismatch { why } => Standing::Stands {
            detail: format!(" ({REGISTER} has a [[register_growth]] entry for {check} that does not match: {why})"),
            ask: format!(
                "The user records it in {REGISTER}: {} (ER-46).",
                paddock_approvals::growth_line(check, added)
            ),
            severity,
        },
        Verdict::Stale { why } => Standing::Stands {
            detail: format!(" ({why})"),
            ask: format!("Remove the [[register_growth]] entry for {check} from {REGISTER}."),
            severity,
        },
        Verdict::Approved => Standing::Approved,
    }
}

/// The finding for a `[[register_growth]]` entry of `check` that approves additions the target branch already has (the check adds
/// nothing now): a warning on a branch, an error at landing, which `./dev land` clears. `None` when there is no such entry.
pub fn stale_finding(ctx: &Ctx, check: &str, rule: u32) -> Option<Finding> {
    // A record the merge base's register already carries is spent: its growth is in the base this tree inherits, so it is not stale for
    // the tree (on main, the base is HEAD itself). Only a record the branch adds, with no growth behind it, is (decision 811).
    let all = records(ctx);
    let judged_with = |used: &[_]| judged(check, &[], &paddock_approvals::not_used_up(used, &all), ctx.stage());
    let (standing, not_known) = match used_up_at_base(ctx) {
        Ok(base) => (judged_with(&base.map(|(_, used)| used).unwrap_or_default()), None),
        Err(why) => (judged_with(&[]), Some(why)),
    };
    let Standing::Stands { detail, ask, severity } = standing else {
        return None;
    };
    if let Some(NotKnown { why, next }) = not_known {
        let message = format!("not measured: whether the growth approval for {check} is used up: {why}");
        let finding = Finding::error(check, rule, REGISTER, 1, message, next).with_outcome(super::outcome::Outcome::NotMeasured);
        return Some(at_severity(finding, severity));
    }
    Some(at_severity(
        Finding::error(check, rule, REGISTER, 1, format!("stale growth approval{detail}"), ask),
        severity,
    ))
}

/// `finding` as a warning when the stage makes it one, else unchanged.
pub fn at_severity(mut finding: Finding, severity: Severity) -> Finding {
    if severity == Severity::Warning {
        finding.severity = FindingSeverity::Warn;
    }
    finding
}

/// The variable through which a caller says where the run is ([`paddock_approvals::Stage`]): the push gate sets it
/// for its rows; a caller that sets nothing (CI) gets the stage of its ref ([`STAGE_FROM_REF_ENV`]), else the strictest, landing.
pub const STAGE_ENV: &str = PADDOCK_APPROVAL_STAGE.name;

/// The variable through which CI says the ref it runs on (ci.yml declares `${{ github.ref }}` once); the ref-to-stage mapping is
/// [`paddock_approvals::Stage::from_ref`], the one definition.
pub const STAGE_FROM_REF_ENV: &str = PADDOCK_APPROVAL_STAGE_FROM_REF.name;

/// The stage of this run from the environment `get` reads: an explicit [`STAGE_ENV`] wins (a name that is no stage is an error to
/// report, never a default), else the stage of the [`STAGE_FROM_REF_ENV`] ref, else landing.
pub fn stage_from_env(get: &dyn Fn(&str) -> Option<String>) -> Result<paddock_approvals::Stage, String> {
    let explicit = get(STAGE_ENV).filter(|n| !n.trim().is_empty());
    if explicit.is_none()
        && let Some(r) = get(STAGE_FROM_REF_ENV)
    {
        return Ok(paddock_approvals::Stage::from_ref(&r));
    }
    paddock_approvals::Stage::or_strictest(explicit.as_deref()).map_err(|e| format!("{STAGE_ENV}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::config::Config;
    use crate::check::tree::Tree;

    /// Nothing is approved then, and whoever wrote a record learns why it does not count.
    #[test]
    fn a_register_of_another_form_approves_nothing_and_says_so() {
        let tree = Tree::in_memory(&[(REGISTER, "[[register_growth]")]);
        let config = Config::bare("t");
        let ctx = Ctx::new(&tree, tree.files(), None, &config, None, String::new());
        let (none, said) = crate::log_text::heard(|| records(&ctx));
        assert!(none.is_empty() && said.contains("so it approves nothing"), "{said}");
    }
}
