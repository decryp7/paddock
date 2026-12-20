//! The installers a counting CI run owes (rule 54, user decision 784 (e)): the plan job writes one entry per app the register wants
//! built (`docs/ci-rule54.toml`: the phase's apps, the apps in release preparation, every app with a `bundle` block when no phase is
//! set), either `due` (its `bundle <app> (<os>)` legs are in the run's `expected` jobs, so [`super::check_ran`] already refuses a
//! skipped, cancelled or missing one) or `not due` with the reason (the change reached nothing its installers are made from). The
//! record names the commit it was planned for, so a landing never rests on a line another commit wrote (a failed-only rerun plans
//! its own line for its own head). `landing-held` reads it through [`Bundles::covers`] and recomputes nothing.

use super::ExpectedMap;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// What the plan decided for one app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// Its installers are built by this run; why (what reached them).
    Due(String),
    /// Nothing this run's change reaches is in the app or its installers; why.
    NotDue(String),
}

impl Entry {
    /// The reason text.
    pub fn why(&self) -> &str {
        match self {
            Entry::Due(w) | Entry::NotDue(w) => w,
        }
    }
}

/// The record of a run's plan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bundles {
    /// The commit the plan ran for (the exact head, never a branch name).
    pub head: String,
    /// One entry per wanted app.
    pub apps: BTreeMap<String, Entry>,
    /// A sentence when no app is wanted at all (the phase's list and the register's release preparation are both empty): the line says
    /// that nothing is judged, so an empty list is never read as "all fine" in silence.
    pub note: String,
    /// Set when this run is not one that builds installers at all (a member run, a tag run of ci.yml): the reason. It is a state of its
    /// own, never a per-app "not due": [`Bundles::covers`] refuses such a record, so a landing is never settled by a run that built none.
    pub none: String,
}

impl Bundles {
    /// The record as the scope line holds it.
    pub fn json(&self) -> Value {
        let apps: serde_json::Map<String, Value> = self
            .apps
            .iter()
            .map(|(a, e)| (a.clone(), json!({"due": matches!(e, Entry::Due(_)), "why": e.why()})))
            .collect();
        let mut v = json!({"head": self.head, "apps": apps});
        if !self.note.is_empty() {
            v["note"] = json!(self.note);
        }
        if !self.none.is_empty() {
            v["none"] = json!(self.none);
        }
        v
    }

    /// The record of a scope line's `bundles` value.
    pub fn parse(v: &Value) -> Result<Bundles, String> {
        let head = v["head"]
            .as_str()
            .filter(|h| h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or("the scope line's bundles has no head commit (a full 40-hex id)")?
            .to_string();
        let Value::Object(o) = &v["apps"] else {
            return Err("the scope line's bundles has no apps map".into());
        };
        let mut apps = BTreeMap::new();
        for (app, e) in o {
            let why = e["why"].as_str().filter(|w| !w.is_empty());
            let entry = match (e["due"].as_bool(), why) {
                (Some(true), Some(w)) => Entry::Due(w.to_string()),
                (Some(false), Some(w)) => Entry::NotDue(w.to_string()),
                _ => return Err(format!("the scope line's bundles.apps.{app} has no `due` flag and `why`")),
            };
            apps.insert(app.clone(), entry);
        }
        let note = match &v["note"] {
            Value::Null => String::new(),
            Value::String(s) => s.clone(),
            other => return Err(format!("the scope line's bundles.note is {other}, not text")),
        };
        let none = match &v["none"] {
            Value::Null => String::new(),
            Value::String(s) => s.clone(),
            other => return Err(format!("the scope line's bundles.none is {other}, not text")),
        };
        Ok(Bundles { head, apps, note, none })
    }

    /// `Ok` when this record settles the installers of every app in `wanted` for the commit `head`: the record is for that commit,
    /// names each wanted app, and a `due` app has at least one `bundle <app> (...)` job among the run's expected jobs (the run
    /// verdict has already shown each expected job ran: a skipped, cancelled or missing one is not a pass). The `Ok` text is a notice
    /// to print (empty when there is none), for the case where nothing is wanted. `Err` says what is missing: the landing is not held.
    pub fn covers(&self, head: &str, wanted: &BTreeSet<String>, expected: &ExpectedMap) -> Result<String, String> {
        if self.head != head {
            return Err(format!(
                "the run's bundles record is for commit {}, not {head}: it cannot settle this commit's installers",
                self.head
            ));
        }
        if !self.none.is_empty() {
            return Err(format!(
                "the run's bundles record says it builds no installers ({}): only the landing run of the final head settles them, so this run cannot: not measured",
                self.none
            ));
        }
        for app in wanted {
            match self.apps.get(app) {
                None => {
                    return Err(format!(
                        "the run's bundles record has no entry for {app}, which docs/ci-rule54.toml wants built: not measured"
                    ));
                }
                Some(Entry::NotDue(_)) => {}
                Some(Entry::Due(_)) => {
                    let has_leg = expected
                        .values()
                        .any(|e| e.job == "bundle" && e.leg.get("app").map(String::as_str) == Some(app.as_str()));
                    if !has_leg {
                        return Err(format!(
                            "the run's bundles record says {app} is due, but the run expects no `bundle {app} (...)` job: not measured"
                        ));
                    }
                }
            }
        }
        if wanted.is_empty() {
            return Ok(if self.note.is_empty() {
                "no app is wanted built (docs/ci-rule54.toml): no installer is judged by this run".to_string()
            } else {
                self.note.clone()
            });
        }
        Ok(String::new())
    }
}

#[cfg(test)]
mod tests {
    use super::super::Expected;
    use super::*;

    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

