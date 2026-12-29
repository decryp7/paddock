//! The gate register `docs/gates.toml` (ADR 0060 §3): data about instances that are deliberately not gated, conditional,
//! report-only, ratcheted or planned, each with a reason and an owner (no deadline: user decision 526). It is parsed once into typed values;
//! the rules of §3.1 and §3.2 are checked here, in a pure function of the register text and the history. There is no deadline in the register (user decision 526).

pub use crate::check::base_register::BASE_FIX;
use paddock_approvals::{Approver, Verdict, date_move_claim};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// A calendar day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date(pub i64);

impl Date {
    /// Parses `YYYY-MM-DD`.
    pub fn parse(s: &str) -> Option<Date> {
        let mut p = s.trim().split('-');
        let (y, m, d): (i64, i64, i64) = (p.next()?.parse().ok()?, p.next()?.parse().ok()?, p.next()?.parse().ok()?);
        if p.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
            return None;
        }
        // days_from_civil (Howard Hinnant)
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        Some(Date(era * 146_097 + doe - 719_468))
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let z = self.0 + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        write!(f, "{:04}-{:02}-{:02}", if m <= 2 { y + 1 } else { y }, m, d)
    }
}

/// The fields every register entry carries (`since` is history, not a deadline).
#[derive(Debug, Clone, PartialEq)]
pub struct Stamp {
    /// Why.
    pub reason: String,
    /// Who works on it.
    pub owner: String,
    /// When it was entered.
    pub since: Date,
}

/// An entry of `not_gated`, `conditional`, `report_only` or `level`.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// The check id.
    pub id: String,
    /// The apps it concerns (per-app checks).
    pub apps: Vec<String>,
    /// For `level`: the lowered level.
    pub level: Option<String>,
    /// The common fields.
    pub stamp: Stamp,
}

/// An entry of `planned`: a check id that docs name before it exists.
#[derive(Debug, Clone, PartialEq)]
pub struct Planned {
    /// The check id.
    pub id: String,
    /// The ADR that plans it.
    pub adr: String,
    /// The common fields (the reason is the ADR).
    pub stamp: Stamp,
}

/// An entry of `retired`: an id that existed.
#[derive(Debug, Clone, PartialEq)]
pub struct Retired {
    /// The check id.
    pub id: String,
    /// The commit that removed it.
    pub commit: String,
    /// Where its job went.
    pub moved_to: String,
}

/// Where a registered ignored or env-gated test is gated.
#[derive(Debug, Clone, PartialEq)]
pub enum Gate {
    /// Not gated, on purpose, for now.
    NotGated,
    /// A recorded measurement (rule 48).
    Measurement,
    /// A CI job, `job:<workflow>#<job>`.
    Job(String),
    /// A registered harness.
    Harness(String),
    /// A developer tool or hook.
    Tool(String),
}

/// An entry of `ignored`: tests of one file with one gate.
#[derive(Debug, Clone, PartialEq)]
pub struct IgnoredEntry {
    /// The file.
    pub path: String,
    /// The test names, or `*`.
    pub tests: Vec<String>,
    /// The gate.
    pub gate: Gate,
    /// The common fields.
    pub stamp: Stamp,
}

/// An entry of `defect`: a source file whose lint allowance is a known defect, not a justification (`KNOWN DEFECT` in its reason).
#[derive(Debug, Clone, PartialEq)]
pub struct Defect {
    /// The source file.
    pub path: String,
    /// The common fields; the owner is whoever fixes it (a branch or a work package).
    pub stamp: Stamp,
}

/// A ratchet: an adoption list that may only shrink.
#[derive(Debug, Clone, PartialEq)]
pub struct Ratchet {
    /// The check id.
    pub id: String,
    /// The app.
    pub app: String,
    /// The members not yet opted in.
    pub not_yet: Vec<String>,
    /// Who works on it.
    pub owner: String,
    /// Clippy `disallowed-methods` paths the app's clippy.toml may lack while its call sites are cleaned up (C13); also only shrinks.
    pub clippy_not_yet: Vec<String>,
    /// The release whose tag is refused while the list is not empty (`debrief-v1.3.0`).
    pub target: String,
    /// `report-only` when the open lists are reported at the target release and never refuse its tag (the same value as C102's
    /// `blocks_tag`); empty when the tag is refused.
    pub blocks_tag: String,
}

/// The `blocks_tag` value of a ratchet that is reported and never refuses a tag (ADR 0060 amendment of 2026-11-12).
pub const REPORT_ONLY: &str = "report-only";

/// A harness: files outside CI that run checks.
#[derive(Debug, Clone, PartialEq)]
pub struct Harness {
    /// Its name.
    pub name: String,
    /// Its path globs.
    pub paths: Vec<String>,
}

/// The parsed register.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Register {
    /// Repository variables as CI sets them.
    pub vars: BTreeMap<String, String>,
    /// Rule-bearing doc globs.
    pub docs_include: Vec<String>,
    /// Doc globs that are history.
    pub docs_exclude: Vec<String>,
    /// Harnesses.
    pub harness: Vec<Harness>,
    /// Globs of the files whose results blocks record measurements (rule 48): `docs/benchmarks.md`, each app's `docs/performance.md`.
    pub measurements: Vec<String>,
    /// Checks that are not gated, on purpose.
    pub not_gated: Vec<Entry>,
    /// Checks that run only under a condition on branches.
    pub conditional: Vec<Entry>,
    /// Checks accepted as report-only.
    pub report_only: Vec<Entry>,
    /// Checks with a lowered required level.
    pub level: Vec<Entry>,
    /// Ids that docs name before they exist.
    pub planned: Vec<Planned>,
    /// Ids that existed.
    pub retired: Vec<Retired>,
    /// Ignored and env-gated tests.
    pub ignored: Vec<IgnoredEntry>,
    /// Adoption lists.
    pub ratchet: Vec<Ratchet>,
    /// Known defects behind a lint allowance.
    pub defects: Vec<Defect>,
}

fn text(t: &toml::Table, k: &str) -> Option<String> {
    t.get(k).and_then(|v| v.as_str()).map(str::to_string)
}

/// The texts of `k`, and an error for anything else there: an entry whose `apps` can't be read would count for every app, a ratchet whose
/// `not_yet` can't be read for one that has nothing left.
fn strings(t: &toml::Table, k: &str, ctx: &str, errors: &mut Vec<String>) -> Vec<String> {
    let texts = match t.get(k) {
        None => return Vec::new(),
        Some(v) => v.as_array().map(|all| all.iter().map(|x| x.as_str().map(str::to_string))),
    };
    texts.and_then(Iterator::collect).unwrap_or_else(|| {
        errors.push(format!("{ctx}: {k} is not a list of texts"));
        Vec::new()
    })
}

fn date(t: &toml::Table, k: &str) -> Option<Date> {
    match t.get(k)? {
        toml::Value::Datetime(d) => Date::parse(&d.to_string()),
        toml::Value::String(s) => Date::parse(s),
        _ => None,
    }
}

fn stamp(t: &toml::Table, ctx: &str, lenient: bool, errors: &mut Vec<String>) -> Option<Stamp> {
    let mut missing = Vec::new();
    // `approved` is not read here: the approvals have one reader (`paddock_approvals`, judged in `evaluate`).
    for k in ["reason", "owner", "since"] {
        if !t.contains_key(k) {
            missing.push(k);
        }
    }
    if !missing.is_empty() {
        errors.push(format!("{ctx} lacks {}", missing.join(", ")));
        return None;
    }
    // A register entry has no deadline (user decision 526): an old entry that still has a date is refused, so dates cannot creep back.
    if !lenient && t.contains_key("review_by") {
        errors.push(format!(
            "{ctx} has a review_by: register entries carry no dates since user decision 526. Remove the review_by line; `since` stays as history."
        ));
        return None;
    }
    let Some(since) = date(t, "since") else {
        errors.push(format!("{ctx}: since must be a date (YYYY-MM-DD)"));
        return None;
    };
    Some(Stamp {
        reason: text(t, "reason").unwrap_or_default(),
        owner: text(t, "owner").unwrap_or_default(),
        since,
    })
}

