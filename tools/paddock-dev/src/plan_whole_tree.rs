//! The whole-tree test class in the run that gates main (rule 132). The `graph_` and `tree_` tests of
//! paddock-dev read every tracked file, so a change that reaches no paddock-dev file can still turn one red. Landing run 11113
//! (2026-12-20) was red on four of them and did run them: a computed `import()` in a spec widened its plan to everything (docs/lessons.md,
//! "A computed import in a spec turned a landing red"). It was caught by that accident only. This module closes the case without the
//! accident: it was found by reading that case, not by a landing that escaped. A landing run (the full run of `./dev land`, the one that
//! decides what reaches main) adds the class when its plan has not reached paddock-dev in full, and only then:
//!
//! - **landing runs only** (trials and other branch runs do not pay; nothing reaches main without a landing run);
//! - **not for prose no audit reads** ([`crate::test_cost::AUDIT_BLIND`], the one list; an empty change list is never blind, ER-33);
//! - **nothing extra when paddock-dev runs in full anyway** (its flag is set and the graph names no narrowing for it);
//! - the class filters come from [`crate::test_cost::Class::filter`] (ER-22), so a new class is in the set without an edit here.
//!
//! The leg this makes is Linux only (`narrow_workspace_legs` drops the host legs), split like the full Linux leg ([`partition_legs`])
//! and without the lint steps (`part_extra` false) only when this module made the paddock-dev entry itself: no paddock-dev file
//! changed, so Format, Clippy and Deny would only repeat main's. When paddock-dev was already narrowed to affected tests, the class is
//! joined to that selection and the leg stays whole with its lint steps, as before.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::test_cost::{AUDIT_BLIND, Class};
use serde_json::{Value, json};

/// The mode name the selection carries in `plan["graph"][id]["modes"]` when this module made it. Neither `smoke` nor `affected` on
/// purpose: `run_scope::Declared::complete` refuses a run that ran a smoke set of a project, and this class is an addition to what the
/// push to main needs (paddock-dev was not needed by the diff), not a cut of something needed, so the landing run stays complete (the
/// golden `ci_plan_declares_a_scope_that_is_complete_only_when_it_covers_a_push_to_main` is the control).
pub const MODE: &str = "whole-tree-class";

/// Tests that walk or read the whole tree and keep their names, so a developer's push (which leaves the `graph_` and `tree_` prefixes
/// out of `tests tools/paddock-dev`, decision 450) still runs them as before, and the landing run's class holds them too: they run in
/// both places. By full test name (`<module>::<test>` of the `paddock-dev::it` binary); a test that walks the tree and is not named
/// here or by a class prefix is a gap the audit `tree::tree_a_test_that_reads_the_real_tree_model_is_named_for_the_whole_tree_class`
/// does not see (it reads model builders only, and names that blind spot).
pub const WALKERS: &[&str] = &[
    "locks::every_tracked_lockfile_outside_the_golden_fixture_is_a_target",
    "job_model::the_check_reads_the_real_tree_and_finds_no_model_problem",
    "test_results_producers::every_nextest_ci_profile_writes_junit",
];

/// The nextest filterset of the class: every cost class's filter and the [`WALKERS`] by exact name, one clause each.
pub fn class_filter() -> String {
    Class::ALL
        .iter()
        .map(|c| c.filter())
        .chain(WALKERS.iter().map(|n| format!("test(={n})")))
        .collect::<Vec<_>>()
        .join(" | ")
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
        return Some("whole-tree tests: joined the narrowed selection of paddock-dev (landing run)".to_string());
    }
    plan["paddockDev"] = json!(true);
    plan["graph"]["paddock-dev"] = json!({
        "modes": [MODE],
        "narrow": {},
        "nextest": filter,
        "affectedOnly": false,
        "targets": [],
    });
    if let Some(why) = plan["why"].as_object_mut() {
        why.insert(
            "paddock-dev".into(),
            json!(["the whole-tree test class (graph_, tree_) reads every file and the landing run gates main"]),
        );
    }
    crate::plan::reach_workspace_in_full(plan, "tools/paddock-dev");
    Some("whole-tree tests: added to this landing run (paddock-dev not reached by the diff)".to_string())
}

/// The plan job's output that says [`runs_whole`].
/// Its name ends in `_legs`, because the job model (`paddock_ci_config::jobs`) then knows that it names no project.
pub const WHOLE_OUTPUT: &str = "paddock_dev_whole_legs";

/// Whether the jobs `paddock-dev` run the tool's whole suite. The job `conformance` then leaves out the phase `toolTests` of its contract, which
/// builds the same tests to run 28 of them (roadmap 2065). A suite that is narrowed in any way, the class of this module included, doesn't count.
pub fn runs_whole(plan: &Value) -> bool {
    plan["paddockDev"] == json!(true)
        && plan["graph"].get("paddock-dev").is_none()
        && plan["filters"]["paddockDev"].as_str().is_none_or(str::is_empty)
}

