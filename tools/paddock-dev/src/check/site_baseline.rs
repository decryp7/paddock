//! A baseline of known sites by file and the hash of the normalised line (`{ "sites": [{ "file", "line", "hash" }] }`), judged against
//! the sites a check found now: C71's three baselines and C115's, as C53's liveness one (ER-22: one reader, one comparison). A site in
//! the baseline passes, any other is an error; the baseline may only shrink: an entry whose site is gone is a warning, a site that moved
//! to another file while its entry's file is gone is a warning too, and an entry the baseline at the merge base lacks is growth that
//! needs the user's approval (`growth_approval`). Ported from `baselineGrowth`, `againstBaseline` and the baseline half of the
//! JavaScript C71 and C115 (`conformance/src/checks/C71-test-timing.mjs`, retired with decision 371).

use super::Ctx;
use super::baseline::{self, Growth, reconcile};
pub use super::c53_liveness::{Entry, entries_of, exact_key, line_hash, loose_key};
use super::finding::Finding;
use super::growth_approval::{self, Standing};
use super::outcome::Outcome;
use std::collections::HashMap;

/// A site a check found now.
#[derive(Clone, Debug)]
pub struct Site {
    /// The file.
    pub file: String,
    /// The 1-based line.
    pub line: usize,
    /// What is wrong with it, in a sentence.
    pub what: String,
    /// The text of the line (not trimmed).
    pub text: String,
    /// [`line_hash`] of the text.
    pub hash: String,
}

impl Site {
    /// A site at `line` of `file`, whose line text is `text`.
    pub fn new(file: &str, line: usize, what: &str, text: &str) -> Site {
        Site {
            file: file.to_string(),
            line,
            what: what.to_string(),
            text: text.to_string(),
            hash: line_hash(text),
        }
    }
}

/// The baseline file, how its check names it and what the findings tell the author to do.
pub struct Spec<'a> {
    /// The check.
    pub id: &'static str,
    /// Its rule.
    pub rule: u32,
    /// The baseline file.
    pub path: &'a str,
    /// The fix of a stale entry.
    pub stale_fix: &'a str,
    /// The fix of growth, before the user's approval sentence.
    pub grow_fix: &'a str,
    /// Whether the growth message lists the first entries added (C71 does, C115 does not).
    pub list_added: bool,
    /// What follows "it may only shrink" in the growth message (a reference such as ` (ADR 0041 §4)`), empty or a parenthesis.
    pub shrink_ref: &'a str,
}

/// The baseline read: its entries, or the one finding that says the check cannot look at it.
pub fn read(ctx: &Ctx, spec: &Spec) -> Result<Vec<Entry>, Box<Finding>> {
    let Some(raw) = ctx.read(spec.path).filter(|r| !r.is_empty()) else {
        return Ok(Vec::new());
    };
    entries_of(&raw).ok_or_else(|| {
        Box::new(
            Finding::error(
                spec.id,
                spec.rule,
                spec.path,
                1,
                format!("{} is not JSON with a `sites` list: the baseline cannot be read", spec.path),
                format!(
                    "Restore the file from git (`git checkout origin/main -- {}`); never rewrite it by hand to add entries.",
                    spec.path
                ),
            )
            .unwaivable()
            .with_outcome(Outcome::CheckBroken),
        )
    })
}

/// The findings of a baseline's judgement, in the order the JavaScript checks emitted them (the caller joins them, with its own between).
#[derive(Default)]
pub struct Judged {
    /// A moved site whose entry's file is gone.
    pub moved: Vec<Finding>,
    /// A site no entry covers.
    pub fresh: Vec<Finding>,
    /// An entry no site matches any more (whole runs only).
    pub stale: Vec<Finding>,
    /// Growth against the merge base, and what could not be measured.
    pub growth: Vec<Finding>,
    /// The baseline was an input of this run: one more probe.
    pub baseline_probe: bool,
    /// A scoped run that has the baseline in scope cannot tell which of its entries are stale: not measured, never silence (ER-33).
    pub stale_unmeasured: bool,
}