/// The `[[k]]` tables, and an error for what stands there in another form.
fn tables<'a>(t: &'a toml::Table, k: &str, errors: &mut Vec<String>) -> Vec<&'a toml::Table> {
    let all = match t.get(k) {
        None => return Vec::new(),
        Some(toml::Value::Array(all)) => all,
        Some(_) => {
            errors.push(format!("[[{k}]] is no list of tables: write it with two brackets"));
            return Vec::new();
        }
    };
    let mut found = Vec::new();
    for (i, entry) in all.iter().enumerate() {
        match entry.as_table() {
            Some(entry) => found.push(entry),
            None => errors.push(format!("[[{k}]] #{} is no table", i + 1)),
        }
    }
    found
}

/// The `[k]` table, and an error for what stands there in another form.
fn table_of<'a>(t: &'a toml::Table, k: &str, errors: &mut Vec<String>) -> Option<&'a toml::Table> {
    let found = t.get(k)?;
    if !found.is_table() {
        errors.push(format!("[{k}] is no table"));
    }
    found.as_table()
}

/// Parses the register. Every problem is returned, none is skipped (fail closed).
pub fn parse(src: &str) -> (Register, Vec<String>) {
    parse_with(src, false)
}

/// [`parse`] for the register at the MERGE BASE only: a base that still has `review_by` dates (the change that removes them is being
/// judged against it) is read with the dates ignored, so the base's entries can be compared. It is the one place a date is tolerated,
/// and the base is never judged for its own content. An entry of another kind that doesn't fit is left out, so the branch's entry of that name
/// counts as new: a `[[report_only]]` one is then refused when its check has findings, and nothing else of the base is compared here.
///
/// # Errors
/// The text is no TOML, or it has a `[[ratchet]]` that this reader doesn't know: a list is only compared with one that both sides have, so
/// without it the branch's could grow unseen.
pub fn parse_base(src: &str) -> Result<Register, String> {
    // Asked here too, because `parse_with` gives an empty register for it.
    src.parse::<toml::Table>().map_err(|e| format!("it is not valid TOML: {e}"))?;
    let (r, errors) = parse_with(src, true);
    let left_out: Vec<String> = errors.into_iter().filter(|e| e.starts_with("[[ratchet]]")).collect();
    if left_out.is_empty() { Ok(r) } else { Err(left_out.join("; ")) }
}

/// What each table of the register is written with; `None` where the names are the author's own (`[vars]`). A name that isn't here is read by
/// nobody, and a typing mistake (`[[ratchets]]`, `not_yett`) would take a rule away as quietly as deleting it does.
const NAMES: [(&str, Option<&[&str]>); 14] = [
    ("version", None),
    ("vars", None),
    ("docs", Some(&["include", "exclude"])),
    ("measurements", Some(&["files"])),
    ("harness", Some(&["name", "paths"])),
    ("not_gated", Some(ENTRY)),
    ("conditional", Some(ENTRY)),
    ("report_only", Some(ENTRY)),
    ("level", Some(ENTRY)),
    ("planned", Some(&["id", "adr", "reason", "owner", "since", "approved", "review_by"])),
    ("retired", Some(&["id", "commit", "moved_to"])),
    (
        "ignored",
        Some(&["path", "tests", "gate", "reason", "owner", "since", "approved", "review_by"]),
    ),
    (
        "ratchet",
        Some(&[
            "id",
            "app",
            "not_yet",
            "clippy_not_yet",
            "owner",
            "target",
            "blocks_tag",
            "approved",
        ]),
    ),
    ("defect", Some(&["path", "reason", "owner", "since", "approved", "review_by"])),
];

/// `review_by` is known only so that [`stamp`] can say why it has to go.
const ENTRY: &[&str] = &["id", "apps", "level", "reason", "owner", "since", "approved", "review_by"];

/// One error for each name of the register that nobody reads.
fn unknown_names(table: &toml::Table, errors: &mut Vec<String>) {
    let all = || {
        NAMES
            .into_iter()
            .chain([("register_growth", Some(&paddock_approvals::GrowthRecord::NAMES[..]))])
    };
    for (name, value) in table {
        let Some((_, known)) = all().find(|(known, _)| known == name) else {
            let known: Vec<&str> = all().map(|(name, _)| name).collect();
            errors.push(format!("docs/gates.toml: nobody reads {name}. The names are {}", known.join(", ")));
            continue;
        };
        let Some(known) = known else { continue };
        let entries = match value {
            toml::Value::Table(one) if matches!(name.as_str(), "docs" | "measurements") => vec![(format!("[{name}]"), one)],
            toml::Value::Array(all) => all
                .iter()
                .enumerate()
                .filter_map(|(i, e)| Some((format!("[[{name}]] #{}", i + 1), e.as_table()?)))
                .collect(),
            // Another form: its own reader says so.
            _ => Vec::new(),
        };
        for (at, entry) in entries {
            for wrong in entry.keys().filter(|k| !known.contains(&k.as_str())) {
                errors.push(format!("{at}: nobody reads {wrong}. The names are {}", known.join(", ")));
            }
        }
    }
}

