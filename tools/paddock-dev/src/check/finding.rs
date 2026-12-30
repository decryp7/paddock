//! One finding, in the shape of `conformance/src/finding.mjs` and the waiver engine's own findings, so the report JSON of the
//! two hosts can be merged and diffed.

use super::outcome::Outcome;
use serde_json::{Map, Value, json};

/// How a finding counts: an error fails the run, a warning does not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// Fails the run.
    Error,
    /// Is reported only.
    Warn,
}

impl Severity {
    /// The name in the report.
    pub fn name(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warn => "warn",
        }
    }
}

/// What the log says of the rule a finding belongs to: nothing for 0, a check of no rule of docs/rules.md.
pub(super) fn in_rule(rule: u32) -> String {
    if rule == 0 { String::new() } else { format!(" (rule {rule})") }
}

/// One finding of a check.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    /// The check id (`C39`), or a waiver problem (`W001`..`W004`).
    pub check: String,
    /// Error or warning.
    pub severity: Severity,
    /// The rule number the check enforces.
    pub rule: u32,
    /// The repository path, POSIX style.
    pub file: String,
    /// The 1-based line.
    pub line: usize,
    /// What is wrong.
    pub message: String,
    /// The fix in one sentence.
    pub fix: String,
    /// An error no waiver can cover: the check could not look ("check broken", "not measured"), ER-33.
    pub unwaivable: bool,
    /// Why it is unwaivable: the check is broken or did not look (the exit status of the run, ADR 0089). `None` for an ordinary finding.
    pub outcome: Option<Outcome>,
    /// The JSON key order of the JavaScript object this mirrors: waiver findings put `file` and `line` before `rule`.
    where_first: bool,
    /// The reason of a comment at the finding's site that waives it: the host counts it as waived, not as a finding.
    pub inline_waiver: Option<String>,
    /// Set on a finding about the base of a shrink-only list, never about the code the check judges ([`BaseFinding`]). A typed marker, so a
    /// test or a reader separates these from a check's own findings without reading message text (ER-42, `check::split_base_findings` in
    /// the tests). Not part of the report JSON.
    pub base: Option<BaseFinding>,
}

/// What a finding about the base of a shrink-only list says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BaseFinding {
    /// The list could not be compared with its merge base, or the changes since it could not be read (a shallow checkout has no `HEAD^1`,
    /// a target ref is missing): about the checkout.
    Note,
    /// The list has an entry the merge base lacks (a branch that adds the list or an entry): about the branch, for the user's approval (ER-46).
    Growth,
}

impl Finding {
    /// An error finding.
    pub fn error(check: &str, rule: u32, file: &str, line: usize, message: impl Into<String>, fix: impl Into<String>) -> Finding {
        Finding {
            check: check.into(),
            severity: Severity::Error,
            rule,
            file: file.into(),
            line,
            message: message.into(),
            fix: fix.into(),
            unwaivable: false,
            outcome: None,
            where_first: false,
            inline_waiver: None,
            base: None,
        }
    }

    /// A warning finding: reported and counted, never fails the run.
    pub fn warn(check: &str, rule: u32, file: &str, line: usize, message: impl Into<String>, fix: impl Into<String>) -> Finding {
        Finding {
            severity: Severity::Warn,
            ..Finding::error(check, rule, file, line, message, fix)
        }
    }

    /// The error for a file that the check could not look at: it is not measured, which is never "nothing found".
    pub fn not_looked_at(check: &str, rule: u32, file: &str, line: usize, why: &str) -> Finding {
        let message = format!("the file was not looked at: {why}");
        Finding::error(check, rule, file, line, message, "Repair the file.")
            .unwaivable()
            .with_outcome(Outcome::NotMeasured)
    }

    /// [`Finding::not_looked_at`] for a file that is no Rust.
    pub fn no_rust(check: &str, rule: u32, file: &str, why: &syn::Error) -> Finding {
        Finding::not_looked_at(check, rule, file, why.span().start().line, &why.to_string())
    }

    /// The same, as the waiver engine builds it (`W001`, `W003`, `W004`): `file` and `line` come before `rule` in the JSON.
    pub fn waiver_problem(
        check: &str,
        severity: Severity,
        file: &str,
        line: usize,
        message: impl Into<String>,
        fix: impl Into<String>,
    ) -> Finding {
        Finding {
            severity,
            where_first: true,
            ..Finding::error(check, 5, file, line, message, fix)
        }
    }

    /// Marks the finding as waived by a comment at its site, with the comment's reason.
    pub fn inline_waived(mut self, reason: impl Into<String>) -> Finding {
        self.inline_waiver = Some(reason.into());
        self
    }

    /// Marks the finding as a note that the base of a shrink-only list could not be read ([`BaseFinding::Note`]).
    pub fn as_base_note(mut self) -> Finding {
        self.base = Some(BaseFinding::Note);
        self
    }

    /// Marks the finding as the growth of a shrink-only list against its base ([`BaseFinding::Growth`]).
    pub fn as_base_growth(mut self) -> Finding {
        self.base = Some(BaseFinding::Growth);
        self
    }

    /// Marks the finding as one no waiver covers.
    pub fn unwaivable(mut self) -> Finding {
        self.unwaivable = true;
        self
    }

    /// Names why the finding is unwaivable (`outcome`), as `unwaivable(f, outcome)` does in the JavaScript host.
    pub fn with_outcome(mut self, outcome: Outcome) -> Finding {
        self.outcome = Some(outcome);
        self
    }

    /// The report JSON of the finding, with the key order of the JavaScript host.
    pub fn json(&self) -> Value {
        let mut m = Map::new();
        m.insert("check".into(), json!(self.check));
        m.insert("severity".into(), json!(self.severity.name()));
        if self.where_first {
            m.insert("file".into(), json!(self.file));
            m.insert("line".into(), json!(self.line));
            m.insert("rule".into(), json!(self.rule));
        } else {
            m.insert("rule".into(), json!(self.rule));
            m.insert("file".into(), json!(self.file));
            m.insert("line".into(), json!(self.line));
        }
        m.insert("message".into(), json!(self.message));
        m.insert("fix".into(), json!(self.fix));
        if self.unwaivable {
            m.insert("unwaivable".into(), json!(true));
        }
        if let Some(o) = self.outcome {
            m.insert("outcome".into(), json!(o.name()));
        }
        Value::Object(m)
    }
}

/// A finding a waiver covered.
#[derive(Clone, Debug, PartialEq)]
pub struct Waived {
    /// The covered finding.
    pub finding: Finding,
    /// The waiver's reason.
    pub reason: String,
    /// A comment at the finding's site waived it (no file waiver).
    pub inline: bool,
}

impl Waived {
    /// The finding's JSON plus `waiver: { reason, inline }`.
    pub fn json(&self) -> Value {
        let mut v = self.finding.json();
        if let Value::Object(m) = &mut v {
            m.insert("waiver".into(), json!({"reason": self.reason, "inline": self.inline}));
        }
        v
    }
}
