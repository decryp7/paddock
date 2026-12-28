//! (A top-level module of layer core, so `audit` (host) and the check C195 (repo) share the one reader, C178.)
//! The family's approved npm audit exceptions: `scripts/npm-audit-allow.json`, whose owner is `dev audit npm` (`plain.rs`, the app jobs' plain
//! audit). `dev audit` reads the same file, in its declared format and with the same checks and the same rule.
//!
//! An entry has NO date (user decision 526). It ends by CONDITION, read from npm's own report (`audit::Fix`): it turns red as soon
//! as the report shows a fixed version inside the allowed range (`fixAvailable`), and the nightly turns it red when no lockfile reports
//! the advisory any more. A report whose `fixAvailable` cannot be read is not measured, never a pass (ER-33). The list may only shrink
//! (ER-46; ER-42: one declared source, never a second list).
//! `parse_allow` is tested on the shared fixtures recorded from the script it replaced.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use paddock_approvals::{Approver, Claim, Verdict};
use serde_json::Value;
use std::path::Path;

/// Where the list lives, relative to the repository root.
pub const ALLOW_FILE: &str = "scripts/npm-audit-allow.json";

/// One approved exception.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exception {
    /// The advisory.
    pub id: String,
    /// Why it is accepted.
    pub reason: String,
    /// Who approved it.
    pub approved_by: String,
    /// The approval day, `YYYY-MM-DD` (history, not a deadline).
    pub approved: String,
}

fn is_day(s: &str) -> bool {
    s.len() == 10 && s.parse::<jiff::civil::Date>().is_ok()
}

fn is_ghsa(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 4
        && parts[0] == "GHSA"
        && parts[1..]
            .iter()
            .all(|p| p.len() == 4 && p.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()))
}

/// The list, parsed and checked: every entry has an id, a reason, an approver and an approval day, no entry has a date that could
/// expire (`reviewBy` is refused, so dates cannot creep back), and no id is listed twice.
pub fn parse_allow(text: &str) -> Result<Vec<Exception>, String> {
    let doc: Value = serde_json::from_str(text).map_err(|e| format!("the allow list is not JSON: {e}"))?;
    let entries = doc
        .get("allow")
        .and_then(Value::as_array)
        .ok_or("the allow list has no \"allow\" array")?;
    let mut out: Vec<Exception> = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        let n = i + 1;
        let field = |k: &str| -> Result<String, String> {
            match e.get(k).and_then(Value::as_str) {
                Some(s) if !s.trim().is_empty() => Ok(s.to_string()),
                _ => Err(format!("entry {n} has no {k}")),
            }
        };
        if e.get("reviewBy").is_some() {
            return Err(format!(
                "entry {n} has a reviewBy: exceptions carry no dates since user decision 526 (they end when a fix exists or the advisory is gone). Remove the reviewBy line"
            ));
        }
        let x = Exception {
            id: field("id")?,
            reason: field("reason")?,
            approved_by: field("approvedBy")?,
            approved: field("approved")?,
        };
        if !is_ghsa(&x.id) {
            return Err(format!("entry {n}: {} is not a GHSA id", x.id));
        }
        // The one judge of an approval is `paddock_approvals` (user decision 125); a new exception grows a shrink-only list, so the
        // user gives it (ER-46); the shared fixtures hold the cases.
        match Claim::from_word(Some(&x.approved_by)).verdict("approvedBy", Approver::User, "approvedBy = \"user\"") {
            Verdict::Approved => {}
            Verdict::Missing { line_to_add } => return Err(format!("entry {n} ({}): add {line_to_add}", x.id)),
            Verdict::Mismatch { why } | Verdict::Stale { why } => return Err(format!("entry {n} ({}): {why}", x.id)),
        }
        if !is_day(&x.approved) {
            return Err(format!("entry {n} ({}): the approval day is YYYY-MM-DD", x.id));
        }
        if out.iter().any(|o| o.id == x.id) {
            return Err(format!("entry {n}: {} is listed twice", x.id));
        }
        out.push(x);
    }
    Ok(out)
}

/// Reads the list under `root`. A missing file is an error: the list is part of the tree, and "no exceptions" is an empty array.
pub fn load(root: &Path) -> Result<Vec<Exception>, String> {
    let file = root.join(ALLOW_FILE);
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{} cannot be read: {e}", file.display()))?;
    parse_allow(&text).map_err(|e| format!("{} is broken: {e}", file.display()))
}

/// What makes two entries the same for the list's growth (ER-46): the id and the approval day. The reason is not the signal.
pub fn growth_key(e: &Exception) -> String {
    format!("{}\0{}", e.id, e.approved)
}