fn parse_with(src: &str, lenient: bool) -> (Register, Vec<String>) {
    let mut errors = Vec::new();
    let mut r = Register::default();
    let table: toml::Table = match src.parse() {
        Ok(t) => t,
        Err(e) => return (r, vec![format!("docs/gates.toml is not valid TOML: {e}")]),
    };
    if table.get("version").and_then(|v| v.as_integer()) != Some(1) {
        errors.push("docs/gates.toml: version must be 1".into());
    }
    unknown_names(&table, &mut errors);
    if let Some(vars) = table_of(&table, "vars", &mut errors) {
        for (name, value) in vars {
            match value.as_str() {
                Some(value) => drop(r.vars.insert(name.clone(), value.to_string())),
                None => errors.push(format!("[vars]: {name} is no text")),
            }
        }
    }
    if let Some(d) = table_of(&table, "docs", &mut errors) {
        r.docs_include = strings(d, "include", "[docs]", &mut errors);
        r.docs_exclude = strings(d, "exclude", "[docs]", &mut errors);
    }
    if let Some(m) = table_of(&table, "measurements", &mut errors) {
        r.measurements = strings(m, "files", "[measurements]", &mut errors);
    }
    for h in tables(&table, "harness", &mut errors) {
        r.harness.push(Harness {
            name: text(h, "name").unwrap_or_default(),
            paths: strings(h, "paths", "[[harness]]", &mut errors),
        });
    }
    for (key, dst) in [("not_gated", 0), ("conditional", 1), ("report_only", 2), ("level", 3)] {
        for (i, e) in tables(&table, key, &mut errors).into_iter().enumerate() {
            let ctx = format!("[[{key}]] #{} ({})", i + 1, text(e, "id").unwrap_or_default());
            let Some(id) = text(e, "id") else {
                errors.push(format!("{ctx} lacks id"));
                continue;
            };
            let Some(st) = stamp(e, &ctx, lenient, &mut errors) else { continue };
            let entry = Entry {
                id,
                apps: strings(e, "apps", &ctx, &mut errors),
                level: text(e, "level"),
                stamp: st,
            };
            match dst {
                0 => r.not_gated.push(entry),
                1 => r.conditional.push(entry),
                2 => r.report_only.push(entry),
                _ => r.level.push(entry),
            }
        }
    }
    for (i, e) in tables(&table, "planned", &mut errors).into_iter().enumerate() {
        let ctx = format!("[[planned]] #{} ({})", i + 1, text(e, "id").unwrap_or_default());
        let (Some(id), Some(adr)) = (text(e, "id"), text(e, "adr")) else {
            errors.push(format!("{ctx} lacks id or adr"));
            continue;
        };
        let mut e2 = e.clone();
        e2.entry("reason".to_string())
            .or_insert_with(|| toml::Value::String(format!("planned by ADR {adr}")));
        if let Some(stamp) = stamp(&e2, &ctx, lenient, &mut errors) {
            r.planned.push(Planned { id, adr, stamp });
        }
    }
    for e in tables(&table, "retired", &mut errors) {
        r.retired.push(Retired {
            id: text(e, "id").unwrap_or_default(),
            commit: text(e, "commit").unwrap_or_default(),
            moved_to: text(e, "moved_to").unwrap_or_default(),
        });
    }
    for (i, e) in tables(&table, "ignored", &mut errors).into_iter().enumerate() {
        let path = text(e, "path").unwrap_or_default();
        let ctx = format!("[[ignored]] #{} ({path})", i + 1);
        let gate = match text(e, "gate").as_deref() {
            Some("not-gated") => Gate::NotGated,
            Some("measurement") => Gate::Measurement,
            Some(g) if g.starts_with("job:") => Gate::Job(g[4..].to_string()),
            Some(g) if g.starts_with("harness:") => Gate::Harness(g[8..].to_string()),
            Some(g) if g.starts_with("tool:") => Gate::Tool(g[5..].to_string()),
            other => {
                errors.push(format!(
                    "{ctx}: gate = {other:?} must be not-gated, measurement, job:<workflow>#<job>, harness:<name> or tool:<name>"
                ));
                continue;
            }
        };
        let tests = strings(e, "tests", &ctx, &mut errors);
        if tests.is_empty() {
            errors.push(format!("{ctx} lists no tests"));
            continue;
        }
        if let Some(stamp) = stamp(e, &ctx, lenient, &mut errors) {
            r.ignored.push(IgnoredEntry { path, tests, gate, stamp });
        }
    }
    for (i, e) in tables(&table, "ratchet", &mut errors).into_iter().enumerate() {
        let ctx = format!(
            "[[ratchet]] #{} ({} {})",
            i + 1,
            text(e, "id").unwrap_or_default(),
            text(e, "app").unwrap_or_default()
        );
        let (Some(id), Some(app), Some(owner), Some(target)) = (text(e, "id"), text(e, "app"), text(e, "owner"), text(e, "target")) else {
            errors.push(format!("{ctx} lacks id, app, owner or target"));
            continue;
        };
        let blocks_tag = text(e, "blocks_tag").unwrap_or_default();
        if !blocks_tag.is_empty() && blocks_tag != REPORT_ONLY {
            errors.push(format!(
                "{ctx} has blocks_tag = \"{blocks_tag}\": the only value is \"{REPORT_ONLY}\" (omit the key for a ratchet that refuses the tag)"
            ));
            continue;
        }
        r.ratchet.push(Ratchet {
            id,
            app,
            not_yet: strings(e, "not_yet", &ctx, &mut errors),
            clippy_not_yet: strings(e, "clippy_not_yet", &ctx, &mut errors),
            owner,
            target,
            blocks_tag,
        });
    }
    for (i, e) in tables(&table, "defect", &mut errors).into_iter().enumerate() {
        let path = text(e, "path").unwrap_or_default();
        let ctx = format!("[[defect]] #{} ({path})", i + 1);
        if let Some(stamp) = stamp(e, &ctx, lenient, &mut errors) {
            r.defects.push(Defect { path, stamp });
        }
    }
    // Its entries are read by `paddock_approvals` alone; a form that it doesn't know is an error here, as for every other table.
    tables(&table, "register_growth", &mut errors);
    (r, errors)
}

/// A problem with the register itself, for a finding.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    /// What is wrong.
    pub message: String,
    /// The next step.
    pub fix: String,
}

/// What a check found on the real tree, for [`land_at_zero`] (user decision 375, 2026-12-11, rule 118).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Count {
    /// It ran and reported this many findings (errors and warnings, after waivers).
    Findings(usize),
    /// The id names no check of either host (a report-only register or port): nothing to count.
    NotACheck,
    /// It could not be run; never a pass (ER-33).
    NotMeasured(String),
}

/// The ids of the `[[report_only]]` entries `r` has and the base register lacks (by the entry's own key), in register order. With no
/// base register nothing is new: the base unreadable is judged elsewhere, and running every old check here would cost minutes.
pub fn new_report_only_ids(r: &Register, base: Option<&Register>) -> Vec<String> {
    let Some(base) = base else { return Vec::new() };
    let have: BTreeSet<String> = base.report_only.iter().map(entry_key).collect();
    r.report_only
        .iter()
        .filter(|e| !have.contains(&entry_key(e)))
        .map(|e| e.id.clone())
        .collect()
}

/// Rule 118 (user decision 375, 2026-12-11): C172, C176/C177, C179 and C174/C175 each reached the end of their report-only
/// phase with their findings untouched. A `[[report_only]]` entry the base register lacks is refused when its check has findings on the real
/// tree: report-only stays allowed with none (ER-41's first green run), and the fixes land in the same branch or before it. `counts` holds
/// what [`new_report_only_ids`] named, run by the one reader of check findings; an id with no count is not judged here, and one that could
/// not be measured is refused (ER-33).
pub fn land_at_zero(r: &Register, base: Option<&Register>, counts: &BTreeMap<String, Count>) -> Vec<Problem> {
    unproven_report_only(r, base, counts).into_iter().map(|(_, p)| p).collect()
}

/// [`land_at_zero`] with the key that the user's approval names; `None` for one that could not be counted, which nobody can approve.
fn unproven_report_only(r: &Register, base: Option<&Register>, counts: &BTreeMap<String, Count>) -> Vec<(Option<String>, Problem)> {
    new_report_only_ids(r, base)
        .into_iter()
        .filter_map(|id| {
            let count = counts.get(&id)?;
            let message = match count {
                Count::Findings(0) | Count::NotACheck => return None,
                Count::Findings(n) => format!(
                    "[[report_only]] {id}: a new check lands with zero findings on the real tree, and {id} reports {n} (rule 118)"
                ),
                Count::NotMeasured(why) => format!(
                    "[[report_only]] {id}: its findings on the real tree could not be counted ({why}), so it cannot be shown to land at zero (rule 118)"
                ),
            };
            let problem = Problem {
                message,
                fix: format!("Fix the {id} findings in this branch (or land the fixes first), then add the entry; or add the check as mode gate with no entry when it has none."),
            };
            Some((matches!(count, Count::Findings(_)).then(|| format!("report_only {id}")), problem))
        })
        .collect()
}

/// One version of the register in the history: the commit, its trailers and the register text.
#[derive(Debug, Clone)]
pub struct Version {
    /// The commit id.
    pub sha: String,
    /// The trailers of the message, as git's own parser gives them (`%(trailers:only,unfold)`, ER-42); for a merge or for HEAD those of
    /// every commit it brings in.
    pub trailers: String,
    /// The register text at that commit.
    pub text: String,
}

