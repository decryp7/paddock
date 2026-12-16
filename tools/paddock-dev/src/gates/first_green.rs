//! The first green run of a flipped check, derived and never written (user decision 495, 2026-12-17; ER-41, ER-22, ER-33).
//!
//! A check that flips from report-only to blocking used to carry a run id in its docs, typed by the flipper: `FIRST_GREEN_RUN` was left
//! in four places on 2026-12-16 because the id cannot exist before the commit that flips it has run. The flip commit now records only
//! [`FLIP_MARKER`]. This module finds what it stands for:
//!
//! 1. [`flip_commits`]: the commit of the register history that took the check's `[[report_only]]` entry out (a pure reader of the
//!    versions [`super::edge::register_history`] gives);
//! 2. [`derive`]: the first complete green CI run for that commit, or for the first landing that contains it, asked of the verdict
//!    reader `./dev ci landing-held` uses (`ci_runs::landing_verdict`; the caller maps its answer to [`Seen`], so this core knows no
//!    server). A run that cannot be read is `not measured`, never a made-up id.

use super::register::{self, Version};
use std::collections::{BTreeMap, BTreeSet};

/// What a doc or a code comment says where the first green run used to be typed. The tool, not the text, holds the run.
pub const FLIP_MARKER: &str = "blocking since its flip commit";

/// The most landings after a flip commit that are asked for a run (the first landing containing it is nearly always the first).
pub const MAX_LANDINGS: usize = 10;

/// The commit that flipped each check: for every id that a version of the register lists under `[[report_only]]` and the next version
/// does not, the sha of that next version (the later flip wins). `versions` are oldest first, as [`super::edge::register_history`]
/// gives them; a version whose text does not parse whole is still read for the entries it has.
pub fn flip_commits(versions: &[Version]) -> BTreeMap<String, String> {
    let mut flips = BTreeMap::new();
    let mut before: BTreeSet<String> = BTreeSet::new();
    for v in versions {
        let now: BTreeSet<String> = register::parse(&v.text).0.report_only.into_iter().map(|e| e.id).collect();
        for id in before.difference(&now) {
            flips.insert(id.clone(), v.sha.clone());
        }
        before = now;
    }
    flips
}

/// What the verdict reader said of one commit, as this core needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    /// A complete green run decides the commit.
    Green(u64),
    /// The reader answered, and the commit has no complete green run (red, or no run).
    NotGreen,
    /// The reader could not answer (no token, no server): the reason.
    NotMeasured(String),
}

/// The derived first green run of a flipped check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirstGreen {
    /// The run, and the commit it decided (the flip commit or the landing that contains it).
    Run {
        /// The CI run.
        run: u64,
        /// The commit it decided.
        sha: String,
    },
    /// No run could be named; why. Never a guess (ER-33).
    NotMeasured(String),
}

impl FirstGreen {
    /// One line for a list or a doc.
    pub fn line(&self) -> String {
        match self {
            FirstGreen::Run { run, sha } => format!("first green run {run} (on {})", short(sha)),
            FirstGreen::NotMeasured(why) => format!("not measured: {why}"),
        }
    }

    /// The JSON of the answer.
    pub fn json(&self) -> serde_json::Value {
        match self {
            FirstGreen::Run { run, sha } => serde_json::json!({"run": run, "sha": sha}),
            FirstGreen::NotMeasured(why) => serde_json::json!({"not_measured": why}),
        }
    }
}

/// The first twelve characters of a commit id.
pub fn short(sha: &str) -> &str {
    sha.get(..12).unwrap_or(sha)
}

