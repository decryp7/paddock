//! C195: the family's approved npm audit exceptions (`scripts/npm-audit-allow.json`) only shrink (ER-46, rule 83). `dev audit npm` honours
//! the list; this check is the half that keeps it from growing without the user: each entry (its id and approval day, so a re-approval
//! counts as growth) is compared with the file at the merge base through `baseline::growth`, the one comparison C53, C115 and C139 use, and an
//! entry the merge base lacks is one unwaivable finding at the file (a stale or missing user approval is judged by `growth_approval`).
//!
//! It is the growth test of `scripts/npm-audit.test.mjs`, moved here when the script was ported to `dev audit npm` (user decision 379): a
//! Rust test cannot resolve a base against the real remote (ER-14), a check can. A file that is missing or not a valid list is one
//! check-broken finding, a base that cannot be read is not measured (an error in CI, ADR 0089), never a pass (ER-33).
//!
//! **Errors (mode `Gate`) from its first run: it lands at zero findings on the real tree (user decision 375).**

use super::baseline::{self, Growth};
use super::finding::Finding;
use super::growth_approval::{self, Reverts, Standing};
use super::outcome::Outcome;
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx};
use crate::npm_allow::{ALLOW_FILE, growth_key, parse_allow};

const RULE: u32 = 83;
const FIX_GROW: &str = "Fix the dependency instead of excepting it. An exception is an entry of scripts/npm-audit-allow.json, and the family's list only shrinks: a new entry or a changed approval day needs the user's own approval (ER-46).";
const FIX_BROKEN: &str = "Restore scripts/npm-audit-allow.json: `{ \"allow\": [{ id (GHSA), reason, approvedBy: \"user\", approved }] }` (no dates: user decision 526); `dev audit npm` names the entry.";

/// The check.
pub struct C195;

impl Check for C195 {
    fn id(&self) -> &'static str {
        "C195"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "the npm audit exceptions (scripts/npm-audit-allow.json) only shrink"
    }

    fn origin(&self) -> super::Origin {
        super::Origin::BornInRust
    }

    fn scope(&self) -> super::CheckScope {
        super::CheckScope::Root
    }

    fn mode(&self) -> super::Mode {
        super::Mode::Gate
    }

    fn control(&self) -> Control {
        Control {
            files: vec![(ALLOW_FILE, "{\"allow\":[{\"id\":\"not-a-ghsa-id\"}]}")],
            expect: vec![(ALLOW_FILE, 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let one = |finding: Finding| CheckOutput {
            findings: vec![finding],
            probes: 1,
            completed: true,
            precondition: Precondition {
                met: true,
                detail: "the list is read".to_string(),
            },
        };
        let Some(text) = ctx.read(ALLOW_FILE) else {
            return one(Finding::error(
                "C195",
                RULE,
                ALLOW_FILE,
                1,
                "the check cannot look: the list is missing or unreadable".to_string(),
                FIX_BROKEN,
            )
            .unwaivable()
            .with_outcome(Outcome::CheckBroken));
        };
        let current = match parse_allow(&text) {
            Ok(c) => c,
            Err(e) => {
                return one(Finding::error(
                    "C195",
                    RULE,
                    ALLOW_FILE,
                    1,
                    format!("the check cannot look: the list is broken: {e}"),
                    FIX_BROKEN,
                )
                .unwaivable()
                .with_outcome(Outcome::CheckBroken));
            }
        };
        let mut findings = Vec::new();
        if !ctx.is_in_memory() && baseline::is_work_tree(ctx.root()) {
            // conformance: dropped-error — `growth` takes a list of another form for one it could not compare with, and its finding says so
            let of = |t: &str| parse_allow(t).ok();
            match baseline::growth(ctx.root(), &ctx.base_ref(), ALLOW_FILE, &current, &of, &growth_key, None) {
                Growth::Unmeasured(why) => findings.push(baseline::unmeasured_finding(ctx.must_see_its_target(), "C195", RULE, ALLOW_FILE, "the exception list", &why)),
                Growth::Added { added: 0, .. } => findings.extend(growth_approval::stale_finding(ctx, "C195", RULE)),
                Growth::Added { base, added, fresh, .. } => match growth_approval::standing(ctx, "C195", &fresh, &Reverts::NeedTheUser) {
                    Standing::Approved => {}
                    Standing::Stands { detail, ask, severity } => findings.push(growth_approval::at_severity(
                        Finding::error(
                            "C195",
                            RULE,
                            ALLOW_FILE,
                            1,
                            format!(
                                "the exception list grew: {added} entr{} not in {ALLOW_FILE} at the merge base {}; it may only shrink{detail}",
                                if added == 1 { "y is" } else { "ies are" },
                                &base[..base.len().min(9)]
                            ),
                            format!("{FIX_GROW} {ask}"),
                        )
                        .unwaivable()
                        .as_base_growth(),
                        severity,
                    )),
                },
            }
        }
        CheckOutput {
            findings,
            probes: 1 + current.len(),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{} exceptions are read", current.len()),
            },
        }
    }
}