/// Each ratchet's target release and `blocks_tag`, keyed `<id> <app>`.
fn ratchet_state(r: &Register) -> BTreeMap<String, (String, String)> {
    r.ratchet
        .iter()
        .map(|x| (format!("{} {}", x.id, x.app), (x.target.clone(), x.blocks_tag.clone())))
        .collect()
}

/// The trailer key that approves a move of a ratchet's target or its `blocks_tag` (the name is kept from the date days).
const GATES_DATE: &str = "Gates-date";

/// Ratchet history (§3.2): a change of a ratchet's target or of its `blocks_tag` between two versions needs the user's
/// `Gates-date:` trailer in the commit that made it. `versions` are oldest first. A version that can't be compared ([`parse_base`]) is passed
/// over, because history can't be repaired: what it moved is seen at the next one, whose trailers and its own count together.
pub fn ratchet_history(versions: &[Version]) -> Vec<Problem> {
    ratchet_history_by_commit(versions).into_iter().map(|(_, p)| p).collect()
}

/// [`ratchet_history`] with the commit each problem is about, as its full sha: a reader that wants the commits of the problems (a test) reads
/// it here and never from the problem's text (ER-42).
pub fn ratchet_history_by_commit(versions: &[Version]) -> Vec<(String, Problem)> {
    let mut out = Vec::new();
    let mut prev_state: Option<BTreeMap<String, (String, String)>> = None;
    let mut passed_over = String::new();
    for v in versions {
        // conformance: dropped-error — the next version is compared with the one before this
        let Ok(r) = parse_base(&v.text) else {
            passed_over.push_str(&v.trailers);
            passed_over.push('\n');
            continue;
        };
        let trailers = std::mem::take(&mut passed_over) + &v.trailers;
        let now_state = ratchet_state(&r);
        if let Some(before) = &prev_state {
            for (k, (target, blocks)) in &now_state {
                let Some((old_target, old_blocks)) = before.get(k) else { continue };
                let mut wants = Vec::new();
                if old_target != target {
                    wants.push((
                        format!("moved the target of [[ratchet]] {k} from {old_target} to {target}"),
                        format!("{k} {old_target} -> {target}"),
                    ));
                }
                if old_blocks != blocks && blocks == REPORT_ONLY {
                    let was = if old_blocks.is_empty() { "blocking" } else { old_blocks.as_str() };
                    wants.push((
                        format!("made [[ratchet]] {k} report-only (it was {was})"),
                        format!("{k} blocks_tag {was} -> {REPORT_ONLY}"),
                    ));
                }
                for (what, move_) in wants {
                    // The user alone approves a ratchet's move; the one judge is `paddock_approvals` (user decision 125).
                    let line = format!("{GATES_DATE}: {move_}; approved: user");
                    let verdict = date_move_claim(&trailers, GATES_DATE, &move_).verdict("approved", Approver::User, line.clone());
                    if verdict != Verdict::Approved {
                        out.push((
                            v.sha.clone(),
                            Problem {
                                message: format!("commit {} {what} without a `{line}` trailer", short(&v.sha)),
                                fix:
                                    "Make the change in a commit whose message carries the trailer (approved by the user), or put it back."
                                        .into(),
                            },
                        ));
                    }
                }
            }
        }
        prev_state = Some(now_state);
    }
    out
}

/// The register key of an entry ([`dated`]'s: its id, with its apps when it names some).
fn entry_key(e: &Entry) -> String {
    if e.apps.is_empty() {
        e.id.clone()
    } else {
        format!("{} [{}]", e.id, e.apps.join(","))
    }
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(9)]
}

/// The ratchet rule (§3.2): a list may only shrink against the register at the base. Also the release refusal: a tag of the
/// target release or a later one of the same app is refused while the list is not empty.
pub fn check_ratchets(r: &Register, base: Option<&Register>, release_tag: Option<&str>) -> Vec<Problem> {
    let mut out: Vec<Problem> = ratchet_growth(r, base).into_iter().map(|(_, p)| p).collect();
    if let Some(tag) = release_tag {
        out.extend(ratchet_release_problems(r, tag));
    }
    out
}

/// What the register got that only shrinks: a member or a path of a ratchet, a report-only entry whose check has findings. `records` are the
/// user's approvals of growth that this branch brings; one for `C100` that names exactly these keys lets them in. It is the one way for the
/// undo of a landing as well, because undoing the rest without these entries would leave a check red.
pub fn growth(
    r: &Register,
    base: Option<&Register>,
    counts: &BTreeMap<String, Count>,
    records: &[paddock_approvals::GrowthRecord],
) -> Vec<Problem> {
    let (known, mut out): (Vec<_>, Vec<_>) = unproven_report_only(r, base, counts)
        .into_iter()
        .partition(|(key, _)| key.is_some());
    let mut grown: Vec<(String, Problem)> = known.into_iter().filter_map(|(key, p)| Some((key?, p))).collect();
    grown.extend(ratchet_growth(r, base));
    let keys: Vec<String> = grown.iter().map(|(key, _)| key.clone()).collect();
    match paddock_approvals::judge_growth(records, "C100", &keys) {
        Verdict::Approved => {}
        Verdict::Stale { why } => out.push((
            None,
            Problem {
                message: format!("stale growth approval: {why}"),
                fix: "Remove the [[register_growth]] entry for C100.".into(),
            },
        )),
        Verdict::Missing { .. } | Verdict::Mismatch { .. } => out.extend(grown.into_iter().map(|(_, mut p)| {
            p.fix.push_str(&format!(
                " If undoing a landing brings it back, the user decides and records it in docs/gates.toml: {}.",
                paddock_approvals::growth_line("C100", &keys)
            ));
            (None, p)
        })),
    }
    out.into_iter().map(|(_, p)| p).collect()
}

/// What each ratchet's lists have more than at the base, with the key that the user's approval names.
fn ratchet_growth(r: &Register, base: Option<&Register>) -> Vec<(String, Problem)> {
    let mut out = Vec::new();
    for rt in &r.ratchet {
        if let Some(b) = base.and_then(|b| b.ratchet.iter().find(|x| x.id == rt.id && x.app == rt.app)) {
            let before: BTreeSet<&String> = b.not_yet.iter().collect();
            for m in rt.not_yet.iter().filter(|m| !before.contains(m)) {
                let problem = Problem {
                    message: format!(
                        "[[ratchet]] {} {}: `{m}` was added to not_yet (the list may only shrink)",
                        rt.id, rt.app
                    ),
                    fix: "A new member opts in from its first commit; remove it from not_yet.".into(),
                };
                out.push((format!("not_yet {} {} {m}", rt.id, rt.app), problem));
            }
            let before_paths: BTreeSet<&String> = b.clippy_not_yet.iter().collect();
            for p in rt.clippy_not_yet.iter().filter(|p| !before_paths.contains(p)) {
                let problem = Problem {
                    message: format!(
                        "[[ratchet]] {} {}: clippy path `{p}` was added to clippy_not_yet (the list may only shrink)",
                        rt.id, rt.app
                    ),
                    fix: "Add the path to the app's clippy.toml and justify its call sites instead.".into(),
                };
                out.push((format!("clippy_not_yet {} {} {p}", rt.id, rt.app), problem));
            }
        }
    }
    out
}

/// Splits a release tag `debrief-v1.2.0-rc.1` into the app and the numeric core of its version (`[1, 2, 0]`); `None` when it has no
/// `<app>-v<numbers>` shape. A pre-release suffix (`-rc.1`, `+build`) is dropped: a pre-release of a release counts as that release.
fn parse_tag(tag: &str) -> Option<(String, Vec<u64>)> {
    let (app, v) = tag.rsplit_once("-v")?;
    let core = v.split(['-', '+']).next()?;
    let nums = core.split('.').map(|p| p.parse().ok()).collect::<Option<Vec<u64>>>()?;
    (!app.is_empty() && !nums.is_empty()).then(|| (app.to_string(), nums))
}

