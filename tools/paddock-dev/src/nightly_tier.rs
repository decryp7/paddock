//! The nightly tier (build decision 797, 2026-12-19): what a landing run leaves to the nightly, decided by one reader.
//!
//! A landing's `ci.yml` run is the counting run of the exact commit (ER-8); it should cost what the change can break. Two kinds of work
//! that read the whole tree wait for the nightly, which runs everything fresh (ER-8) and whose red stops the line (ER-63):
//!
//! - the **whole-tree tests of paddock-dev** (the `graph_` and `tree_` cost classes of ADR 0121 and the `member-audits` profile of
//!   `tools/paddock-dev/.config/nextest.toml`): a landing runs them only when a changed file is one of `[dev_tool] inputs` (the planner, the
//!   repository graph and model, the profile that selects them);
//! - the **conformance checks** that scan every source file (`[conformance] checks`): a landing runs one only when a changed file matches
//!   `[conformance] reads`; a check not listed always runs.
//!
//! The run's role decides whether the tier applies ([`applies`]: a landing, a trial of one, a push to main; never the nightly, a tag or a
//! release's gates, which are `full_os` runs). A change that cannot be read (no base) runs everything (fail closed), and a skip is
//! always said (`skipped: nightly tier: ...`), never a pass (ER-33). The register is `docs/nightly-tier.toml`, read only here (ER-22).

use crate::ci_runs::role::Role;
use paddock_repo_graph::model::glob;
use std::collections::BTreeSet;

/// The register, relative to the repository root.
pub const REGISTER: &str = "docs/nightly-tier.toml";
/// The user decision that made the tier.
pub const DECISION: u32 = 797;
/// The words a skip is said with (one spelling for the planner's notice and the conformance step's).
pub const SKIPPED: &str = "skipped: nightly tier";
/// The nextest profile whose `default-filter` is the one list of the repository-wide audits (ER-42).
const AUDIT_PROFILE: &str = "member-audits";
/// The test-name classes that read the whole tree (ADR 0121: `graph_` runs `cargo metadata`, `tree_` reads every tracked file).
const CLASSES: &str = "test(/(^|::)(graph|tree)_[^:]*$/)";

/// What the register declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Register {
    /// Globs of the files whose change makes a landing run paddock-dev's whole-tree tests.
    pub dev_tool_inputs: Vec<String>,
    /// The conformance checks a landing runs only when a changed file matches [`Register::conformance_reads`].
    pub conformance_checks: Vec<String>,
    /// Globs of the files those checks read.
    pub conformance_reads: Vec<String>,
}

/// What a landing does with a tiered piece of work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    /// Whether the work runs in this run.
    pub run: bool,
    /// Why, in one line.
    pub why: String,
}

impl Register {
    /// Parses the register text; an unknown key or an empty list is an error, never an empty tier (ER-33).
    pub fn parse(text: &str) -> Result<Register, String> {
        let t: toml::Table = text.parse().map_err(|e| format!("{REGISTER} is not TOML: {e}"))?;
        if let Some(k) = t.keys().find(|k| !["dev_tool", "conformance"].contains(&k.as_str())) {
            return Err(format!("{REGISTER}: unknown table {k:?} (tables: dev_tool, conformance)"));
        }
        let list = |table: &str, key: &str| -> Result<Vec<String>, String> {
            let what = format!("{REGISTER}: [{table}] {key}");
            let t = t
                .get(table)
                .and_then(toml::Value::as_table)
                .ok_or_else(|| format!("{REGISTER}: the [{table}] table is missing"))?;
            if let Some(k) = t.keys().find(|k| !["inputs", "checks", "reads"].contains(&k.as_str())) {
                return Err(format!("{REGISTER}: [{table}] has an unknown key {k:?}"));
            }
            let out: Vec<String> = t
                .get(key)
                .and_then(toml::Value::as_array)
                .ok_or_else(|| format!("{what} is missing or not a list"))?
                .iter()
                .map(|v| v.as_str().filter(|s| !s.trim().is_empty()).map(str::to_string))
                .collect::<Option<_>>()
                .ok_or_else(|| format!("{what} holds something that is not a word"))?;
            if out.is_empty() {
                return Err(format!(
                    "{what} is empty (an empty tier would be a silent skip of nothing: remove the table instead)"
                ));
            }
            Ok(out)
        };
        Ok(Register {
            dev_tool_inputs: list("dev_tool", "inputs")?,
            conformance_checks: list("conformance", "checks")?,
            conformance_reads: list("conformance", "reads")?,
        })
    }

