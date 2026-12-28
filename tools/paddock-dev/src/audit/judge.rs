//! What a change adds: the pure part of the audit. A finding the merge base has too was decided there, so it only warns; a finding
//! the change introduces fails; a run that did not look is not measured and never counts as a pass (ER-33). Main's findings
//! are measured again on the merge base's lockfiles each time. A finding that an exception accepts warns too, and is named in every run (ER-46).

use super::allow::Exception;
use super::parse::{Entry, Finding, Fix, Measure, Unmeasured};
use std::collections::BTreeSet;

/// The judgement of one lockfile's audit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Verdict {
    /// Findings the change introduces (every finding, in a nightly run on main).
    pub new: Vec<Finding>,
    /// Findings the merge base has too.
    pub existing: Vec<Finding>,
    /// `(source, why)` of an audit that did not look, on the change or on the merge base.
    pub not_measured: Vec<(String, Unmeasured)>,
    /// Findings an approved exception covers: they warn and do not fail.
    pub allowed: Vec<(Finding, Exception)>,
    /// Findings that `ignore` in a deny.toml accepts: they warn and do not fail.
    pub accepted: Vec<Finding>,
    /// Exceptions whose CONDITION has come (user decision 526: they have no date): a fixed version is available in the allowed range,
    /// or the advisory no longer applies. Each with the reason; it fails until the entry is removed.
    pub ended: Vec<(Exception, String)>,
}

/// The findings that a deny.toml accepts, and the others.
fn by_entry(found: &[Finding]) -> (Vec<Finding>, Vec<Finding>) {
    found.iter().cloned().partition(|f| matches!(f.entry, Entry::Accepts(_)))
}

impl Verdict {
    /// The verdict of a nightly run on main: every finding that no deny.toml accepts is new, nothing is compared.
    pub fn nightly(source: &str, head: &Measure) -> Verdict {
        match head {
            Measure::Found(f) => {
                let (accepted, new) = by_entry(f);
                Verdict {
                    new,
                    accepted,
                    ..Verdict::default()
                }
            }
            Measure::NotMeasured(why) => Verdict::missing(source, why.clone()),
        }
    }

    /// The verdict of a train or branch run: `base` is asked only when the change has findings that its deny.toml doesn't accept.
    pub fn compare(source: &str, head: &Measure, base: &mut dyn FnMut() -> Measure) -> Verdict {
        let (accepted, found) = match head {
            Measure::Found(f) => by_entry(f),
            Measure::NotMeasured(why) => return Verdict::missing(source, why.clone()),
        };
        let compared = if found.is_empty() {
            Verdict::default()
        } else {
            Verdict::against(source, &found, base())
        };
        Verdict { accepted, ..compared }
    }

    fn against(source: &str, found: &[Finding], base: Measure) -> Verdict {
        match base {
            Measure::NotMeasured(why) => Verdict::missing(
                source,
                Unmeasured {
                    why: format!(
                        "the merge base could not be audited, so the {} finding(s) cannot be compared: {why}",
                        found.len()
                    ),
                    not_reached: why.not_reached,
                },
            ),
            Measure::Found(b) => {
                // What main's deny.toml accepts is no finding of main: a change that removes the entry and keeps the hole is red.
                let on_base: BTreeSet<_> = by_entry(&b).1.iter().map(Finding::key).collect();
                let (existing, new): (Vec<Finding>, Vec<Finding>) = found.iter().cloned().partition(|f| on_base.contains(&f.key()));
                Verdict {
                    new,
                    existing,
                    ..Verdict::default()
                }
            }
        }
    }

    fn missing(source: &str, why: Unmeasured) -> Verdict {
        Verdict {
            not_measured: vec![(source.to_string(), why)],
            ..Verdict::default()
        }
    }

    /// Adds another lockfile's verdict.
    pub fn merge(&mut self, other: Verdict) {
        self.new.extend(other.new);
        self.existing.extend(other.existing);
        self.accepted.extend(other.accepted);
        self.not_measured.extend(other.not_measured);
    }

