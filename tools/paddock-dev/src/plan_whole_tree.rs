//! The whole-tree test class in the run that gates main (rule NEW-whole-tree-tests-always-run): the `graph_` and `tree_` tests of
//! paddock-dev read every tracked file, so a change that reaches no paddock-dev file can still turn one red (landing run 11113,
//! 2026-12-20). A landing run (the full run of `./dev land`, the one that decides what reaches main) therefore adds them when its plan has
//! not reached paddock-dev in full, and only then:
//!
//! - **landing runs only** (trials and other branch runs do not pay; nothing reaches main without a landing run);
//! - **not for prose no audit reads** ([`crate::pre_push::gates::AUDIT_BLIND`], the one list; an empty change list is never blind, ER-33);
//! - **nothing extra when paddock-dev runs in full anyway** (its flag is set and the graph names no narrowing for it);
//! - the class filters come from [`crate::test_cost::Class::filter`] (ER-22), so a new class is in the set without an edit here.
//!
//! The leg this makes is Linux only (`narrow_workspace_legs` drops the host legs), split like the full Linux leg (`plan_ci`'s
//! `partition_nextest_legs` accepts it through the `whole_tree_class` leg mark) and without the lint steps (`part_extra` false: no
//! paddock-dev file changed, so Format, Clippy and Deny would only repeat main's).

use crate::pre_push::gates::AUDIT_BLIND;
use crate::test_cost::Class;
use serde_json::{Value, json};

/// The mode name the selection carries in `plan["graph"][id]["modes"]` when this module made it. Neither `smoke` nor `affected` on
/// purpose: `run_scope::Declared::complete` refuses a run that ran a smoke set of a project, and this class is an addition to what the
/// push to main needs (paddock-dev was not needed by the diff), not a cut of something needed, so the landing run stays complete (the
/// golden `ci_plan_declares_a_scope_that_is_complete_only_when_it_covers_a_push_to_main` is the control).
pub const MODE: &str = "whole-tree-class";

/// The nextest filterset of the class: every cost class's filter, one clause each.
pub fn class_filter() -> String {
    Class::ALL.iter().map(|c| c.filter()).collect::<Vec<_>>().join(" | ")
}

/// Whether every changed file is prose no audit reads (an empty list is not).
fn blind(changed: &[String]) -> bool {
    !changed.is_empty() && changed.iter().all(|f| AUDIT_BLIND.iter().any(|p| f.starts_with(p)))
}

/// Adds the class to the plan of a landing run. Returns the line to log when it changed the plan.
pub fn add_to_landing_plan(plan: &mut Value, changed: &[String], landing: bool) -> Option<String> {
    if !landing {
        return None;
    }
    if blind(changed) {
        return Some("whole-tree tests: not added, every changed file is prose no audit reads (AUDIT_BLIND)".to_string());
    }
    let filter = class_filter();
    let reached = plan["paddockDev"].as_bool().unwrap_or(false);
    let narrowed = plan["graph"].get("paddock-dev").is_some();
    if reached && !narrowed {
        return None;
    }
    if narrowed {
        // Reached through a narrowed selection (a smoke set or affected tests): the class joins its filterset.
        let before = plan["graph"]["paddock-dev"]["nextest"].as_str().unwrap_or("").to_string();
        if before.contains(&filter) {
            return None;
        }
        let joined = if before.is_empty() {
            filter
        } else {
            format!("({before}) | {filter}")
        };
        plan["graph"]["paddock-dev"]["nextest"] = json!(joined);
        plan["graph"]["paddock-dev"]["wholeTreeClass"] = json!(true);
        return Some("whole-tree tests: joined the narrowed selection of paddock-dev (landing run)".to_string());
    }
    plan["paddockDev"] = json!(true);
    plan["graph"]["paddock-dev"] = json!({
        "modes": [MODE],
        "narrow": {},
        "nextest": filter,
        "affectedOnly": false,
        "targets": [],
        "wholeTreeClass": true,
    });
    if let Some(why) = plan["why"].as_object_mut() {
        why.insert(
            "paddock-dev".into(),
            json!(["the whole-tree test class (graph_, tree_) reads every file and the landing run gates main"]),
        );
    }
    plan["packages"]["tools/paddock-dev"] = json!([]);
    Some("whole-tree tests: added to this landing run (paddock-dev not reached by the diff)".to_string())
}