/// Judges `sites` against `entries` (read from `spec.path`); `fresh_finding` is the check's error for a site no entry covers.
pub fn judge(ctx: &Ctx, spec: &Spec, entries: &[Entry], sites: &[Site], fresh_finding: &dyn Fn(&Site) -> Finding) -> Judged {
    let Spec { id, rule, path, .. } = *spec;
    let whole_run = ctx.files().len() == ctx.tree_files().len();
    let baseline_in_scope = ctx.files().iter().any(|f| f == path);
    let now: Vec<Entry> = sites
        .iter()
        .map(|s| Entry {
            file: s.file.clone(),
            line: Some(s.line),
            hash: s.hash.clone(),
        })
        .collect();
    // A moved site passes without a baseline edit only when its entry's file is gone from the tree (the JavaScript `sourceGone`).
    let matched = reconcile(&now, entries, &exact_key, Some(&loose_key), &|_, i| !ctx.exists(&entries[i].file));
    let mut out = Judged::default();
    for &(n, i) in &matched.moved {
        let s = &sites[n];
        out.moved.push(Finding::warn(
            id,
            rule,
            &s.file,
            s.line,
            format!(
                "{path} lists this site under {}, which is gone: the code moved from {} to {}",
                entries[i].file, entries[i].file, s.file
            ),
            "Run `./dev check baseline <list> --shrink` to rewrite the entry's file.",
        ));
    }
    out.fresh = matched.fresh.iter().map(|&n| fresh_finding(&sites[n])).collect();
    if whole_run {
        for &i in &matched.stale {
            let e = &entries[i];
            out.stale.push(Finding::warn(
                id,
                rule,
                &e.file,
                e.line.unwrap_or(1),
                format!("{path} lists a site that is gone (hash {}); the baseline may only shrink", e.hash),
                spec.stale_fix,
            ));
        }
    }
    out.baseline_probe = baseline_in_scope && !entries.is_empty();
    out.stale_unmeasured = baseline_in_scope && !whole_run && !entries.is_empty();
    // The growth check needs only git, so it runs in every whole run and whenever the baseline itself is in scope.
    if (whole_run || baseline_in_scope) && !entries.is_empty() && !ctx.is_in_memory() {
        out.growth = growth_findings(ctx, spec, entries);
    }
    out
}

fn growth_findings(ctx: &Ctx, spec: &Spec, entries: &[Entry]) -> Vec<Finding> {
    let Spec { id, rule, path, .. } = *spec;
    let g = baseline::growth(
        ctx.root(),
        &ctx.base_ref(),
        path,
        entries,
        &entries_of,
        &exact_key,
        Some(&loose_key),
    );
    let mut out = Vec::new();
    match g {
        Growth::Unmeasured(why) => out.push(baseline::unmeasured_finding(ctx.in_ci(), id, rule, path, "the baseline", &why)),
        Growth::Added { base, added, moved, fresh } => {
            for m in &moved {
                let (hash, from, to) = (&m.from.hash, &m.from.file, &entries[m.current].file);
                out.push(Finding::warn(
                    id,
                    rule,
                    path,
                    1,
                    format!("moved: the baseline entry for hash {hash} went from {from} to {to} (not growth)"),
                    "Nothing to do: the entry was rewritten to the file the code moved to.",
                ));
            }
            if added == 0 {
                out.extend(growth_approval::stale_finding(ctx, id, rule));
            } else if let Standing::Stands { detail, ask, severity } = growth_approval::standing(ctx, id, &fresh) {
                let list = if spec.list_added {
                    let added_entries = added_entries(entries, &fresh);
                    let shown: Vec<String> = added_entries
                        .iter()
                        .take(8)
                        .map(|e| format!("{}:{}", e.file, e.line.map_or("?".to_string(), |n| n.to_string())))
                        .collect();
                    format!(" ({}{})", shown.join(", "), if added_entries.len() > 8 { ", ..." } else { "" })
                } else {
                    String::new()
                };
                out.push(growth_approval::at_severity(
                    Finding::error(
                        id,
                        rule,
                        path,
                        1,
                        format!(
                            "the baseline grew: {added} entr{} not in the baseline at the merge base {}{list}; it may only shrink{}{detail}",
                            if added == 1 { "y is" } else { "ies are" },
                            &base[..base.len().min(9)],
                            spec.shrink_ref,
                        ),
                        format!("{} Growing the baseline needs the user's approval. {ask}", spec.grow_fix),
                    )
                    .as_base_growth(),
                    severity,
                ));
            }
        }
    }
    out
}

/// The entries the merge base lacks, in the baseline's order: for each exact key in `fresh` (a multiset), its last copies, since the
/// merge base's own entries match the first ones ([`reconcile`]).
fn added_entries<'a>(entries: &'a [Entry], fresh: &[String]) -> Vec<&'a Entry> {
    let mut want: HashMap<&str, usize> = HashMap::new();
    for k in fresh {
        *want.entry(k.as_str()).or_default() += 1;
    }
    let mut picked = vec![false; entries.len()];
    for (i, e) in entries.iter().enumerate().rev() {
        if let Some(n) = want.get_mut(exact_key(e).as_str()).filter(|n| **n > 0) {
            *n -= 1;
            picked[i] = true;
        }
    }
    entries.iter().zip(picked).filter_map(|(e, p)| p.then_some(e)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(file: &str, line: usize, hash: &str) -> Entry {
        Entry {
            file: file.into(),
            line: Some(line),
            hash: hash.into(),
        }
    }

    #[test]
    fn the_added_entries_are_the_last_copies_of_each_fresh_key_in_the_baselines_order() {
        let entries = [e("a", 1, "h"), e("b", 2, "x"), e("a", 3, "h"), e("c", 4, "y")];
        let fresh = vec![exact_key(&entries[2]), exact_key(&entries[3])];
        let got: Vec<usize> = added_entries(&entries, &fresh).iter().map(|e| e.line.unwrap()).collect();
        assert_eq!(got, [3, 4]);
    }
}