    /// Applies the approved npm exceptions (scripts/npm-audit-allow.json): a finding of an npm lockfile that an exception names moves to
    /// `allowed` (it warns) while no fixed version is available inside the allowed range. When one is (`Fix::InRange`) the exception
    /// has ended: the finding stays a failure and the exception is named in `ended`. When the report does not say (`Fix::Unknown`) the
    /// finding stays a failure and the run is not measured for it, never a pass (ER-33).
    pub fn apply_exceptions(&mut self, allow: &[Exception]) {
        let covering = |f: &Finding| allow.iter().find(|e| f.source.starts_with("npm ") && e.id == f.id);
        let mut not_measured = Vec::new();
        let sort = |findings: Vec<Finding>,
                    allowed: &mut Vec<(Finding, Exception)>,
                    ended: &mut Vec<(Exception, String)>,
                    not_measured: &mut Vec<(String, Unmeasured)>| {
            let mut keep = Vec::new();
            for f in findings {
                match covering(&f) {
                    Some(e) if f.fix == Fix::NotInRange => allowed.push((f, e.clone())),
                    Some(e) if f.fix == Fix::InRange => {
                        if !ended.iter().any(|(x, _)| x == e) {
                            ended.push((
                                e.clone(),
                                format!("npm audit shows a fixed version of {} inside the allowed range", f.package),
                            ));
                        }
                        keep.push(f);
                    }
                    Some(_) => {
                        not_measured.push((
                            f.source.clone(),
                            format!(
                                "npm audit does not say whether a fix exists for {} ({}): fixAvailable is missing or unreadable",
                                f.package, f.id
                            )
                            .into(),
                        ));
                        keep.push(f);
                    }
                    None => keep.push(f),
                }
            }
            keep
        };
        self.new = sort(std::mem::take(&mut self.new), &mut self.allowed, &mut self.ended, &mut not_measured);
        self.existing = sort(
            std::mem::take(&mut self.existing),
            &mut self.allowed,
            &mut self.ended,
            &mut not_measured,
        );
        self.not_measured.extend(not_measured);
    }

    /// The nightly's second condition (user decision 526): an exception that no finding of any npm lockfile uses any more is ended,
    /// the advisory no longer applies. Only judged when every lockfile was measured; otherwise nothing is claimed.
    pub fn end_unused(&mut self, allow: &[Exception]) {
        if !self.not_measured.is_empty() {
            return;
        }
        let used =
            |e: &Exception| self.new.iter().chain(&self.existing).any(|f| f.id == e.id) || self.allowed.iter().any(|(f, _)| f.id == e.id);
        let gone: Vec<Exception> = allow
            .iter()
            .filter(|e| !used(e) && !self.ended.iter().any(|(x, _)| x == *e))
            .cloned()
            .collect();
        for e in gone {
            self.ended
                .push((e, "no lockfile reports the advisory any more, so it no longer applies".to_string()));
        }
    }

    /// Whether the run fails for one reason only: a server that an audit asks was not reached. A finding, or one audit that didn't look for another cause,
    /// is no such run.
    pub fn only_not_reached(&self) -> bool {
        self.new.is_empty()
            && self.ended.is_empty()
            && !self.not_measured.is_empty()
            && self.not_measured.iter().all(|(_, w)| w.not_reached)
    }

    /// Whether the run passes when it is enforced: nothing new, everything measured, and no exception ended. An ended exception
    /// counts whether the finding it covered is new or one main has too: nobody removed it, so the gate does not pass.
    pub fn clean(&self) -> bool {
        self.new.is_empty() && self.not_measured.is_empty() && self.ended.is_empty()
    }
}

/// Where the decision on a finding is made, for the text of its annotation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Every night on main.
    Nightly,
    /// A train or branch against its merge base.
    Compare,
}

/// The folder of a cargo finding's lockfile, where its deny.toml is.
fn cargo_dir(f: &Finding) -> &str {
    f.source.rsplit_once('/').map_or(".", |(d, _)| d.trim_start_matches("cargo "))
}