/// Whether the plan's selection of paddock-dev is this class (the legs then split like the full leg and skip the lint steps).
pub fn is_class_run(plan: &Value) -> bool {
    plan["graph"]["paddock-dev"]["wholeTreeClass"].as_bool() == Some(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(f: &[&str]) -> Vec<String> {
        f.iter().map(|s| s.to_string()).collect()
    }

    fn untouched() -> Value {
        json!({"paddockDev": false, "graph": {}, "why": {}, "packages": {}})
    }

    #[test]
    fn a_landing_run_adds_the_class_for_a_docs_line_a_scss_file_and_an_app_file() {
        for f in ["docs/rules.md", "ui/projects/paddock-ui/scss/_x.scss", "apps/dyno/app/src/a.ts"] {
            let mut p = untouched();
            let line = add_to_landing_plan(&mut p, &files(&[f]), true);
            assert!(line.is_some_and(|l| l.contains("added")), "{f}");
            assert_eq!(p["paddockDev"], true, "{f}");
            let nextest = p["graph"]["paddock-dev"]["nextest"].as_str().unwrap();
            for c in Class::ALL {
                assert!(nextest.contains(&c.filter()), "{f}: {nextest}");
            }
            assert!(is_class_run(&p));
        }
    }

    #[test]
    fn a_trial_or_other_branch_run_adds_nothing() {
        let mut p = untouched();
        assert_eq!(add_to_landing_plan(&mut p, &files(&["apps/dyno/app/src/a.ts"]), false), None);
        assert_eq!(p, untouched());
    }

    #[test]
    fn prose_no_audit_reads_adds_nothing_but_an_empty_list_or_one_other_file_does() {
        let mut p = untouched();
        assert!(
            add_to_landing_plan(&mut p, &files(&["docs/adr/0001-x.md", "docs/plans/p.md"]), true).is_some_and(|l| l.contains("not added"))
        );
        assert_eq!(p, untouched());
        for set in [files(&[]), files(&["docs/adr/0001-x.md", "docs/rules.md"])] {
            let mut p = untouched();
            add_to_landing_plan(&mut p, &set, true);
            assert_eq!(p["paddockDev"], true, "{set:?}");
        }
    }

    #[test]
    fn paddock_dev_in_full_gets_nothing_extra_and_a_narrowed_selection_gets_the_class_once() {
        let mut full = json!({"paddockDev": true, "graph": {}, "why": {}, "packages": {}});
        assert_eq!(add_to_landing_plan(&mut full, &files(&["tools/paddock-dev/src/a.rs"]), true), None);
        assert_eq!(full["graph"], json!({}));
        let mut smoke = json!({"paddockDev": true, "graph": {"paddock-dev": {"modes": ["smoke"], "nextest": "test(/^contracts::/)"}}});
        assert!(add_to_landing_plan(&mut smoke, &files(&["docs/rules.md"]), true).is_some());
        let once = smoke["graph"]["paddock-dev"]["nextest"].as_str().unwrap().to_string();
        assert!(once.starts_with("(test(/^contracts::/)) | "), "{once}");
        assert_eq!(add_to_landing_plan(&mut smoke, &files(&["docs/rules.md"]), true), None);
        assert_eq!(smoke["graph"]["paddock-dev"]["nextest"], once.as_str());
    }

    #[test]
    fn the_class_leg_splits_like_the_full_linux_leg_and_a_plain_filtered_leg_stays_whole() {
        let leg = |marked: bool| {
            let mut l = json!({"os": crate::plan_ci::LINUX, "test_packages": "", "test_filter": class_filter(), "test_skip": ""});
            if marked {
                l["whole_tree_class"] = json!(true);
            }
            l
        };
        let split = crate::plan_ci::partition_nextest_legs(vec![leg(true)], crate::plan_ci::LINUX_PARTITIONS);
        assert_eq!(split.len(), crate::plan_ci::LINUX_PARTITIONS);
        assert!(split.iter().all(|l| l["test_filter"] == class_filter().as_str()));
        assert_eq!(
            crate::plan_ci::partition_nextest_legs(vec![leg(false)], crate::plan_ci::LINUX_PARTITIONS).len(),
            1
        );
    }
}