    /// The register of the checkout at `root`.
    pub fn read(root: &std::path::Path) -> Result<Register, String> {
        let text = std::fs::read_to_string(root.join(REGISTER)).map_err(|e| format!("{REGISTER} cannot be read: {e}"))?;
        Register::parse(&text)
    }
}

/// Whether the tier applies to a run of `role` (`full_os`: the nightly, a tag, a release's gates, an app's own gates).
pub fn applies(role: Role, full_os: bool) -> bool {
    !full_os && matches!(role, Role::Landing | Role::Trial | Role::Main)
}

/// [`applies`] for the run `env` describes (CI's environment). A run on main is the nightly's own (a schedule, or its manual dispatch,
/// which the role reader also calls `main`) unless it is a push: only a push to main is tiered.
pub fn applies_in(env: &dyn Fn(&str) -> Option<String>) -> bool {
    let role = crate::ci_runs::role::of_env(env);
    applies(role, crate::plan_ci::full_os(env)) && (role != Role::Main || env("GITHUB_EVENT_NAME").as_deref() == Some("push"))
}

/// The first of `changed` that one of `globs` matches.
pub fn first_match<'a>(globs: &[String], changed: &'a [String]) -> Option<&'a str> {
    changed
        .iter()
        .map(String::as_str)
        .find(|f| globs.iter().any(|g| glob::matches(g, f)))
}

/// Whether a landing runs paddock-dev's whole-tree tests: when the tier does not apply, when the change cannot be read (`None`), or when
/// a changed file is one of the register's inputs.
pub fn dev_tool(reg: &Register, applies: bool, changed: Option<&[String]>) -> Decision {
    if !applies {
        return Decision {
            run: true,
            why: "this run is not a landing's: every test runs".into(),
        };
    }
    let Some(changed) = changed else {
        return Decision {
            run: true,
            why: "the change cannot be read (no base), so every test runs".into(),
        };
    };
    match first_match(&reg.dev_tool_inputs, changed) {
        Some(f) => Decision {
            run: true,
            why: format!("{f} is one of the planner's, graph's or model's inputs ({REGISTER}), so the whole-tree tests run"),
        },
        None => Decision {
            run: false,
            why: format!(
                "{SKIPPED}: paddock-dev's whole-tree tests (the graph_ and tree_ classes and the member-audits profile) run in the nightly; no changed file is one of [dev_tool] inputs in {REGISTER} (user decision {DECISION})"
            ),
        },
    }
}

/// The nextest filterset that leaves out paddock-dev's whole-tree tests: the cost classes and the `member-audits` profile's filter, read
/// from the text of `.config/nextest.toml`.
pub fn skip_filter(nextest_toml: &str) -> Result<String, String> {
    let doc: toml::Table = nextest_toml.parse().map_err(|e| format!("nextest.toml is not TOML: {e}"))?;
    let audits = doc
        .get("profile")
        .and_then(|p| p.get(AUDIT_PROFILE))
        .and_then(|p| p.get("default-filter"))
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .ok_or_else(|| format!("profile {AUDIT_PROFILE} has no default-filter in .config/nextest.toml"))?;
    Ok(format!("not ({CLASSES} | ({audits}))"))
}