fn exception_step(f: &Finding) -> String {
    if f.entry == Entry::Unneeded {
        format!("remove the entry for {} from `ignore` in {}/deny.toml", f.id, cargo_dir(f))
    } else if f.source.starts_with("cargo ") {
        let dir = cargo_dir(f);
        format!(
            "decide it: add {} to `ignore` in {dir}/deny.toml with a reason and no date (needs the user's approval, ER-46), or fix it with `cargo update -p {}` in {dir}",
            f.id, f.package
        )
    } else {
        format!(
            "decide it: add {} to scripts/npm-audit-allow.json (id, reason, approvedBy, approved; no date, it ends when a fix exists or the advisory is gone; the family's npm audit exceptions, needs the user's approval, ER-46), or fix it by updating {} in package-lock.json",
            f.id, f.package
        )
    }
}

fn describe(f: &Finding) -> String {
    if f.entry == Entry::Unneeded {
        return format!(
            "{} in `ignore` of {}/deny.toml is no longer needed (cargo deny finds no package with it in {}; its reason was: {})",
            f.id,
            cargo_dir(f),
            f.source,
            f.title
        );
    }
    let version = if f.version.is_empty() {
        String::new()
    } else {
        format!(" {}", f.version)
    };
    format!(
        "{} hits {}{version} ({}) in {}, reached by {}",
        f.id, f.package, f.title, f.source, f.path
    )
}

/// What an enforced audit ends with when it failed only because a server it asks was not reached ([`Verdict::only_not_reached`]). The one producer;
/// `ci_runs::infra` reads it, and one rerun of the job is then the way on.
pub const NOT_REACHED: &str = "infra: the audit did not reach a server it asks";

/// The annotation lines of a verdict. `enforce` false is report-only (ER-41): a finding that would fail becomes a warning that
/// says so.
pub fn lines(v: &Verdict, mode: Mode, enforce: bool) -> Vec<String> {
    let level = if enforce { "error" } else { "warning" };
    let tag = if enforce { "" } else { "report-only, would fail: " };
    let mut out = Vec::new();
    for f in &v.new {
        let what = match mode {
            Mode::Nightly => "is on main",
            Mode::Compare => "is new in this change (main does not have it)",
        };
        out.push(format!(
            "::{level}::{tag}{}; it {what}. Next step: {}.",
            describe(f),
            exception_step(f)
        ));
    }
    // One line per ended exception, whether its finding is new or main has it too: nobody removed it (ER-46).
    for (e, why) in &v.ended {
        out.push(format!(
            "::{level}::{tag}the exception for {} in scripts/npm-audit-allow.json has ended: {why}. Next step: remove the entry and fix the dependency (it has no date: it ends by this condition).",
            e.id
        ));
    }
    for (f, e) in &v.allowed {
        out.push(format!(
            "::warning::{}; allowed by scripts/npm-audit-allow.json ({}; approved by {}, {}) while no fix is available in range, so it does not fail.",
            describe(f),
            e.reason,
            e.approved_by,
            e.approved
        ));
    }
    for f in &v.accepted {
        let Entry::Accepts(reason) = &f.entry else { continue };
        out.push(format!(
            "::warning::{}; accepted by `ignore` in {}/deny.toml, so it does not fail. Reason: {reason}",
            describe(f),
            cargo_dir(f)
        ));
    }
    for f in &v.existing {
        out.push(format!(
            "::warning::{}; it is already present on main, decided there; this change did not add it, so it does not fail here.",
            describe(f)
        ));
    }
    for (source, why) in &v.not_measured {
        out.push(format!(
            "::{level}::{tag}audit of {source} NOT MEASURED: {why}. A missing measurement never counts as a pass. Next step: repair what it says, then run `./dev audit` again."
        ));
    }
    if enforce && v.only_not_reached() {
        out.push(format!(
            "::error::{NOT_REACHED}, and found nothing else. Next step: run this job again, once."
        ));
    }
    // A title, a path or the answer of a server comes from outside: with a line break in it, it could begin a line that is read as ours.
    let one_line = |l: String| l.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    out.into_iter().map(one_line).collect()
}