/// The problems a release tag has with the ratchets of its app: a tag of the target release or a later one is refused while a list
/// is not empty, and a tag or target that cannot be read is refused (fail closed). Other apps' ratchets are not looked at.
fn ratchet_release_problems(r: &Register, tag: &str) -> Vec<Problem> {
    ratchet_release_findings(r, tag)
        .into_iter()
        .filter_map(|(p, report_only)| (!report_only).then_some(p))
        .collect()
}

/// The findings a release tag has with the open lists of its app's ratchets, each with whether its ratchet is report-only (listed,
/// never refusing the tag). Unreadable tags and targets are always blocking.
fn ratchet_release_findings(r: &Register, tag: &str) -> Vec<(Problem, bool)> {
    let mut out = Vec::new();
    let Some((app, version)) = parse_tag(tag) else {
        return vec![(
            Problem {
                message: format!(
                    "tag {tag} is refused: it is not of the form <app>-v<major>.<minor>.<patch>, so it cannot be compared with a ratchet's target"
                ),
                fix: "Tag as <app>-vX.Y.Z (a pre-release suffix such as -rc.1 is allowed).".into(),
            },
            false,
        )];
    };
    for rt in r.ratchet.iter().filter(|rt| rt.app == app) {
        let Some((_, target)) = parse_tag(&rt.target) else {
            out.push((
                Problem {
                    message: format!(
                        "tag {tag} is refused: [[ratchet]] {} {} has a target `{}` that is not <app>-vX.Y.Z",
                        rt.id, rt.app, rt.target
                    ),
                    fix: "Fix the target in docs/gates.toml.".into(),
                },
                false,
            ));
            continue;
        };
        let open = !rt.not_yet.is_empty() || !rt.clippy_not_yet.is_empty();
        if open && version >= target {
            let mut left = rt.not_yet.clone();
            left.extend(rt.clippy_not_yet.iter().map(|p| format!("clippy path {p}")));
            let report_only = rt.blocks_tag == REPORT_ONLY;
            out.push((
                Problem {
                    message: format!(
                        "tag {tag} {}: [[ratchet]] {} {} still lists {} entries (target {}): {}",
                        if report_only {
                            "is not refused (report-only)"
                        } else {
                            "is refused"
                        },
                        rt.id,
                        rt.app,
                        left.len(),
                        rt.target,
                        left.join(", ")
                    ),
                    fix: "Opt the remaining members in (each clippy-clean under the preset) and clean up the listed clippy paths.".into(),
                },
                report_only,
            ));
        }
    }
    out
}

/// The open lists of the tag's app's report-only ratchets, as messages that do not refuse the tag (ADR 0060 amendment 2026-11-12).
pub fn release_reports(register: Option<&str>, tag: &str) -> Vec<String> {
    let Some(text) = register else { return Vec::new() };
    let (reg, errors) = parse(text);
    if !errors.is_empty() {
        return Vec::new();
    }
    ratchet_release_findings(&reg, tag)
        .into_iter()
        .filter_map(|(p, report_only)| report_only.then(|| format!("{} Fix: {}", p.message, p.fix)))
        .collect()
}

