//! The member's slow rows, read by `./dev merge check --gates` and `./dev merge sync-member` (user decision 323, 2026-12-08): a developer's
//! push runs the host tests (`tests <ws>`, `text-audits <ws>`) detached on the pushed commit and records the result for it
//! ([`crate::pre_push::detached_slow`], [`crate::ci_runs::slow_record`]: the one record, ER-22). This module only reads it for the
//! member's head:
//!
//! - a finished **green** record holds the member's own host tests: the member gate skips exactly the rows the record says passed
//!   (`--slow-held-by`, checked again by the gate itself) and still runs everything else, `overlap-tests` on the combined tree included;
//! - a **red** record refuses the member, naming the rows and the command to run again;
//! - a **missing, unfinished or unreadable** record is not held (ER-33): the gate runs the rows itself, as before, never a pass.
//!
//! A head whose only differences from a recorded commit are merges of main (or of the train it joins) counts, the rule the trials and rule
//! 54 use ([`crate::ci_runs::rule54::member::chain`], the one walk).

use super::generator_step::Step;
use crate::ci_runs::rule54::member::chain;
use crate::ci_runs::slow_record::{self as train_split, SlowState};
use crate::git::{Git, state_dir};
use paddock_cli::Exit;
use paddock_env::{There, there};
use serde_json::json;
use std::path::Path;

/// What the record says about a member's head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reuse {
    /// A finished green record of this commit (the head or a commit it differs from only by merges of main) holds the rows.
    Held(String),
    /// A finished record of this commit says these rows failed.
    Red {
        /// The commit the record is keyed by.
        record: String,
        /// The failed rows.
        rows: Vec<String>,
    },
    /// Nothing is held (why): the rows run.
    NotHeld(String),
    /// Nothing was asked (a branch before its merge, a merge without two parents): the rows run.
    NotAsked(String),
}

/// What the record is read through: the state folder, or a test's answer.
pub trait Look {
    /// The reuse for `head`, with `bases` the refs whose merges do not make it another head.
    fn reuse(&self, root: &Path, head: &str, bases: &[String]) -> Reuse;
}

/// The real reader: git's first-parent walk and the records of the repository's state folder.
pub struct Real;

impl Look for Real {
    fn reuse(&self, root: &Path, head: &str, bases: &[String]) -> Reuse {
        let git = Git::new(root);
        match chain(&git, head, bases) {
            Err(e) => Reuse::NotHeld(format!("the member's history could not be read ({e})")),
            Ok(shas) => reuse_of(
                &state_dir(crate::kept_names::For::Reading("the records of finished checks"), root),
                &shas,
            ),
        }
    }
}

/// [`Real`] over a `chain` (newest first) and the state folder: the first commit with a finished record decides; an unfinished or
/// unreadable one is remembered and the walk goes on, so a newer run that is still going never hides an older green one of the same code.
pub fn reuse_of(state: &Path, chain: &[String]) -> Reuse {
    let mut held_back: Option<String> = None;
    for sha in chain {
        match there(train_split::record_path(state, sha).metadata()) {
            There::Yes(m) if m.is_file() => {}
            There::Yes(_) | There::No => continue,
            There::NotKnown(e) => {
                held_back = held_back.or(Some(format!("whether {sha} has a record is not known ({e})")));
                continue;
            }
        }
        match train_split::read(state, sha) {
            SlowState::Green => return Reuse::Held(sha.clone()),
            SlowState::Failed(rows) => {
                return Reuse::Red { record: sha.clone(), rows };
            }
            SlowState::NotHeld(why) => held_back = held_back.or(Some(why)),
        }
    }
    Reuse::NotHeld(held_back.unwrap_or_else(|| {
        "no slow-row run is recorded for the member's head: its push starts one detached (`./dev check --pre-push --refs-from-stdin --set slow`)".into()
    }))
}

/// The reuse of the member behind a merge: its head is the second parent; `bases` are `origin/main` and the train (the first parent).
pub fn for_merge(root: &Path, parents: &[String], look: &dyn Look) -> Reuse {
    match parents {
        [train, member] => look.reuse(root, member, &["origin/main".to_string(), train.clone()]),
        _ => Reuse::NotAsked("the merge does not have two parents".into()),
    }
}

/// The line that says what the gate does with the record.
pub fn note(reuse: &Reuse) -> Option<String> {
    match reuse {
        Reuse::Held(rec) => Some(format!(
            "member slow rows: held by the green record of {}: the host tests of the member's own change are not run again; `overlap-tests` runs on the combined tree (decision 323)",
            rec.get(..9).unwrap_or(rec)
        )),
        Reuse::NotHeld(why) => Some(format!(
            "::warning::member slow rows NOT HELD: {why}. The gate runs the host tests itself (never a pass without them, ER-33)."
        )),
        Reuse::Red { .. } | Reuse::NotAsked(_) => None,
    }
}