/// The conformance checks a landing skips, each with why (empty when the tier does not apply or the change cannot be read).
pub fn conformance_skips(reg: &Register, applies: bool, changed: Option<&[String]>) -> Vec<(String, String)> {
    let (true, Some(changed)) = (applies, changed) else {
        return Vec::new();
    };
    if first_match(&reg.conformance_reads, changed).is_some() {
        return Vec::new();
    }
    reg.conformance_checks
        .iter()
        .map(|c| (c.clone(), format!("{SKIPPED}: {c} runs in the nightly; no changed file matches [conformance] reads in {REGISTER} (user decision {DECISION})")))
        .collect()
}

/// The conformance check ids the tier skips in this run (empty: none), each said with `skipped: nightly tier` on `say`. The run's role and
/// full-os-ness come from `env`, the changed files from git (`PADDOCK_BASE_REF`, else `origin/main`, to `HEAD`); a register or a change
/// that cannot be read skips nothing and says why (fail closed, ER-33).
pub fn conformance_skip_ids(root: &std::path::Path, env: &dyn Fn(&str) -> Option<String>, say: &mut dyn FnMut(&str)) -> BTreeSet<String> {
    if !applies_in(env) {
        return BTreeSet::new();
    }
    let reg = match Register::read(root) {
        Ok(r) => r,
        Err(e) => {
            say(&format!("::warning::nightly tier: {e}; every conformance check runs"));
            return BTreeSet::new();
        }
    };
    let base = crate::check::baseline::target_ref(None);
    let history = paddock_repo_graph::GitHistory::new(root, std::time::Duration::from_secs(120));
    let changed = match paddock_repo_graph::History::changed_files(&history, &base, "HEAD") {
        Ok(c) => Some(c),
        Err(e) => {
            say(&format!(
                "::warning::nightly tier: the files changed since {base} cannot be read ({e}); every conformance check runs"
            ));
            None
        }
    };
    let skipped = conformance_skips(&reg, true, changed.as_deref());
    for (_, why) in &skipped {
        say(&format!("::notice::{why}"));
    }
    skipped.into_iter().map(|(id, _)| id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = r#"
[dev_tool]
inputs = ["tools/paddock-dev/src/plan*.rs", "docs/repo-graph.toml"]

[conformance]
checks = ["C30", "C71"]
reads = ["**/*.rs", "conformance/**"]
"#;

    fn files(f: &[&str]) -> Vec<String> {
        f.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_register_is_read_and_a_wrong_one_is_an_error_never_an_empty_tier() {
        let r = Register::parse(TEXT).unwrap();
        assert_eq!(r.conformance_checks, ["C30", "C71"]);
        assert_eq!(r.dev_tool_inputs.len(), 2);
        assert!(
            Register::parse("[dev_tool]\ninputs = []\n[conformance]\nchecks=[\"C1\"]\nreads=[\"x\"]").is_err(),
            "an empty list"
        );
        assert!(Register::parse(&format!("{TEXT}\n[extra]\nx = 1")).is_err(), "an unknown table");
        assert!(Register::parse("[dev_tool]\ninputs = [\"a\"]").is_err(), "a missing table");
        assert!(Register::parse("not toml [").is_err());
    }

    #[test]
    fn the_repositorys_own_register_parses_and_its_dev_tool_inputs_name_the_planner_and_the_model() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let r = Register::read(&root).unwrap();
        for f in [
            "tools/paddock-dev/src/plan.rs",
            "tools/paddock-dev/src/plan_graph/mod.rs",
            "tools/paddock-dev/src/repo_model/mod.rs",
            "crates/paddock-repo-graph/src/model/mod.rs",
            "docs/repo-graph.toml",
            "tools/paddock-dev/.config/nextest.toml",
        ] {
            assert!(
                first_match(&r.dev_tool_inputs, &files(&[f])).is_some(),
                "{f} makes a landing run the whole-tree tests"
            );
        }
        assert!(first_match(&r.dev_tool_inputs, &files(&["apps/dyno/app/src/main.rs", "docs/lessons.md"])).is_none());
    }

    #[test]
    fn the_tier_applies_to_a_landing_a_trial_and_main_and_never_to_a_full_run() {
        for role in [Role::Landing, Role::Trial, Role::Main] {
            assert!(applies(role, false), "{role:?}");
            assert!(
                !applies(role, true),
                "{role:?} on a full-os run (a tag, a release gate) runs everything"
            );
        }
        for role in [Role::Scheduled, Role::Rule54, Role::Other] {
            assert!(!applies(role, false), "{role:?}: the nightly and every other run test everything");
        }
    }

    #[test]
    fn a_run_on_main_is_tiered_only_when_it_is_a_push() {
        let env = |event: &'static str| {
            move |k: &str| {
                (k == "GITHUB_REF")
                    .then(|| "refs/heads/main".to_string())
                    .or((k == "GITHUB_EVENT_NAME").then(|| event.to_string()))
            }
        };
        assert!(applies_in(&env("push")));
        for event in ["schedule", "workflow_dispatch"] {
            assert!(
                !applies_in(&env(event)),
                "{event} on main is the nightly's (or a manual run's): everything runs"
            );
        }
    }

    #[test]
    fn a_landing_runs_the_whole_tree_tests_only_for_a_change_to_their_inputs_and_says_which() {
        let r = Register::parse(TEXT).unwrap();
        let skip = dev_tool(&r, true, Some(&files(&["apps/dyno/README.md", "crates/paddock-ui/src/lib.rs"])));
        assert!(!skip.run && skip.why.contains(SKIPPED), "{}", skip.why);
        let run = dev_tool(&r, true, Some(&files(&["x.md", "tools/paddock-dev/src/plan_graph.rs"])));
        assert!(run.run && run.why.contains("plan_graph.rs"), "{}", run.why);
        // Positive controls: a run the tier does not apply to, and a change nobody can read, run them.
        assert!(dev_tool(&r, false, Some(&files(&["x.md"]))).run);
        let unreadable = dev_tool(&r, true, None);
        assert!(unreadable.run && unreadable.why.contains("cannot be read"), "{}", unreadable.why);
    }

    #[test]
    fn the_skip_filter_leaves_out_the_cost_classes_and_the_member_audits_profile() {
        let nextest = "[profile.member-audits]\ndefault-filter = '''\n(binary(it) & test(/^a::/))\n| test(/::no_source_file_/)\n'''\n";
        let f = skip_filter(nextest).unwrap();
        assert!(f.starts_with("not ("), "{f}");
        assert!(
            f.contains("(graph|tree)_") && f.contains("test(/^a::/)") && f.contains("no_source_file_"),
            "{f}"
        );
        assert!(
            skip_filter("[profile.ci]\nretries = 1\n").is_err(),
            "no audit profile: the filter cannot be made (ER-33)"
        );
        // The repository's own file gives a filter too.
        let own = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".config/nextest.toml")).unwrap();
        assert!(skip_filter(&own).unwrap().contains("check_c"), "the live audits are in it");
    }

    #[test]
    fn a_landing_skips_a_scanning_check_unless_a_file_it_reads_changed() {
        let r = Register::parse(TEXT).unwrap();
        let docs = files(&["docs/lessons.md", "icons/a.svg"]);
        let skipped = conformance_skips(&r, true, Some(&docs));
        assert_eq!(skipped.iter().map(|(c, _)| c.as_str()).collect::<Vec<_>>(), ["C30", "C71"]);
        assert!(skipped[0].1.contains(SKIPPED), "{}", skipped[0].1);
        assert!(
            conformance_skips(&r, true, Some(&files(&["crates/a/src/lib.rs"]))).is_empty(),
            "a source file is read by both"
        );
        assert!(conformance_skips(&r, false, Some(&docs)).is_empty(), "the nightly runs every check");
        assert!(
            conformance_skips(&r, true, None).is_empty(),
            "an unreadable change runs every check"
        );
    }
}