    fn record() -> Bundles {
        Bundles {
            head: HEAD.into(),
            apps: BTreeMap::from([
                ("shell-demo".to_string(), Entry::Due("its tauri.conf.json changed".into())),
                (
                    "workbench-demo".to_string(),
                    Entry::NotDue("nothing its installers are made from changed".into()),
                ),
            ]),
            note: String::new(),
            none: String::new(),
        }
    }

    fn expected(apps: &[&str]) -> ExpectedMap {
        apps.iter()
            .map(|a| {
                (
                    format!("bundle {a} (ubuntu-latest)"),
                    Expected {
                        job: "bundle".into(),
                        leg: BTreeMap::from([("app".to_string(), a.to_string()), ("os".to_string(), "ubuntu-latest".to_string())]),
                        projects: BTreeSet::new(),
                    },
                )
            })
            .collect()
    }

    fn wanted() -> BTreeSet<String> {
        ["shell-demo", "workbench-demo"].iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_record_round_trips_through_the_scope_line_value() {
        let r = record();
        assert_eq!(Bundles::parse(&r.json()).unwrap(), r);
        let with_note = Bundles {
            note: "no app is wanted".into(),
            ..Bundles {
                head: HEAD.into(),
                ..Bundles::default()
            }
        };
        assert_eq!(Bundles::parse(&with_note.json()).unwrap(), with_note);
    }

    #[test]
    fn a_malformed_record_is_refused_never_read_as_nothing_due() {
        for bad in [
            json!({"apps": {}}),
            json!({"head": "main", "apps": {}}),
            json!({"head": HEAD}),
            json!({"head": HEAD, "apps": {"a": {"due": true}}}),
            json!({"head": HEAD, "apps": {"a": {"why": "x"}}}),
            json!({"head": HEAD, "apps": {}, "note": 3}),
            json!({"head": HEAD, "apps": {}, "none": 3}),
        ] {
            assert!(Bundles::parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_due_app_needs_its_legs_expected_and_a_not_due_app_needs_none() {
        let r = record();
        assert_eq!(r.covers(HEAD, &wanted(), &expected(&["shell-demo"])), Ok(String::new()));
        // Positive control: the same record with the due app's legs missing from the run's expected jobs is not measured.
        let err = r.covers(HEAD, &wanted(), &expected(&[])).unwrap_err();
        assert!(
            err.contains("shell-demo is due") && err.contains("expects no `bundle shell-demo"),
            "{err}"
        );
    }

    #[test]
    fn a_wanted_app_without_an_entry_is_not_measured() {
        let mut r = record();
        r.apps.remove("workbench-demo");
        let err = r.covers(HEAD, &wanted(), &expected(&["shell-demo"])).unwrap_err();
        assert!(err.contains("no entry for workbench-demo"), "{err}");
    }

    #[test]
    fn a_record_of_another_commit_settles_nothing() {
        let other = "f".repeat(40);
        let err = record().covers(&other, &wanted(), &expected(&["shell-demo"])).unwrap_err();
        assert!(err.contains(HEAD) && err.contains("not ffff"), "{err}");
    }

    #[test]
    fn an_empty_wish_list_says_so_and_a_missing_record_is_still_a_missing_record() {
        let none = Bundles {
            head: HEAD.into(),
            note: "the register names no phase apps and no apps in release preparation".into(),
            ..Bundles::default()
        };
        let said = none.covers(HEAD, &BTreeSet::new(), &ExpectedMap::new()).unwrap();
        assert!(said.contains("no phase apps"), "{said}");
        // A register that wants an app the record never heard of is not satisfied by a record that wanted none.
        assert!(none.covers(HEAD, &wanted(), &ExpectedMap::new()).is_err());
    }

    /// Review P1-3: the record of a run that builds no installers (a member run, a tag run of ci.yml, an app's own gates) is a state of its
    /// own that `covers` refuses, whoever is wanted and whatever else it says, and it survives the scope line.
    #[test]
    fn a_record_of_a_run_that_builds_none_settles_nothing() {
        let none = Bundles {
            head: HEAD.into(),
            none: "a member run builds no installers".into(),
            ..Bundles::default()
        };
        assert_eq!(Bundles::parse(&none.json()).unwrap(), none);
        let err = none
            .covers(HEAD, &wanted(), &expected(&["shell-demo", "workbench-demo"]))
            .unwrap_err();
        assert!(err.contains("builds no installers") && err.contains("member run"), "{err}");
        // Even when nothing at all is wanted: a run that built none is not the run that settles it.
        assert!(none.covers(HEAD, &BTreeSet::new(), &ExpectedMap::new()).is_err());
    }
}