/// The step of a red record: the member is refused with the rows and the next step; `None` for every other state.
pub fn refusal(reuse: &Reuse) -> Option<Step> {
    let Reuse::Red { record, rows } = reuse else { return None };
    Some(Step {
        text: vec![format!(
            "::error::merge check: the member's slow rows ({}) are RED in their recorded run: {}. Next step: fix on the member, push it (the push starts the slow rows again, detached), and run this again once `./dev ci landing-held --sha <head>` stops naming them.",
            record.get(..9).unwrap_or(record),
            rows.join(", ")
        )],
        data: json!({"outcome": "red", "record": record, "rows": rows}),
        exit: Exit::Findings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A finished record whose rows all passed, written the way a finished run's is (`train_split::finish`'s own format).
    fn finish(state: &Path, sha: &str, rows: &[&str]) {
        std::fs::create_dir_all(state.join("slow-rows")).unwrap();
        let rows: Vec<_> = rows.iter().map(|id| json!({"id": id, "verdict": "passed"})).collect();
        std::fs::write(
            train_split::record_path(state, sha),
            json!({"sha": sha, "finished": true, "rows": rows}).to_string(),
        )
        .unwrap();
    }

    fn chain_of(shas: &[&str]) -> Vec<String> {
        shas.iter().map(|s| s.to_string()).collect()
    }

    /// Green holds the rows; the record of an older commit of the chain (a merge of main on top) holds them too.
    #[test]
    fn a_green_record_of_the_head_or_of_a_commit_it_only_merged_main_into_is_held() {
        let d = tempfile::tempdir().unwrap();
        finish(d.path(), "old", &["tests crates"]);
        assert_eq!(reuse_of(d.path(), &chain_of(&["new", "old"])), Reuse::Held("old".into()));
        finish(d.path(), "new", &["tests crates"]);
        assert_eq!(reuse_of(d.path(), &chain_of(&["new", "old"])), Reuse::Held("new".into()));
    }

    /// A red record refuses, naming the rows; the older green one never hides a newer red.
    #[test]
    fn a_red_record_refuses_the_member_and_names_the_rows() {
        let d = tempfile::tempdir().unwrap();
        finish(d.path(), "old", &["tests crates"]);
        std::fs::write(
            train_split::record_path(d.path(), "new"),
            json!({"sha": "new", "finished": true, "rows": [{"id": "tests apps/dyno", "verdict": "failed"}]}).to_string(),
        )
        .unwrap();
        let r = reuse_of(d.path(), &chain_of(&["new", "old"]));
        assert_eq!(
            r,
            Reuse::Red {
                record: "new".into(),
                rows: vec!["tests apps/dyno".into()]
            }
        );
        let step = refusal(&r).unwrap();
        assert_eq!(step.exit, Exit::Findings);
        assert!(
            step.text[0].contains("tests apps/dyno") && step.text[0].contains("(new"),
            "{:?}",
            step.text
        );
        assert!(refusal(&Reuse::Held("a".into())).is_none());
    }

    /// Missing and unfinished are not held: never a pass (ER-33), the rows run.
    #[test]
    fn a_missing_or_still_running_record_is_not_held() {
        let d = tempfile::tempdir().unwrap();
        assert!(matches!(reuse_of(d.path(), &chain_of(&["new"])), Reuse::NotHeld(w) if w.contains("no slow-row run")));
        // A folder that cannot be looked at is no folder without a record.
        assert!(matches!(reuse_of(Path::new("a\0b"), &chain_of(&["new"])), Reuse::NotHeld(w) if w.contains("is not known")));
        train_split::start(d.path(), "new").unwrap();
        let r = reuse_of(d.path(), &chain_of(&["new"]));
        assert!(matches!(&r, Reuse::NotHeld(w) if w.contains("not finished")), "{r:?}");
        assert!(note(&r).unwrap().starts_with("::warning::"));
        assert!(
            train_split::held_rows(d.path(), "new").is_empty(),
            "an unfinished record holds no row"
        );
        // A record that is not for the file's own commit holds nothing either.
        std::fs::copy(
            train_split::record_path(d.path(), "new"),
            train_split::record_path(d.path(), "other"),
        )
        .unwrap();
        assert!(train_split::held_rows(d.path(), "other").is_empty());
    }

    #[test]
    fn the_gate_skips_exactly_the_rows_that_passed() {
        let d = tempfile::tempdir().unwrap();
        finish(d.path(), "h", &["tests crates"]);
        assert_eq!(train_split::held_rows(d.path(), "h"), ["tests crates"]);
        assert!(note(&Reuse::Held("h".into())).unwrap().contains("overlap-tests"));
    }

    #[test]
    fn a_merge_without_two_parents_asks_nothing() {
        struct Never;
        impl Look for Never {
            fn reuse(&self, _: &Path, _: &str, _: &[String]) -> Reuse {
                panic!("asked")
            }
        }
        assert!(matches!(for_merge(Path::new("x"), &["a".into()], &Never), Reuse::NotAsked(_)));
    }
}
