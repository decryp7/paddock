//! The gates-register entries whose `review_by` is a week or less away, filed once in the lessons file (user decisions 298 and 406;
//! ER-41). `./dev gates review-ahead` lists them; `--file` adds each one not filed yet, keyed by register id and date, as a land-train
//! step of its own after the landing. Push gates and the nightly only warn (C100, [`super::evaluate`]); `ci fix-items` no longer files
//! them (decision 406: a reader of a CI run writes only its fix items, ER-45).

use super::register::{self, Ahead, Date};
use crate::registers::{LESSONS, append_entry};
use paddock_cli::{CliError, Report};
use std::path::Path;

/// The register, relative to the repository root.
pub const REGISTER: &str = "docs/gates.toml";

/// A register with one entry whose `review_by` is 2026-12-13: near from 2026-12-06 on (the fixture of the filing tests).
#[cfg(test)]
pub(crate) const NEAR_REGISTER: &str = "version = 1\n\n[[not_gated]]\nid = \"C06\"\nreason = \"r\"\nowner = \"o\"\nsince = 2026-11-25\nreview_by = 2026-12-13\napproved = \"user\"\n";

/// The entries of the register at `root` whose review date is near `today`. A register that cannot be read or parsed is an error, never
/// "nothing near" (ER-33).
pub fn near(root: &Path, today: Date) -> Result<Vec<Ahead>, String> {
    let reg_file = root.join(REGISTER);
    let src = std::fs::read_to_string(&reg_file).map_err(|e| format!("{} cannot be read ({e})", reg_file.display()))?;
    let (reg, errs) = register::parse(&src);
    if let Some(e) = errs.first() {
        return Err(format!(
            "{} cannot be read whole ({e}), so its review dates are not measured",
            reg_file.display()
        ));
    }
    Ok(register::review_ahead(&reg, today))
}

/// The lines `./dev check --pre-push` prints for the register entries due within a week of `today` (user decision 505): one warning
/// per entry, from the one reader the filing uses, and never a refusal (ER-36). A register that cannot be read is one `not measured`
/// line, never silence (ER-33).
pub fn pre_push_notes(root: &Path, today: Date) -> Vec<String> {
    const SHOWN: usize = 8;
    match near(root, today) {
        Err(why) => vec![format!("::warning::register review dates not measured: {why}")],
        Ok(a) if a.is_empty() => Vec::new(),
        Ok(a) => {
            let mut list: Vec<String> = a
                .iter()
                .take(SHOWN)
                .map(|x| format!("{} {} ({})", x.kind, x.id, x.review_by))
                .collect();
            if a.len() > SHOWN {
                list.push(format!("and {} more: `./dev gates due --days 7` lists all", a.len() - SHOWN));
            }
            vec![format!(
                "::warning::{} register entr{} due within {} days: {}. Next: delete each entry, or move its date with a `Gates-date:` trailer and a user decision (ER-41); never blocks this push.",
                a.len(),
                if a.len() == 1 { "y" } else { "ies" },
                super::register::REMINDER_DAYS,
                list.join(", ")
            )]
        }
    }
}

/// How a review date near its end is named in the lessons bullet: the key that dedupes it (register id plus `review_by`, user decision 298).
fn review_key(a: &Ahead) -> String {
    format!("`[[{}]] {}` review_by {}", a.kind, a.id, a.review_by)
}

/// The lessons bullet for gates-register entries whose `review_by` is near (user decision 298; ER-41).
pub fn review_entry(items: &[&Ahead]) -> String {
    let mut out =
        "- **From the gates register (ER-41), entries whose review_by is within a week; they block the day after it:**\n".to_string();
    for a in items {
        out.push_str(&format!("  {}.\n", review_key(a)));
    }
    out.push_str("  Next: delete each entry, or move its date with a `Gates-date:` trailer and a user decision.\n");
    out
}

/// The lessons text with the entries of `items` it does not hold yet added in one bullet, `None` when it holds them all: an entry is
/// filed once per register id and `review_by`, not once per push.
pub fn add_review_to_lessons(text: &str, items: &[Ahead]) -> Option<String> {
    let new: Vec<&Ahead> = items.iter().filter(|a| !text.contains(&review_key(a))).collect();
    if new.is_empty() {
        return None;
    }
    Some(append_entry(text, &review_entry(&new)))
}

/// Files the register entries of the checkout at `root` whose review date is near `today` (the edge passes the clock in, ER-12) in the
/// lessons file; the number filed. A register that cannot be read or parsed is an error, never "nothing near" (ER-33).
pub fn file(root: &Path, today: Date) -> Result<usize, String> {
    let ahead = near(root, today)?;
    let path = root.join(LESSONS);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{} cannot be read ({e})", path.display()))?;
    let Some(next) = add_review_to_lessons(&text, &ahead) else {
        return Ok(0);
    };
    let filed = ahead.iter().filter(|a| !text.contains(&review_key(a))).count();
    std::fs::write(&path, next).map_err(|e| format!("{} cannot be written ({e})", path.display()))?;
    Ok(filed)
}

