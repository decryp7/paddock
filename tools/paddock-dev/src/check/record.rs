//! The run record of one check: what it ran over and whether that counts (ER-33). A check that did not run, did not complete,
//! had no precondition, failed its own control or looked at nothing is `not measured` (or `check broken`), never `clean`.
//! ADR 0088's stale-entry engine reads these records to decide which ratchet entries a run covered (§2): the fields are the ones
//! it names (ran, completed, precondition, probe count, scope, OS), so it extends this type instead of replacing it.

use super::tree::Unread;
use serde_json::{Value, json};

/// How far a run looked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The whole tree under the root.
    Root,
    /// Only the listed files (`--files`): those of them the tree knows, sorted. ADR 0088 decides coverage of an entry by them.
    Files(Vec<String>),
}

impl Scope {
    /// The name in the report.
    pub fn name(&self) -> &'static str {
        match self {
            Scope::Root => "root",
            Scope::Files(_) => "files",
        }
    }
}

/// What a check reports about its own run.
#[derive(Clone, Debug, PartialEq)]
pub struct RunRecord {
    /// The check id.
    pub check: String,
    /// The check was started.
    pub ran: bool,
    /// It read everything it meant to read (a file it could not read makes this false).
    pub completed: bool,
    /// The panic message when the check crashed.
    pub crash: Option<String>,
    /// What could not be read: by the listing, and by this check (empty: the tree is completely known).
    pub unlisted: Vec<Unread>,
    /// What its input had to be for the run to mean anything, and whether it was.
    pub precondition: Precondition,
    /// Its built-in positive control saw what it is built to see.
    pub control: bool,
    /// How many things it looked at (files scanned, sites read).
    pub probes: usize,
    /// How far it looked.
    pub scope: Scope,
    /// The OS the run was on.
    pub os: &'static str,
    /// The keys it matched (`file:line` of each raw finding, before waivers), for ADR 0088's stale-entry engine.
    pub matched: Vec<String>,
}

/// A precondition and whether it held.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Precondition {
    /// Whether it held.
    pub met: bool,
    /// What it is, or why it failed.
    pub detail: String,
}

/// What the record says about the run's result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Measured, nothing found.
    Clean,
    /// Measured, something found.
    Findings,
    /// Could not look: no input, no probes on a whole-tree run, a crash, or not completed. Always comes with an unwaivable error.
    NotMeasured,
    /// A scoped (`--files`) run whose files the check does not read: nothing to measure, nothing wrong.
    NotApplicable,
    /// The probe does not see what it is built to see.
    CheckBroken,
}

impl Status {
    /// The name in the report and the log.
    pub fn name(self) -> &'static str {
        match self {
            Status::Clean => "clean",
            Status::Findings => "findings",
            Status::NotMeasured => "not measured",
            Status::NotApplicable => "not applicable",
            Status::CheckBroken => "check broken",
        }
    }
}