/// The first complete green run among `candidates` (the flip commit, then the landings that contain it, oldest first), asked of `ask`.
/// A commit that has no green run is passed over; one the reader could not read makes the answer `not measured` unless a later one is
/// green, and the answer is never a run nobody read.
pub fn derive(candidates: &[String], ask: &mut dyn FnMut(&str) -> Seen) -> FirstGreen {
    let mut unread: Option<String> = None;
    for sha in candidates {
        // per-item: one verdict per candidate commit, at most 1 + MAX_LANDINGS; the reader needs the run list of that commit
        match ask(sha) {
            Seen::Green(run) => return FirstGreen::Run { run, sha: sha.clone() },
            Seen::NotGreen => {}
            Seen::NotMeasured(why) => {
                unread.get_or_insert(why);
            }
        }
    }
    FirstGreen::NotMeasured(unread.unwrap_or_else(|| {
        if candidates.is_empty() {
            "no flip commit is known".to_string()
        } else {
            format!(
                "none of the flip commit and its first {} landing(s) has a complete green CI run yet",
                candidates.len() - 1
            )
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(sha: &str, ro: &[&str]) -> Version {
        let mut text = "version = 1\n".to_string();
        for id in ro {
            text.push_str(&format!(
                "\n[[report_only]]\nid = \"{id}\"\nreason = \"r\"\nowner = \"o\"\nsince = 2026-12-01\nreview_by = 2026-12-14\napproved = \"user\"\n"
            ));
        }
        Version {
            sha: sha.into(),
            trailers: String::new(),
            text,
        }
    }

    #[test]
    fn the_flip_commit_is_the_version_that_took_the_report_only_entry_out() {
        let versions = [
            v("a1", &[]),
            v("b2", &["C172", "C189"]),
            v("c3", &["C172", "C189", "C190"]),
            v("d4", &["C190"]),
        ];
        let flips = flip_commits(&versions);
        assert_eq!(flips.get("C172").map(String::as_str), Some("d4"));
        assert_eq!(flips.get("C189").map(String::as_str), Some("d4"));
        assert_eq!(flips.get("C190"), None, "still report-only: no flip");
        // positive control: a check that was never report-only has no flip, and a re-added then removed entry takes the later flip
        assert_eq!(flips.get("C1"), None);
        let again = flip_commits(&[v("a", &["C9"]), v("b", &[]), v("c", &["C9"]), v("d", &[])]);
        assert_eq!(again.get("C9").map(String::as_str), Some("d"));
    }

    #[test]
    fn the_first_green_run_is_read_from_the_flip_commit_or_the_first_landing_that_contains_it() {
        let c = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let mut asked = Vec::new();
        let got = derive(&c(&["flip", "land1", "land2"]), &mut |s| {
            asked.push(s.to_string());
            match s {
                "land1" => Seen::Green(10163),
                _ => Seen::NotGreen,
            }
        });
        assert_eq!(
            got,
            FirstGreen::Run {
                run: 10163,
                sha: "land1".into()
            }
        );
        assert_eq!(asked, ["flip", "land1"], "the later landing is never asked");
        // the flip commit's own green run wins
        assert!(matches!(
            derive(&c(&["flip", "l"]), &mut |_| Seen::Green(7)),
            FirstGreen::Run { run: 7, .. }
        ));
    }

    #[test]
    fn a_run_that_cannot_be_read_is_not_measured_and_never_an_id() {
        let c = vec!["flip".to_string(), "land".to_string()];
        let nm = derive(&c, &mut |_| Seen::NotMeasured("GITEA_TOKEN is not set".into()));
        assert_eq!(nm, FirstGreen::NotMeasured("GITEA_TOKEN is not set".into()));
        assert!(nm.line().starts_with("not measured: "));
        let none = derive(&c, &mut |_| Seen::NotGreen);
        assert!(
            matches!(&none, FirstGreen::NotMeasured(w) if w.contains("complete green CI run")),
            "{none:?}"
        );
        assert!(matches!(derive(&[], &mut |_| Seen::Green(1)), FirstGreen::NotMeasured(_)));
        // a later green run still wins over an earlier unreadable one
        let mut n = 0;
        let late = derive(&c, &mut |_| {
            n += 1;
            if n == 1 { Seen::NotMeasured("x".into()) } else { Seen::Green(9) }
        });
        assert!(matches!(late, FirstGreen::Run { run: 9, .. }));
    }
}