/// `dev gates review-ahead [--file]`: the near entries, one line each; with `file`, those not filed yet are added to the lessons file
/// (a land-train step). Without `file` nothing is written (a query, ER-45). A register that cannot be read is not measured (exit 6).
pub fn command(root: &Path, file_them: bool, today: Date) -> Result<Report, CliError> {
    let not = |why: String| {
        Report::new(
            serde_json::json!({"verdict": "not_measured", "why": why}),
            format!("not measured: {why}"),
        )
        .with_exit(paddock_cli::Exit::NotMeasured)
    };
    let ahead = match near(root, today) {
        Ok(a) => a,
        Err(why) => return Ok(not(why)),
    };
    let mut text: String = ahead.iter().map(|a| format!("{}\n", a.message())).collect();
    let filed = if file_them {
        match file(root, today) {
            Ok(n) => {
                text.push_str(&format!("{n} review date(s) filed in {LESSONS}\n"));
                Some(n)
            }
            Err(why) => return Ok(not(why)),
        }
    } else {
        None
    };
    if ahead.is_empty() {
        text.push_str("no register entry has its review date within a week\n");
    }
    Ok(Report::new(
        serde_json::json!({"near": ahead.len(), "filed": filed}),
        text.trim_end().to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_near_review_date_is_filed_once_per_entry_and_date() {
        let ahead = |id: &str, by: &str| Ahead {
            kind: "not_gated",
            id: id.into(),
            review_by: Date::parse(by).unwrap(),
        };
        let lessons = "# Lessons\n\n## A section\nText.\n";
        let a = [ahead("C06", "2026-12-13"), ahead("C13", "2026-12-13")];
        let once = add_review_to_lessons(lessons, &a).expect("added");
        assert!(
            once.contains("`[[not_gated]] C06` review_by 2026-12-13") && once.contains("`[[not_gated]] C13` review_by 2026-12-13"),
            "{once}"
        );
        assert!(
            once.contains("Gates-date:") && once.contains("\n\n- **From the gates register"),
            "{once}"
        );
        // the next push or night files nothing again
        assert_eq!(add_review_to_lessons(&once, &a), None);
        // a new entry is filed alone; a moved date is a new item
        let more = add_review_to_lessons(
            &once,
            &[ahead("C13", "2026-12-13"), ahead("C20", "2026-12-14"), ahead("C06", "2026-12-20")],
        )
        .unwrap();
        assert_eq!(more.matches("review_by 2026-12-13").count(), 2, "{more}");
        assert!(more.contains("`[[not_gated]] C20` review_by 2026-12-14") && more.contains("`[[not_gated]] C06` review_by 2026-12-20"));
        assert!(crate::check::c145::lessons_sites(&more).iter().all(|s| s.kind != "glued"));
        assert_eq!(add_review_to_lessons(lessons, &[]), None);
    }

    /// User decision 505, positive control: an entry due in 6 days turns the pre-push warning on; one due in 8 days does not; an
    /// unreadable register is a `not measured` line. NEAR_REGISTER's entry is due 2026-12-13.
    #[test]
    fn the_pre_push_warns_for_an_entry_due_within_a_week_and_only_then() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        let day = |s: &str| Date::parse(s).unwrap();
        std::fs::write(dir.path().join(REGISTER), NEAR_REGISTER).unwrap();
        let six = pre_push_notes(dir.path(), day("2026-12-07"));
        assert_eq!(six.len(), 1, "{six:?}");
        assert!(
            six[0].starts_with("::warning::") && six[0].contains("C06") && six[0].contains("2026-12-13") && six[0].contains("Gates-date:"),
            "{six:?}"
        );
        assert_eq!(pre_push_notes(dir.path(), day("2026-12-06")).len(), 1, "seven days: the edge");
        assert!(
            pre_push_notes(dir.path(), day("2026-12-05")).is_empty(),
            "eight days ahead: no warning"
        );
        std::fs::write(dir.path().join(REGISTER), "not = toml = at all").unwrap();
        let broken = pre_push_notes(dir.path(), day("2026-12-07"));
        assert!(broken.len() == 1 && broken[0].contains("not measured"), "{broken:?}");
    }

    #[test]
    fn the_filing_reads_the_register_with_an_injected_clock_and_an_unreadable_one_is_not_measured() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        std::fs::write(dir.path().join(LESSONS), "# Lessons\n").unwrap();
        // no register: an error, never a pass
        assert!(file(dir.path(), Date::parse("2026-12-07").unwrap()).is_err());
        std::fs::write(dir.path().join(REGISTER), "not = toml = at all").unwrap();
        assert!(
            file(dir.path(), Date::parse("2026-12-07").unwrap())
                .unwrap_err()
                .contains("not measured")
        );
        std::fs::write(dir.path().join(REGISTER), NEAR_REGISTER).unwrap();
        assert_eq!(file(dir.path(), Date::parse("2026-12-05").unwrap()).unwrap(), 0, "eight days ahead");
        assert_eq!(file(dir.path(), Date::parse("2026-12-06").unwrap()).unwrap(), 1);
        assert_eq!(
            file(dir.path(), Date::parse("2026-12-07").unwrap()).unwrap(),
            0,
            "once, not per run"
        );
    }
}