impl RunRecord {
    /// The OS name as the records print it.
    pub fn this_os() -> &'static str {
        std::env::consts::OS
    }

    /// Whether the run counts as a measurement (what the stale-entry engine asks): [`RunRecord::judge`] says `clean` or `findings`.
    /// There is no second definition to drift from it.
    pub fn measured(&self) -> bool {
        matches!(self.judge(false).0, Status::Clean | Status::Findings)
    }

    /// Every folder was listed, and every file that was asked for was read.
    pub fn listing_complete(&self) -> bool {
        self.unlisted.is_empty()
    }

    /// The one decision about a run (ER-33): its status given whether findings are left after waivers, and the error no waiver
    /// covers when the run did not look. The error is `Some` exactly when the status is `not measured` or `check broken`; the host
    /// adds it to the findings, so the record and the exit code cannot disagree.
    pub fn judge(&self, kept: bool) -> (Status, Option<String>) {
        let mut reasons: Vec<String> = Vec::new();
        if !self.ran {
            reasons.push("it did not run".into());
        }
        if let Some(why) = &self.crash {
            reasons.push(format!("it crashed: {why}"));
        } else if !self.completed {
            reasons.push("it did not complete (a file could not be read)".into());
        }
        if !self.listing_complete() {
            let shown: Vec<String> = self.unlisted.iter().take(5).map(ToString::to_string).collect();
            let more = self.unlisted.len() - shown.len();
            reasons.push(format!(
                "the tree could not be read completely: cannot read {}{}{}",
                shown.join(", "),
                if more > 0 { format!(" and {more} more") } else { String::new() },
                if matches!(self.scope, Scope::Files(_)) {
                    " (outside the scoped files, but the run fails closed: an unknown folder may hold what the files name)"
                } else {
                    ""
                }
            ));
        }
        if !self.control {
            reasons.push("its positive control no longer sees what the check is built to see".into());
        }
        if !self.precondition.met {
            reasons.push(format!("its precondition failed: {}", self.precondition.detail));
        }
        let mut applicable = true;
        if self.probes == 0 && self.crash.is_none() && self.completed {
            match &self.scope {
                Scope::Root => reasons.push("it looked at no file on a whole-tree run".into()),
                Scope::Files(known) if known.is_empty() => {
                    reasons.push("none of the --files entries is a file of the tree, so it looked at nothing".into());
                }
                Scope::Files(_) => applicable = false,
            }
        }
        let status = if !self.control {
            Status::CheckBroken
        } else if !reasons.is_empty() {
            Status::NotMeasured
        } else if kept {
            Status::Findings
        } else if !applicable {
            Status::NotApplicable
        } else {
            Status::Clean
        };
        let error = (!reasons.is_empty()).then(|| format!("{}: {} {}", status.name(), self.check, reasons.join("; ")));
        (status, error)
    }

    /// The status given whether findings are left after waivers.
    pub fn status(&self, kept: bool) -> Status {
        self.judge(kept).0
    }

    /// The record as JSON: the raw findings (before waivers) and the kept ones (after), and the status from the kept ones.
    pub fn json(&self, raw: usize, kept: usize) -> Value {
        json!({
            "check": self.check,
            "ran": self.ran,
            "completed": self.completed,
            "listingComplete": self.listing_complete(),
            "unlisted": self.unlisted.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "precondition": {"met": self.precondition.met, "detail": self.precondition.detail},
            "control": self.control,
            "probes": self.probes,
            "scope": self.scope.name(),
            "files": match &self.scope { Scope::Files(f) => json!(f), Scope::Root => Value::Null },
            "os": self.os,
            "found": {"raw": raw, "kept": kept},
            "matched": self.matched,
            "status": self.status(kept > 0).name(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unread(at: &str) -> Unread {
        let (at, why) = (at.into(), "locked".into());
        Unread { at, why }
    }

    fn rec() -> RunRecord {
        RunRecord {
            check: "C39".into(),
            ran: true,
            completed: true,
            crash: None,
            unlisted: vec![],
            precondition: Precondition {
                met: true,
                detail: "the tree lists files".into(),
            },
            control: true,
            probes: 3,
            scope: Scope::Root,
            os: "linux",
            matched: vec![],
        }
    }

    #[test]
    fn clean_needs_every_field_to_hold() {
        assert_eq!(rec().status(false), Status::Clean);
        assert_eq!(rec().status(true), Status::Findings);
        for (name, r) in [
            ("probes", RunRecord { probes: 0, ..rec() }),
            ("completed", RunRecord { completed: false, ..rec() }),
            ("ran", RunRecord { ran: false, ..rec() }),
            (
                "precondition",
                RunRecord {
                    precondition: Precondition {
                        met: false,
                        detail: String::new(),
                    },
                    ..rec()
                },
            ),
        ] {
            assert_eq!(r.status(false), Status::NotMeasured, "{name}");
            assert!(!r.measured(), "{name}");
        }
        for (name, r) in [
            (
                "crash",
                RunRecord {
                    crash: Some("boom".into()),
                    ..rec()
                },
            ),
            (
                "unlisted folder",
                RunRecord {
                    unlisted: vec![unread("locked")],
                    ..rec()
                },
            ),
            ("control", RunRecord { control: false, ..rec() }),
        ] {
            assert!(!r.measured(), "{name}");
            assert_ne!(r.status(false), Status::Clean, "{name}");
        }
        assert!(rec().measured());
        assert_eq!(RunRecord { control: false, ..rec() }.status(false), Status::CheckBroken);
    }

    /// Every scope times every way of not looking: the status and the unwaivable error come from one decision and agree.
    #[test]
    fn status_and_error_agree_for_every_scope_and_way_of_not_looking() {
        type Way = (&'static str, fn(RunRecord) -> RunRecord);
        let ways: [Way; 7] = [
            ("crash", |r| RunRecord {
                crash: Some("boom".into()),
                completed: false,
                probes: 0,
                ..r
            }),
            ("incomplete", |r| RunRecord { completed: false, ..r }),
            ("unlistable folder", |r| RunRecord {
                unlisted: vec![unread("locked")],
                ..r
            }),
            ("failed control", |r| RunRecord { control: false, ..r }),
            ("unmet precondition", |r| RunRecord {
                precondition: Precondition {
                    met: false,
                    detail: "no input".into(),
                },
                ..r
            }),
            ("zero probes", |r| RunRecord { probes: 0, ..r }),
            ("fine", |r| r),
        ];
        let scopes = [
            ("root", Scope::Root),
            ("files, known", Scope::Files(vec!["notes.md".into()])),
            ("files, all unknown", Scope::Files(vec![])),
        ];
        for (sname, scope) in scopes {
            for (wname, way) in &ways {
                let r = way(RunRecord {
                    scope: scope.clone(),
                    ..rec()
                });
                for kept in [false, true] {
                    let (status, error) = r.judge(kept);
                    let must_fail = matches!(status, Status::NotMeasured | Status::CheckBroken);
                    assert_eq!(error.is_some(), must_fail, "{sname} / {wname} / kept {kept}: {status:?} {error:?}");
                    assert_eq!(r.status(kept), status);
                    if !kept {
                        assert_eq!(
                            r.measured(),
                            matches!(status, Status::Clean | Status::Findings),
                            "{sname} / {wname}: measured follows the status"
                        );
                    }
                }
                let expect = match (*wname, &scope) {
                    ("failed control", _) => Status::CheckBroken,
                    ("fine", _) => Status::Clean,
                    ("zero probes", Scope::Files(f)) if !f.is_empty() => Status::NotApplicable,
                    _ => Status::NotMeasured,
                };
                assert_eq!(r.status(false), expect, "{sname} / {wname}");
                assert_eq!(r.measured(), expect == Status::Clean, "{sname} / {wname}");
            }
        }
    }

    #[test]
    fn an_unlisted_folder_is_named_and_a_scoped_run_says_it_is_outside_the_files() {
        let r = RunRecord {
            unlisted: vec![unread("locked/dir"), unread("other")],
            scope: Scope::Files(vec!["a.rs".into()]),
            ..rec()
        };
        let message = r.judge(false).1.unwrap();
        assert!(message.contains("locked/dir (locked), other (locked)"), "{message}");
        assert!(message.contains("outside the scoped files"), "{message}");
        let message = RunRecord { scope: Scope::Root, ..r }.judge(false).1.unwrap();
        assert!(
            message.contains("locked/dir") && !message.contains("outside the scoped files"),
            "{message}"
        );
    }

    #[test]
    fn json_names_every_field_the_stale_entry_engine_reads() {
        let v = RunRecord {
            scope: Scope::Files(vec!["a.rs".into(), "b.rs".into()]),
            matched: vec!["a.rs:3".into()],
            ..rec()
        }
        .json(2, 0);
        for k in [
            "check",
            "ran",
            "completed",
            "precondition",
            "probes",
            "scope",
            "os",
            "status",
            "control",
            "files",
            "found",
            "matched",
        ] {
            assert!(v.get(k).is_some(), "{k}");
        }
        assert_eq!(v["scope"], "files");
        assert_eq!(v["files"], json!(["a.rs", "b.rs"]));
        assert_eq!(
            v["status"], "clean",
            "every raw finding was waived: the status follows the kept ones"
        );
        assert_eq!(v["found"], json!({"raw": 2, "kept": 0}));
    }
}
