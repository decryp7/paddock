//! The user's approval of growth of a shrink-only list (ER-46): one `[[register_growth]]` record in docs/gates.toml.
//!
//! ```text
//! [[register_growth]]
//! check = "C139"
//! by = "user"
//! date = "2026-11-27"
//! count = 2
//! digest = "<growth_digest of the added keys>"
//! ```
//!
//! It names exactly the additions the user saw: the `count` of added entries and the SHA-256 of their sorted keys, so it cannot
//! approve other additions of the same number.

use crate::approver::{Approver, Claim};
use crate::problem::Problem;
use crate::verdict::Verdict;
use sha2::{Digest, Sha256};

/// One `[[register_growth]]` record, as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrowthRecord {
    /// The check whose growth it approves.
    pub check: String,
    /// Who approved it (only the user can).
    pub by: Claim,
    /// The day, if written.
    pub date: Option<String>,
    /// The number of added entries it names, if written as an integer.
    pub count: Option<i64>,
    /// The digest of the added keys it names, if written.
    pub digest: Option<String>,
}

impl GrowthRecord {
    /// The names a record is written with: every one that [`GrowthRecord::from_table`] reads.
    pub const NAMES: [&'static str; 5] = ["check", "by", "date", "count", "digest"];

    pub(crate) fn from_table(t: &toml::Table) -> Option<GrowthRecord> {
        let text = |k: &str| {
            t.get(k)
                .and_then(toml::Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
        };
        Some(GrowthRecord {
            check: text("check")?.to_string(),
            by: Claim::from_value(t.get("by")),
            date: text("date").map(str::to_string),
            count: t.get("count").and_then(toml::Value::as_integer),
            digest: text("digest").map(str::to_string),
        })
    }
}

/// The digest an approval names: SHA-256 (hex) of the added keys, sorted and joined by a newline.
pub fn growth_digest(added: &[String]) -> String {
    let mut keys: Vec<&str> = added.iter().map(String::as_str).collect();
    keys.sort_unstable();
    Sha256::digest(keys.join("\n").as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The line the user adds to the register to approve `added` for `check` (the date is the user's).
pub fn growth_line(check: &str, added: &[String]) -> String {
    format!(
        "[[register_growth]] check = \"{check}\", by = \"user\", date = \"<day>\", count = {}, digest = \"{}\"",
        added.len(),
        growth_digest(added)
    )
}

/// The verdict on the growth `added` (the exact keys of the entries the branch adds) of `check`, from the register's records.
///
/// With additions: Approved when a record of the user names exactly them; Missing when no record is for the check; Mismatch when
/// records exist and none matches. With no additions, a record for the check is Stale (what it approved is on the target branch);
/// no record is Approved (nothing to approve).
pub fn judge_growth(records: &[GrowthRecord], check: &str, added: &[String]) -> Verdict {
    let of_check: Vec<&GrowthRecord> = records.iter().filter(|r| r.check == check).collect();
    if added.is_empty() {
        return if of_check.is_empty() {
            Verdict::Approved
        } else {
            Verdict::Stale {
                why: format!(
                    "{check} adds nothing against the target branch, so its growth approval is no longer needed"
                ),
            }
        };
    }
    if of_check.is_empty() {
        return Verdict::Missing {
            line_to_add: growth_line(check, added),
        };
    }
    let digest = growth_digest(added);
    let mut why = Vec::new();
    for r in of_check {
        if r.by != Claim::By(Approver::User) {
            why.push("an entry is not `by = \"user\"`".to_string());
        } else if r.date.is_none() {
            why.push("an entry has no `date`".to_string());
        } else if r.count != i64::try_from(added.len()).ok() {
            why.push(format!("an entry's `count` is not {}", added.len()));
        } else if r.digest.as_deref() != Some(digest.as_str()) {
            why.push(format!("an entry's `digest` is not {digest}"));
        } else {
            return Verdict::Approved;
        }
    }
    Verdict::Mismatch {
        why: why.join("; "),
    }
}

/// The records of `merged` (the register of a landing tree) that `main` (the register of the target branch) carries as well: a record
/// that is on main landed together with the growth it approves, so that growth is main's own and the record is used up (decision 811).
/// A record only the branch has is its own and stays; the order of `merged` is kept. A copy counts once: main holding one record
/// uses up one of two equal records of `merged`, never both.
pub fn used_up(main: &[GrowthRecord], merged: &[GrowthRecord]) -> Vec<GrowthRecord> {
    split_used(main, merged).0
}

/// The records of `merged` that are not used up (what [`used_up`] leaves): the ones the branch itself carries.
pub fn not_used_up(main: &[GrowthRecord], merged: &[GrowthRecord]) -> Vec<GrowthRecord> {
    split_used(main, merged).1
}

/// `merged` split into the records `main` accounts for and the rest, each copy of `main` accounting for one.
fn split_used(
    main: &[GrowthRecord],
    merged: &[GrowthRecord],
) -> (Vec<GrowthRecord>, Vec<GrowthRecord>) {
    let mut available: Vec<&GrowthRecord> = main.iter().collect();
    let (mut used, mut rest) = (Vec::new(), Vec::new());
    for r in merged {
        match available.iter().position(|m| *m == r) {
            Some(at) => {
                available.remove(at);
                used.push(r.clone());
            }
            None => rest.push(r.clone()),
        }
    }
    (used, rest)
}

/// Whether `line` opens a `[[register_growth]]` record: the header alone, or with a comment after it.
fn is_record_header(line: &str) -> bool {
    line.trim()
        .strip_prefix("[[register_growth]]")
        .is_some_and(|rest| rest.trim().is_empty() || rest.trim_start().starts_with('#'))
}

/// The register `text` without the `[[register_growth]]` records `gone` (one record each, as [`used_up`] names them): every other byte
/// stays. It only removes, never writes or changes an approval (ER-39). A record is its header (a comment after it is fine) and its
/// lines up to its last key: the comment lines and blank lines after that belong to what follows and stay. An error, with the text
/// untouched, when the text is not a register, when a named record is not in it, or when what is left is not the register minus
/// exactly those records.
pub fn remove_records(text: &str, gone: &[GrowthRecord]) -> Result<String, Problem> {
    let before = crate::gates::parse_gates(text)?.growth;
    let mut pending: Vec<&GrowthRecord> = gone.iter().collect();
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < lines.len() {
        if !is_record_header(lines[i]) {
            out.push_str(lines[i]);
            i += 1;
            continue;
        }
        // Up to the last key line: a comment or blank line counts only when a key line follows it before the next table header.
        let mut last = i;
        for (k, line) in lines.iter().enumerate().skip(i + 1) {
            let t = line.trim_start();
            if t.starts_with('[') {
                break;
            }
            if !t.trim().is_empty() && !t.starts_with('#') {
                last = k;
            }
        }
        let j = last + 1;
        let block: String = lines[i..j].concat();
        let record = block.parse::<toml::Table>().ok().and_then(|t| {
            t.get("register_growth")?
                .as_array()?
                .first()?
                .as_table()
                .and_then(GrowthRecord::from_table)
        });
        match record.and_then(|r| pending.iter().position(|g| **g == r)) {
            Some(at) => {
                pending.remove(at);
                i = j;
                // The blank line that set the record apart from what came before goes with it when another already does.
                if out.is_empty() || out.ends_with("\n\n") {
                    while i < lines.len() && lines[i].trim().is_empty() {
                        i += 1;
                    }
                }
                if i == lines.len() {
                    while out.ends_with("\n\n") {
                        out.pop();
                    }
                }
                continue;
            }
            None => out.push_str(&block),
        }
        i = j;
    }
    if !pending.is_empty() {
        return Err(Problem::new(
            "[[register_growth]]",
            format!(
                "has no record for {}",
                pending
                    .iter()
                    .map(|r| r.check.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ));
    }
    let left = crate::gates::parse_gates(&out)?.growth;
    let mut expected = before;
    for g in gone {
        if let Some(at) = expected.iter().position(|r| r == g) {
            expected.remove(at);
        }
    }
    if left != expected {
        return Err(Problem::new(
            "[[register_growth]]",
            "removal would have changed a record that was not named",
        ));
    }
    Ok(out)
}
