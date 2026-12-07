//! A report-only check's warnings may not grow on a branch (user decision 302, ER-46, ER-41; rule 83).
//!
//! The warnings a report-only check keeps (after waivers) are compared with the list at the merge base,
//! `conformance/baselines/report-only-warnings.json`, by [`baseline::growth`], the one shrink-only comparison C53, C115 and the allow
//! lists use. A warning the merge base's list lacks is an error that names it and says the way out: fix it, or waive it for a reason where
//! the check allows a waiver (the waiver removes the warning before this comparison, so a waived one is never counted). The warnings the
//! list holds keep warning. A merge base git cannot give (a shallow checkout) is *not measured*, never a pass (ER-33): a warning here, an
//! unwaivable error in CI ([`baseline::unmeasured_finding`]). JavaScript host: `conformance/src/util/baseline.mjs (`reportOnlyGrowth`)`, the same list, the
//! same keys, the same wording.
//!
//! One deliberate exception to "a list absent at the merge base is an empty base" ([`baseline::growth`]): the list itself has to land on
//! the target branch first (a new gate starts report-only, ER-41), so until it is there the run says so in a note and compares nothing. The
//! warnings are read from the run, never from the list in the tree, so deleting or emptying the list on a branch changes nothing.
//!
//! The list only shrinks: `paddock-conformance report-only-baseline` (JavaScript host) writes it from the reports of both hosts and never
//! adds an entry to a list that exists.

use super::baseline::{self, Growth, Unmeasured};
use super::finding::{Finding, Severity};
use super::{Check, Ctx, Mode};
use std::collections::{BTreeSet, HashMap, VecDeque};

/// The list of the warnings that exist today, shared by both hosts.
pub const FILE: &str = "conformance/baselines/report-only-warnings.json";

/// The rule it enforces: lists only shrink (ER-46, `docs/rules.md` rule 83).
pub const RULE: u32 = 83;

const WAY_OUT: &str = "Fix the finding. If it is a reasoned exception, waive it where the check allows one (an entry in paddock.waivers.toml with its reason and expiry, or the check's own allow list or inline waiver): a waived finding is not a warning. The list is never grown by hand.";

/// A warning as the list holds it. Never a line number (it moves): the check, the file and the message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The check's id.
    pub check: String,
    /// The repository path.
    pub file: String,
    /// The warning's message.
    pub message: String,
}

impl Entry {
    /// The entry of a finding.
    pub fn of(f: &Finding) -> Entry {
        Entry {
            check: f.check.clone(),
            file: f.file.clone(),
            message: f.message.clone(),
        }
    }

    /// The exact key: all three fields.
    pub fn exact(&self) -> String {
        format!("{}\0{}\0{}", self.check, self.file, self.message)
    }

    /// The loose key: the check and the file, so a warning whose message text moved with its line (a message that quotes a line number)
    /// pairs with a base entry that nothing matches any more and is not new. The count never grows through this (a base entry pairs once).
    pub fn loose(&self) -> String {
        format!("{}\0{}", self.check, self.file)
    }
}

/// The entries of the list's text, `None` when it is not the list (not JSON, no `warnings` array, a malformed entry).
pub fn parse(text: &str) -> Option<Vec<Entry>> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    v.get("warnings")?
        .as_array()?
        .iter()
        .map(|e| {
            let s = |k: &str| e.get(k).and_then(|x| x.as_str()).map(str::to_string);
            Some(Entry {
                check: s("check")?,
                file: s("file")?,
                message: s("message")?,
            })
        })
        .collect()
}

/// Whether the finding is one this rule counts: a plain warning of its check, not a note about a base (those are about the checkout or
/// the list, and are measured against the base already).
fn counted(f: &Finding) -> bool {
    f.severity == Severity::Warn && f.base.is_none() && !f.unwaivable
}

/// What the warnings of the report-only checks among `ran` say about the merge base: the findings to add to the run (none when nothing
/// grew). `kept` is the run's findings after waivers.
pub fn judge(ctx: &Ctx, ran: &[&dyn Check], kept: &[Finding]) -> Vec<Finding> {
    if ctx.is_in_memory() || !baseline::is_work_tree(ctx.root()) {
        return Vec::new();
    }
    // The list holds repository-root paths: a run rooted in a sub-folder (an app's own run) has other paths and nothing to compare.
    if baseline::git(ctx.root(), &["rev-parse", "--show-prefix"]).is_ok_and(|p| !p.trim().is_empty()) {
        return Vec::new();
    }
    let ids: BTreeSet<&str> = ran.iter().filter(|c| c.mode() == Mode::ReportOnly).map(|c| c.id()).collect();
    let warnings: Vec<&Finding> = kept.iter().filter(|f| ids.contains(f.check.as_str()) && counted(f)).collect();
    if warnings.is_empty() {
        return Vec::new();
    }
    let note = |why: &Unmeasured| baseline::unmeasured_finding(ctx.in_ci(), "RO", RULE, FILE, "the report-only warnings list", why);
    let base = match baseline::merge_base(ctx.root(), &ctx.base_ref()) {
        Ok(b) => b,
        Err((msg, _)) => {
            let first: String = msg.split('\n').next().unwrap_or("").chars().take(120).collect();
            return vec![note(&Unmeasured::NoBase(format!("no merge base ({first})")))];
        }
    };
    match baseline::git(ctx.root(), &["show", &format!("{base}:{FILE}")]) {
        Ok(_) => {}
        Err((_, stderr))
            if ["does not exist", "exists on disk, but not in", "not in"]
                .iter()
                .any(|p| stderr.contains(p)) =>
        {
            return vec![
                Finding::warn(
                    "RO",
                    RULE,
                    FILE,
                    1,
                    format!(
                        "the report-only warnings are not compared: {FILE} is not on the target branch yet, so the growth of {} warning(s) cannot be measured here; it is measured once the list has landed",
                        warnings.len()
                    ),
                    "Nothing to fix here: land the list first (a new gate starts report-only, ER-41).",
                )
                .as_base_note(),
            ];
        }
        Err(_) => {
            return vec![note(&Unmeasured::BaselineUnreadable(format!(
                "the list at {} cannot be read",
                &base[..base.len().min(9)]
            )))];
        }
    }
    let current: Vec<Entry> = warnings.iter().map(|f| Entry::of(f)).collect();
    let entries_of = |text: &str| parse(text);
    let (exact, loose) = (|e: &Entry| e.exact(), |e: &Entry| e.loose());
    match baseline::growth(ctx.root(), &ctx.base_ref(), FILE, &current, &entries_of, &exact, Some(&loose)) {
        Growth::Unmeasured(why) => vec![note(&why)],
        Growth::Added { added: 0, .. } => Vec::new(),
        Growth::Added { base, fresh, .. } => {
            let mut by_key: HashMap<String, VecDeque<&Finding>> = HashMap::new();
            for (f, e) in warnings.iter().zip(&current) {
                by_key.entry(e.exact()).or_default().push_back(f);
            }
            fresh
                .iter()
                .filter_map(|k| by_key.get_mut(k).and_then(VecDeque::pop_front))
                .map(|f| {
                    Finding::error(
                        &f.check,
                        RULE,
                        &f.file,
                        f.line,
                        format!(
                            "new report-only warning of {}, not among the warnings of {FILE} at the merge base {}: {} ({}:{}); a report-only check's warnings may not grow",
                            f.check,
                            &base[..base.len().min(9)],
                            f.message,
                            f.file,
                            f.line
                        ),
                        WAY_OUT,
                    )
                    .unwaivable()
                    .as_base_growth()
                })
                .collect()
        }
    }
}