/// Whether the release tag is refused, from the register text and the register at the base (ADR 0060 3.2): by the ratchets of the
/// tag's app. A gap of another app or a docs finding never refuses a release (ER-31). Returns the reasons it is refused; empty means
/// the tag may be made.
pub fn release_refusals(register: Option<&str>, base: Result<&str, &str>, tag: &str) -> Vec<String> {
    let line = |p: Problem| format!("{} Fix: {}", p.message, p.fix);
    let Some(text) = register else {
        return vec![format!(
            "tag {tag} is refused: docs/gates.toml could not be read. Fix: restore the register."
        )];
    };
    let (reg, errors) = parse(text);
    if !errors.is_empty() {
        return errors
            .into_iter()
            .map(|e| format!("tag {tag} is refused: the register does not parse: {e}. Fix: repair docs/gates.toml."))
            .collect();
    }
    let app = parse_tag(tag).map(|(a, _)| a);
    let mut refusals: Vec<String> = Vec::new();
    let Some(app) = app else {
        refusals.extend(ratchet_release_problems(&reg, tag).into_iter().map(line));
        return refusals;
    };
    let mine = Register {
        ratchet: reg.ratchet.iter().filter(|r| r.app == app).cloned().collect(),
        ..Register::default()
    };
    if mine.ratchet.is_empty() {
        return refusals;
    }
    let read = base
        .map_err(|why| (why.to_string(), "Fetch the full history (fetch-depth: 0)."))
        .and_then(|text| parse_base(text).map_err(|why| (why, BASE_FIX)));
    let base_reg = match read {
        Ok(base) => base,
        Err((why, fix)) => {
            refusals.push(format!(
                "tag {tag} is refused: not measured, the register at the base revision could not be read, so a ratchet list cannot be compared: {why}. Fix: {fix}"
            ));
            return refusals;
        }
    };
    let mut out = check_ratchets(&mine, Some(&base_reg), None);
    out.extend(ratchet_release_problems(&mine, tag));
    refusals.extend(out.into_iter().map(line));
    refusals
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"
version = 1
[docs]
include = ["AGENTS.md"]
exclude = ["docs/adr/**"]

[[harness]]
name = "vm-smoke"
paths = ["scripts/vm-smoke/**"]

[[not_gated]]
id = "C13"
apps = ["dyno"]
reason = "missing disallowed-methods"
owner = "ADR 0060 WP-4"
since = 2026-11-08
approved = "coordinator"

[[ignored]]
path = "apps/dyno/crates/dyno-agent/tests/helper_wiring.rs"
tests = ["a", "b"]
gate = "not-gated"
reason = "red until WP-INT"
owner = "Dyno WP-INT"
since = 2026-11-08
approved = "coordinator"

[[ratchet]]
id = "C13"
app = "debrief"
not_yet = ["xtask", "examples/x"]
owner = "DBR-LINT"
target = "debrief-v1.3.0"
approved = "user"
"#;

    #[test]
    fn a_good_register_parses_and_a_bad_one_names_every_problem() {
        let (r, errs) = parse(GOOD);
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!((r.not_gated.len(), r.ignored.len(), r.ratchet.len(), r.harness.len()), (1, 1, 1, 1));
        let bad = GOOD.replace("owner = \"ADR 0060 WP-4\"\n", "");
        let (_, errs) = parse(&bad);
        assert!(errs.iter().any(|e| e.contains("lacks owner")), "{errs:?}");
        // The approvals are not this reader's: a register that lacks `approved` still parses whole (`paddock_approvals` judges it).
        let (r, errs) = parse(
            &GOOD
                .replace("approved = \"user\"\n", "")
                .replace("approved = \"coordinator\"\n", ""),
        );
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!((r.not_gated.len(), r.ignored.len(), r.ratchet.len()), (1, 1, 1));
        assert!(parse("not = toml = at all").1[0].contains("not valid TOML"));
        assert!(parse("version = 2").1[0].contains("version must be 1"));
    }

    fn report_only(id: &str, apps: &str, since: &str) -> String {
        format!(
            "version = 1\n\n[[report_only]]\nid = \"{id}\"\n{apps}reason = \"r\"\nowner = \"o\"\nsince = {since}\napproved = \"user\"\n"
        )
    }

    /// Rule 118 (user decision 375): a new report-only entry with findings on the real tree is refused; the positive
    /// controls are the same entry with zero findings, the same entry already on the base, and an id that is no check.
    #[test]
    fn a_new_report_only_entry_with_findings_is_refused_and_the_same_entry_at_zero_or_on_the_base_is_not() {
        let with = |ids: &[&str]| {
            let text: String = ids
                .iter()
                .map(|id| report_only(id, "", "2026-12-11").trim_start_matches("version = 1\n").to_string())
                .collect();
            parse(&format!("version = 1\n{text}")).0
        };
        let base = with(&["C100"]);
        let new = with(&["C100", "C900"]);
        let counts = |n: Count| BTreeMap::from([("C900".to_string(), n)]);
        assert_eq!(
            new_report_only_ids(&new, Some(&base)),
            vec!["C900".to_string()],
            "only the entry the base lacks is new"
        );
        let refused = land_at_zero(&new, Some(&base), &counts(Count::Findings(3)));
        assert_eq!(refused.len(), 1);
        assert!(
            refused[0].message.contains("C900") && refused[0].message.contains('3'),
            "{}",
            refused[0].message
        );
        // Positive controls: zero findings lands (ER-41's first green run), a check that never ran is refused (ER-33), a non-check is
        // not judged, and an entry the base already had is not new however many findings its check has.
        assert!(land_at_zero(&new, Some(&base), &counts(Count::Findings(0))).is_empty());
        assert_eq!(
            land_at_zero(&new, Some(&base), &counts(Count::NotMeasured("node missing".into()))).len(),
            1
        );
        assert!(land_at_zero(&new, Some(&base), &counts(Count::NotACheck)).is_empty());
        let old = BTreeMap::from([("C100".to_string(), Count::Findings(9))]);
        assert!(
            land_at_zero(&new, Some(&base), &old).is_empty(),
            "an entry that existed on the base is not judged"
        );
        // No base register: nothing is new (the unreadable base is judged elsewhere), so nothing is run or refused.
        assert!(new_report_only_ids(&new, None).is_empty());
    }

    /// A version whose commit message is `message`: its trailers are the `Gates-date:` lines after the subject, as git's own parser
    /// gives them for these simple messages (the real parser, prose and subject included, is exercised in `edge.rs`).
    fn version(sha: &str, message: &str, text: &str) -> Version {
        Version {
            sha: sha.into(),
            trailers: message
                .lines()
                .skip(1)
                .filter(|l| l.starts_with("Gates-date: "))
                .collect::<Vec<_>>()
                .join("\n"),
            text: text.into(),
        }
    }

    /// Undoing a landing that opted a member in, or made a check blocking, brings such an entry back: the user's record lets exactly it in.
    #[test]
    fn what_grows_in_the_register_has_one_way_in_the_users_record() {
        let base = parse(GOOD).0;
        let more = GOOD.replace("[\"xtask\", \"examples/x\"]", "[\"xtask\", \"examples/x\", \"newcrate\"]");
        let entry = report_only("C900", "", "2026-12-11")
            .trim_start_matches("version = 1\n")
            .to_string();
        let now = parse(&format!("{more}{entry}")).0;
        let counts = |n: Count| BTreeMap::from([("C900".to_string(), n)]);
        let findings = || counts(Count::Findings(3));
        let app = &now.ratchet[0].app;
        let keys = [
            "report_only C900".to_string(),
            format!("not_yet {} {app} newcrate", now.ratchet[0].id),
        ];
        let record = |keys: &[String]| {
            let line = paddock_approvals::growth_line("C100", keys).replace("<day>", "2026-12-29");
            let toml = format!("version = 1\n{}\n", line.replacen("]] ", "]]\n", 1).replace(", ", "\n"));
            paddock_approvals::parse_gates(&toml).unwrap().growth
        };
        let refused = growth(&now, Some(&base), &findings(), &[]);
        assert_eq!(refused.len(), 2, "{refused:?}");
        let line = paddock_approvals::growth_line("C100", &keys);
        assert!(refused.iter().all(|p| p.fix.contains(&line)), "{refused:?}");
        assert!(growth(&now, Some(&base), &findings(), &record(&keys)).is_empty());
        assert_eq!(
            growth(&now, Some(&base), &findings(), &record(&keys[..1])).len(),
            2,
            "it names something else"
        );
        let unknown = growth(
            &now,
            Some(&base),
            &counts(Count::NotMeasured("no node".into())),
            &record(&keys[1..]),
        );
        assert_eq!(unknown.len(), 1, "nobody approves what was not counted: {unknown:?}");
        let stale = growth(&base, Some(&base), &findings(), &record(&keys));
        assert!(stale.len() == 1 && stale[0].message.contains("stale"), "{stale:?}");
        assert!(growth(&base, Some(&base), &findings(), &[]).is_empty());
    }

    #[test]
    fn ratchets_only_shrink_and_block_the_target_release() {
        let (base, _) = parse(GOOD);
        let grown = GOOD.replace("[\"xtask\", \"examples/x\"]", "[\"xtask\", \"examples/x\", \"newcrate\"]");
        let (now, _) = parse(&grown);
        assert!(check_ratchets(&now, Some(&base), None)[0].message.contains("`newcrate` was added"));
        let with_path = GOOD.replace("not_yet = [", "clippy_not_yet = [\"std::env::temp_dir\"]\nnot_yet = [");
        let (base_c, _) = parse(&with_path);
        let more = with_path.replace("[\"std::env::temp_dir\"]", "[\"std::env::temp_dir\", \"reqwest::Client::new\"]");
        assert!(
            check_ratchets(&parse(&more).0, Some(&base_c), None)[0]
                .message
                .contains("clippy path `reqwest::Client::new` was added")
        );
        assert!(check_ratchets(&base_c, Some(&base_c), None).is_empty());
        let shrunk = GOOD.replace("[\"xtask\", \"examples/x\"]", "[\"xtask\"]");
        assert!(check_ratchets(&parse(&shrunk).0, Some(&base), None).is_empty());
        // the tag of the target release (or a later one) is refused while the list is not empty
        assert!(
            check_ratchets(&base, None, Some("debrief-v1.3.0"))[0]
                .message
                .contains("is refused")
        );
        assert!(!check_ratchets(&base, None, Some("debrief-v1.4.2")).is_empty());
        assert!(check_ratchets(&base, None, Some("debrief-v1.2.9")).is_empty());
        assert!(check_ratchets(&base, None, Some("dyno-v9.0.0")).is_empty());
        // the clippy list alone also keeps the tag refused
        let clippy_only = GOOD.replace(
            "not_yet = [\"xtask\", \"examples/x\"]",
            "not_yet = []\nclippy_not_yet = [\"std::env::temp_dir\"]",
        );
        assert!(!check_ratchets(&parse(&clippy_only).0, None, Some("debrief-v1.3.0")).is_empty());
        let empty = GOOD.replace("[\"xtask\", \"examples/x\"]", "[]");
        assert!(check_ratchets(&parse(&empty).0, None, Some("debrief-v1.3.0")).is_empty());
    }

    /// User decision 526: an entry without a date is accepted, one that still has a `review_by` is refused with a message that says
    /// what to remove, and a long-open report-only entry is neither a problem nor a warning (there is no clock in this module).
    #[test]
    fn an_entry_without_a_date_is_accepted_and_one_with_a_review_by_is_refused() {
        let (r, errs) = parse(&report_only("C900", "", "2025-01-01"));
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(r.report_only.len(), 1, "open since 2025 and still fine: nothing expires");
        let dated = report_only("C900", "", "2026-12-01").replace("approved", "review_by = 2027-01-01\napproved");
        let (r, errs) = parse(&dated);
        assert!(r.report_only.is_empty(), "the dated entry is not taken");
        assert!(
            errs.len() == 1 && errs[0].contains("review_by") && errs[0].contains("decision 526"),
            "{errs:?}"
        );
        // positive control for the other kinds: a dated not_gated, planned and ignored entry is refused too
        for (kind, extra) in [("not_gated", ""), ("conditional", ""), ("level", "level = \"main\"\n")] {
            let t = format!(
                "version = 1\n[[{kind}]]\nid = \"C1\"\n{extra}reason = \"r\"\nowner = \"o\"\nsince = 2026-12-01\nreview_by = 2027-01-01\n"
            );
            assert!(parse(&t).1.iter().any(|e| e.contains("review_by")), "{kind}");
        }
    }

    /// The shrink-only rule still catches growth with no dates in the register.
    #[test]
    fn a_ratchet_list_still_cannot_grow_without_dates() {
        let (base, _) = parse(GOOD);
        let grown = GOOD.replace("[\"xtask\", \"examples/x\"]", "[\"xtask\", \"examples/x\", \"newcrate\"]");
        assert!(!check_ratchets(&parse(&grown).0, Some(&base), None).is_empty());
    }

    /// The merge base still has the dates (this change removes them): read for comparison, so no entry of it looks new (rule 118), while a
    /// register of the branch itself is refused for the same dates.
    #[test]
    fn a_base_with_dates_is_read_for_comparison_and_the_branch_with_dates_is_refused() {
        let dated = report_only("C900", "", "2026-12-01").replace("approved", "review_by = 2027-01-01\napproved");
        let base = parse_base(&dated).unwrap();
        let now = parse(&report_only("C900", "", "2026-12-01")).0;
        assert!(
            new_report_only_ids(&now, Some(&base)).is_empty(),
            "the entry is on the base: not new"
        );
        assert!(!parse(&dated).1.is_empty(), "the branch's own register with a date is refused");
    }

    const RATCHET: &str = r#"
version = 1
[[not_gated]]
id = "C99"
reason = "r"
owner = "o"
since = 2026-01-01
approved = "coordinator"

[[ratchet]]
id = "C13"
app = "debrief"
not_yet = ["xtask", "crates/a"]
clippy_not_yet = ["std::env::temp_dir"]
owner = "Debrief 1.2"
target = "debrief-v1.2.0"
approved = "user"
"#;

    #[test]
    fn a_tag_is_refused_only_by_the_ratchets_of_its_app() {
        // an unrelated entry that expired long ago does not refuse a patch tag below the target
        assert!(release_refusals(Some(RATCHET), Ok(RATCHET), "debrief-v1.1.5").is_empty());
        // another app's tag is not looked at
        assert!(release_refusals(Some(RATCHET), Err("no base"), "dyno-v9.0.0").is_empty());
        // the target release and later ones are refused while a list is not empty, naming what is left
        for tag in ["debrief-v1.2.0", "debrief-v1.2.0-rc.1", "debrief-v1.2.1", "debrief-v2.0.0"] {
            let r = release_refusals(Some(RATCHET), Ok(RATCHET), tag);
            assert_eq!(r.len(), 1, "{tag}: {r:?}");
            assert!(
                r[0].contains("xtask") && r[0].contains("crates/a") && r[0].contains("clippy path std::env::temp_dir"),
                "{r:?}"
            );
        }
        // good: both lists empty
        let empty = RATCHET
            .replace("not_yet = [\"xtask\", \"crates/a\"]", "not_yet = []")
            .replace("clippy_not_yet = [\"std::env::temp_dir\"]", "clippy_not_yet = []");
        assert!(release_refusals(Some(&empty), Ok(RATCHET), "debrief-v1.2.0").is_empty());
    }

    #[test]
    fn a_report_only_ratchet_lists_its_open_lists_and_never_refuses_the_tag() {
        let report_only = RATCHET.replace(
            "target = \"debrief-v1.2.0\"\n",
            "target = \"debrief-v1.2.0\"\nblocks_tag = \"report-only\"\n",
        );
        for tag in ["debrief-v1.2.0", "debrief-v1.2.1", "debrief-v2.0.0"] {
            assert!(release_refusals(Some(&report_only), Ok(&report_only), tag).is_empty(), "{tag}");
            let rep = release_reports(Some(&report_only), tag);
            assert_eq!(rep.len(), 1, "{tag}: {rep:?}");
            assert!(rep[0].contains("report-only") && rep[0].contains("xtask"), "{rep:?}");
        }
        // below the target nothing is reported; without the value the tag is still refused and nothing is only reported
        assert!(release_reports(Some(&report_only), "debrief-v1.1.5").is_empty());
        assert!(!release_refusals(Some(RATCHET), Ok(RATCHET), "debrief-v1.2.0").is_empty());
        assert!(release_reports(Some(RATCHET), "debrief-v1.2.0").is_empty());
    }

    #[test]
    fn a_ratchet_target_moves_with_the_trailer_the_adr_names_and_not_without_it() {
        let moved = RATCHET.replace("debrief-v1.2.0", "debrief-v1.3.0");
        let bad = ratchet_history(&[version("a1", "feat: add", RATCHET), version("b2", "fix: later", &moved)]);
        assert!(
            bad.iter().any(|p| p.message.contains("target of [[ratchet]] C13 debrief")
                && p.message
                    .contains("without a `Gates-date: C13 debrief debrief-v1.2.0 -> debrief-v1.3.0; approved: user`")),
            "{bad:?}"
        );
        let ok = ratchet_history(&[
            version("a1", "feat: add", RATCHET),
            version(
                "b2",
                "fix: later\n\nGates-date: C13 debrief debrief-v1.2.0 -> debrief-v1.3.0; approved: user",
                &moved,
            ),
        ]);
        assert!(ok.is_empty(), "{ok:?}");
        // the coordinator cannot approve a target move
        let coord = ratchet_history(&[
            version("a1", "feat: add", RATCHET),
            version(
                "b2",
                "x\n\nGates-date: C13 debrief debrief-v1.2.0 -> debrief-v1.3.0; approved: coordinator",
                &moved,
            ),
        ]);
        assert!(!coord.is_empty());
        // the base comparison alone no longer rejects the move
        let (base, _) = parse(RATCHET);
        assert!(check_ratchets(&parse(&moved).0, Some(&base), None).is_empty());
    }

    #[test]
    fn making_a_ratchet_report_only_needs_the_users_trailer() {
        let report_only = RATCHET.replace(
            "target = \"debrief-v1.2.0\"\n",
            "target = \"debrief-v1.2.0\"\nblocks_tag = \"report-only\"\n",
        );
        let bad = ratchet_history(&[version("a1", "feat: add", RATCHET), version("b2", "fix: defer", &report_only)]);
        assert!(
            bad.iter().any(|p| p.message.contains("made [[ratchet]] C13 debrief report-only")),
            "{bad:?}"
        );
        let ok = ratchet_history(&[
            version("a1", "feat: add", RATCHET),
            version(
                "b2",
                "fix: defer\n\nGates-date: C13 debrief blocks_tag blocking -> report-only; approved: user",
                &report_only,
            ),
        ]);
        assert!(ok.is_empty(), "{ok:?}");
        // reporting that a ratchet blocks again needs nothing
        let back = ratchet_history(&[version("a1", "feat: add", &report_only), version("b2", "fix: undo", RATCHET)]);
        assert!(back.is_empty(), "{back:?}");
    }

    #[test]
    fn a_trailer_counts_only_with_its_exact_move_and_a_whole_approver_word() {
        let moved = RATCHET.replace("debrief-v1.2.0", "debrief-v1.3.0");
        let t = "Gates-date: C13 debrief debrief-v1.2.0 -> debrief-v1.3.0; approved: user";
        let flagged = |msg: &str| !ratchet_history(&[version("a1", "feat: add", RATCHET), version("b2", msg, &moved)]).is_empty();
        assert!(!flagged(&format!("fix: move\n\nwhy\n\n{t}")));
        assert!(flagged(&format!("fix: move\n\n{t} and more")), "text after the approver");
        assert!(flagged(&format!("fix: move\n\n{t}x")), "text after the approver");
        // another app's ratchet of the same id does not share the trailer
        let other = t.replace("C13 debrief ", "C13 dyno ");
        assert!(flagged(&format!("fix: move\n\n{other}")));
    }

    #[test]
    fn a_blocks_tag_typo_is_a_register_error() {
        let typo = RATCHET.replace(
            "target = \"debrief-v1.2.0\"\n",
            "target = \"debrief-v1.2.0\"\nblocks_tag = \"report_only\"\n",
        );
        let (_, errs) = parse(&typo);
        assert!(
            errs.iter().any(|e| e.contains("blocks_tag") && e.contains("report_only")),
            "{errs:?}"
        );
        let good = RATCHET.replace(
            "target = \"debrief-v1.2.0\"\n",
            "target = \"debrief-v1.2.0\"\nblocks_tag = \"report-only\"\n",
        );
        assert!(parse(&good).1.is_empty());
    }

    /// The approvals have a reader of their own ([`paddock_approvals::parse_gates`]): what it can't read, this one refuses too.
    #[test]
    fn a_form_that_the_approvals_do_not_know_is_an_error_here_too() {
        let names = paddock_approvals::ENTRY_TABLES.iter().map(|(name, _)| *name);
        for name in names.chain(["register_growth"]) {
            for form in [format!("{name} = 3"), format!("{name} = [3]"), format!("[{name}]\nid = \"C1\"")] {
                let text = format!("version = 1\n{form}\n");
                assert!(paddock_approvals::parse_gates(&text).is_err(), "{form}");
                let errors = parse(&text).1;
                assert!(
                    errors.len() == 1 && errors[0].starts_with(&format!("[[{name}]]")),
                    "{form}: {errors:?}"
                );
            }
        }
        for form in [
            "vars = 3",
            "[vars]\na = 3",
            "docs = 3",
            "[docs]\ninclude = \"a\"",
            "harness = 3",
            "[[retired]]\n[retired.x]",
            "retired = 3",
        ] {
            assert_eq!(parse(&format!("version = 1\n{form}\n")).1.len(), 1, "{form}");
        }
    }

    /// A name that nobody reads, at the top or in an entry of any table, is an error that names it.
    #[test]
    fn a_name_that_nobody_reads_is_an_error() {
        for (table, wrong) in [
            ("ratchets", "ratchets"),
            ("ratchet", "not_yett"),
            ("register_growth", "bye"),
            ("ignored", "test"),
        ] {
            let text = format!("version = 1\n[[{table}]]\n{wrong} = [\"x\"]\n");
            let errors = parse(&text).1;
            assert!(
                errors.iter().any(|e| e.contains(&format!("nobody reads {wrong}."))),
                "{table}: {errors:?}"
            );
        }
        for (table, known) in NAMES {
            if known.is_some() {
                let head = if matches!(table, "docs" | "measurements") {
                    format!("[{table}]")
                } else {
                    format!("[[{table}]]")
                };
                let errors = parse(&format!("version = 1\n{head}\nzz = 1\n")).1;
                assert!(errors.iter().any(|e| e.contains("nobody reads zz.")), "{table}: {errors:?}");
            }
        }
        // The tag that such a list held is refused, not let through.
        let mistyped = RATCHET.replace("[[ratchet]]", "[[ratchets]]");
        assert_ne!(mistyped, RATCHET);
        assert!(!release_refusals(Some(&mistyped), Ok(RATCHET), "debrief-v1.3.0").is_empty());
        // Main's list with a name that nobody reads can't be compared.
        assert!(parse_base(&RATCHET.replace("not_yet", "not_yett")).is_err());
    }

    /// A version of the history that can't be compared hides no move, and an approval in its commit counts.
    #[test]
    fn a_target_that_moves_across_a_broken_version_is_seen() {
        let moved = RATCHET.replace("debrief-v1.2.0", "debrief-v1.3.0");
        let approval = "Gates-date: C13 debrief debrief-v1.2.0 -> debrief-v1.3.0; approved: user";
        for broken in ["[[".to_string(), RATCHET.replace("owner = \"Debrief 1.2\"\n", "")] {
            let across = |trailers: &str| {
                let versions = [
                    version("a1", "", RATCHET),
                    version("b2", trailers, &broken),
                    version("c3", "", &moved),
                    version("d4", "", &moved),
                ];
                ratchet_history_by_commit(&versions)
                    .into_iter()
                    .map(|(sha, _)| sha)
                    .collect::<Vec<_>>()
            };
            assert_eq!(across(""), ["c3"], "{broken}");
            assert_eq!(across(&format!("x\n{approval}")), Vec::<String>::new(), "{broken}");
        }
    }

    #[test]
    fn a_broken_ratchet_is_named_with_its_app() {
        let broken = RATCHET.replace("target = \"debrief-v1.2.0\"\n", "");
        let r = release_refusals(Some(&broken), Ok(RATCHET), "debrief-v1.1.5");
        assert!(
            r[0].contains("[[ratchet]] #1 (C13 debrief)") && r[0].contains("does not parse"),
            "{r:?}"
        );
    }

    #[test]
    fn what_cannot_be_read_refuses_the_tag() {
        assert!(release_refusals(None, Ok(RATCHET), "debrief-v1.1.5")[0].contains("could not be read"));
        assert!(release_refusals(Some("not = toml = at all"), Ok(RATCHET), "debrief-v1.1.5")[0].contains("does not parse"));
        // a ratchet of the app and no base: not measured
        assert!(release_refusals(Some(RATCHET), Err("no base"), "debrief-v1.1.5")[0].contains("not measured"));
        // a tag that is not <app>-v<numbers>, or whose version is not numeric
        for tag in ["v1.2.0", "debrief-vx.y", "debrief"] {
            assert!(
                release_refusals(Some(RATCHET), Ok(RATCHET), tag)[0].contains("not of the form"),
                "{tag}"
            );
        }
        // growth against the base refuses too
        let grown = RATCHET.replace("\"crates/a\"]", "\"crates/a\", \"crates/new\"]");
        assert!(release_refusals(Some(&grown), Ok(RATCHET), "debrief-v1.1.5")[0].contains("was added to not_yet"));
    }

    #[test]
    fn the_committed_register_holds_debriefs_ratchet() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/gates.toml");
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let (r, errors) = parse(&text);
        assert!(errors.is_empty(), "{errors:?}");
        let rt = r
            .ratchet
            .iter()
            .find(|x| x.id == "C13" && x.app == "debrief")
            .expect("the register has Debrief's C13 [[ratchet]]");
        assert_eq!(rt.target, "debrief-v1.2.0");
        // approved by the user; the lists only shrink, so they hold at most the 46 members and the two paths of 2026-11-09
        assert!(rt.not_yet.len() <= 46 && rt.clippy_not_yet.len() <= 2);
        // Debrief runs C13 in debrief.yml, so it must not also be waived by a [[not_gated]]
        assert!(
            r.not_gated
                .iter()
                .filter(|e| e.id == "C13")
                .all(|e| !e.apps.iter().any(|a| a == "debrief"))
        );
    }
}