/// Whether this module made the plan's whole selection of paddock-dev (modes exactly [`MODE`]): a selection that was narrowed to
/// affected tests or a smoke set and only joined by the class is not, and keeps its own lint steps.
pub fn is_class_run(plan: &Value) -> bool {
    plan["graph"]["paddock-dev"]["modes"] == json!([MODE])
}

/// The paddock-dev legs of `plan` split into `parts` Linux partitions. A class-only selection ([`is_class_run`]) marks its legs
/// `whole_tree_class` (so [`crate::plan_ci::partition_nextest_legs`] splits a filtered leg) and then sets `part_extra` to "false" on every
/// part, which is what ci.yml reads to skip Lockfile, Format, Clippy and Deny; any other selection goes through unchanged.
pub fn partition_legs(plan: &Value, mut legs: Vec<Value>, parts: usize) -> Vec<Value> {
    let class_run = is_class_run(plan);
    if class_run {
        legs.iter_mut().for_each(|l| l["whole_tree_class"] = json!(true));
    }
    let mut legs = crate::plan_ci::partition_nextest_legs(legs, parts);
    if class_run {
        legs.iter_mut().for_each(|l| l["part_extra"] = json!("false"));
    }
    legs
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

    /// Roadmap 2065, C: the job `conformance` leaves the tool's contract tests to the jobs `paddock-dev` only when these run the whole suite.
    #[test]
    fn the_tools_whole_suite_runs_only_when_it_is_reached_and_nothing_narrows_it() {
        let whole = json!({"paddockDev": true, "graph": {}, "why": {}, "packages": {}, "filters": {"paddockDev": ""}});
        let mut class = untouched();
        add_to_landing_plan(&mut class, &files(&["apps/dyno/app/src/a.ts"]), true);
        let mut smoke = whole.clone();
        smoke["graph"]["paddock-dev"] = json!({"modes": ["smoke"], "nextest": "test(/^contracts::/)"});
        let mut filtered = whole.clone();
        filtered["filters"]["paddockDev"] = json!("package(=paddock-slots)");
        for (what, plan, want) in [
            ("reached", &whole, true),
            ("not reached", &untouched(), false),
            ("a landing added the whole-tree class alone", &class, false),
            ("a small set", &smoke, false),
            ("some packages", &filtered, false),
            ("a plan that says nothing", &json!({}), false),
        ] {
            assert_eq!(runs_whole(plan), want, "{what}");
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
        let split = crate::plan_ci::partition_nextest_legs(vec![leg(true)], crate::plan_ci::TOOL_LINUX_PARTITIONS);
        assert_eq!(split.len(), crate::plan_ci::TOOL_LINUX_PARTITIONS);
        assert!(split.iter().all(|l| l["test_filter"] == class_filter().as_str()));
        assert_eq!(
            crate::plan_ci::partition_nextest_legs(vec![leg(false)], crate::plan_ci::TOOL_LINUX_PARTITIONS).len(),
            1
        );
    }

    #[test]
    fn only_a_selection_this_module_made_skips_the_lint_steps_and_a_narrowed_one_keeps_them() {
        let leg = |filter: &str| json!({"os": crate::plan_ci::LINUX, "test_packages": "", "test_filter": filter, "test_skip": "", "part_extra": ""});
        // The module's own selection: every part, no lint on any of them.
        let mut own = untouched();
        add_to_landing_plan(&mut own, &files(&["apps/dyno/app/src/a.ts"]), true);
        assert!(is_class_run(&own));
        let parts = partition_legs(&own, vec![leg(&class_filter())], crate::plan_ci::TOOL_LINUX_PARTITIONS);
        assert_eq!(parts.len(), crate::plan_ci::TOOL_LINUX_PARTITIONS);
        assert!(parts.iter().all(|l| l["part_extra"] == "false"), "{parts:?}");
        // paddock-dev already narrowed to affected tests (a change only in a test file): the class joins, the leg stays whole and its
        // lint steps are not switched off (part_extra untouched).
        let mut narrowed =
            json!({"paddockDev": true, "graph": {"paddock-dev": {"modes": ["affected"], "nextest": "binary_id(paddock-dev::it)"}}});
        assert!(add_to_landing_plan(&mut narrowed, &files(&["tools/paddock-dev/tests/it/x.rs"]), true).is_some());
        assert!(!is_class_run(&narrowed));
        let kept = partition_legs(
            &narrowed,
            vec![leg("binary_id(paddock-dev::it) | graph_")],
            crate::plan_ci::TOOL_LINUX_PARTITIONS,
        );
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0]["part_extra"], "", "{kept:?}");
    }
}
