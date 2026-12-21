//! The plan side of the switch-on (ADR 0116 §5, §6): which packages each runner class can skip, and what that does to the legs of the
//! `crate` and `paddock-dev` jobs. `ci test-cache plan` writes a [`ReusePlan`] (one step, the only one that holds the key: C141);
//! `./dev plan --ci` reads it ([`ENV_FILE`]) and calls [`apply`] on each job's legs.
//!
//! What it changes, and what it must not:
//! - a leg that runs the whole workspace gets `test_cache_env`: each reusable package with the digest of the environment its record's tests
//!   were launched with ([`super::launch_env`]). The plan job is not the process that starts nextest, so it cannot compare environments;
//!   the leg's own launch (`ci test-cache launch`, [`kept`]) leaves out only the packages whose digest equals its own, as a nextest filterset
//!   `not (package(=a) | ...)` that the step ANDs with its own filter. A leg with a `-p` package list (hostTests) is left alone: it
//!   could not add a package back whose environment differs;
//! - only a class whose tools the image pins is planned at all ([`super::key::REUSED_CLASSES`]);
//! - `test_filter` is never touched, so the plan's `whole` stays true (reuse narrows nothing the run declares: the reused targets are
//!   covered by their exact-key pass, named in the declared scope's `reused` map and in the verdict);
//! - a leg narrowed by `test_filter` (a hostTests module filter or a member run's filter) reuses only a pass recorded under that same
//!   filter (the filter is part of the key, ADR 0116 amendment, user decision 97), so the plan is by runner class, then filter, then
//!   package; a filter the plan was not asked about (a member run's own) has no entry, so its leg runs everything;
//! - a leg whose package list a filter also narrows keeps the filter: only the packages left in the list run, under the same filter;
//! - the Linux leg of the `crate` job runs no tests there (the coverage job runs them whole, decision D4), so it is left alone.
//!
//! A job is never switched off in phase 1: every leg also runs clippy (and fmt), which are phase 2 targets (decision D2). The declared
//! scope's `reused` map ([`crate::run_scope::Declared::with_reused`]) holds the reused targets per leg, and `complete()` already counts
//! a job as covered when it ran or was reused, so the day a leg's only work is cached it can be dropped here without touching the reader.

use super::key::normalize_filter;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The environment variable that names the file `ci test-cache plan` wrote (a path); absent or unreadable means no reuse (fail open).
pub const ENV_FILE: &str = "PLAN_TEST_CACHE_FILE";

/// The runner class of a `runs-on` label of the plan's legs (`ubuntu-latest`, `windows-latest`, `macos-latest`).
pub fn class_of_runner(os: &str) -> &'static str {
    match os {
        "windows-latest" => "Windows-X64",
        "macos-latest" => "macOS-ARM64",
        _ => "Linux-X64",
    }
}

/// What a reusable package rests on: the note that names the pass (`rust:crates/a@Linux-X64 from run 8635`) and the digest of the
/// environment that pass's tests were launched with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reuse {
    /// The note: target, class and run.
    pub note: String,
    /// The launch environment digest of the record ([`super::launch_env`]); never empty.
    pub env: String,
}

/// The packages each runner class may skip under each filter, with what each rests on: class, then filter
/// (normalized, [`super::key::normalize_filter`]; empty for a whole-package run), then package, then [`Reuse`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReusePlan {
    /// By runner class, then filter, then package name.
    pub by_class: BTreeMap<String, BTreeMap<String, BTreeMap<String, Reuse>>>,
}

impl ReusePlan {
    /// The plan as JSON.
    pub fn json(&self) -> Value {
        let leaf = |r: &Reuse| json!({"note": r.note, "env": r.env});
        let m: BTreeMap<_, BTreeMap<_, BTreeMap<_, Value>>> = self
            .by_class
            .iter()
            .map(|(c, f)| {
                let f = f
                    .iter()
                    .map(|(f, p)| (f.clone(), p.iter().map(|(p, r)| (p.clone(), leaf(r))).collect()))
                    .collect();
                (c.clone(), f)
            })
            .collect();
        json!(m)
    }

    /// The plan out of the file's text; anything that is not a class-to-filter-to-package-to-{note, env} map is an error, never "no reuse" read as a plan.
    pub fn parse(text: &str) -> Result<ReusePlan, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("the test-cache plan is not JSON: {e}"))?;
        let classes = v.as_object().ok_or("the test-cache plan is not an object")?;
        let mut by_class = BTreeMap::new();
        for (class, filters) in classes {
            let filters = filters
                .as_object()
                .ok_or_else(|| format!("the test-cache plan's {class} is not an object"))?;
            let mut by_filter = BTreeMap::new();
            for (filter, pk) in filters {
                let pk = pk
                    .as_object()
                    .ok_or_else(|| format!("the test-cache plan's {class}/{filter:?} is not an object"))?;
                let mut m = BTreeMap::new();
                for (package, leaf) in pk {
                    let text = |k: &str| leaf[k].as_str().filter(|n| !n.is_empty());
                    let (Some(note), Some(env)) = (text("note"), text("env")) else {
                        return Err(format!(
                            "the test-cache plan's {class}/{filter:?}/{package} has no note or no launch environment"
                        ));
                    };
                    m.insert(
                        package.clone(),
                        Reuse {
                            note: note.to_string(),
                            env: env.to_string(),
                        },
                    );
                }
                by_filter.insert(filter.clone(), m);
            }
            by_class.insert(class.clone(), by_filter);
        }
        Ok(ReusePlan { by_class })
    }
}

/// What [`apply`] did: the legs, and the reused targets per leg (`crate@macos-latest` and its notes) for the declared scope.
pub struct Applied {
    /// The legs, edited.
    pub legs: Vec<Value>,
    /// Per leg (`<job>@<os>`), one note per reused package.
    pub reused: BTreeMap<String, Vec<String>>,
}

/// The nextest filterset that leaves `packages` out.
pub fn exclude(packages: &[&String]) -> String {
    format!(
        "not ({})",
        packages.iter().map(|p| format!("package(={p})")).collect::<Vec<_>>().join(" | ")
    )
}

/// The packages a leg may leave out when its tests are launched with the environment `launch`, and those it must run though a record exists:
/// `reuse` is the leg's `test_cache_env` (package to the digest its record's tests were launched with). The one comparison (ER-22), made at
/// the launch because only there is the environment known. An empty `launch` keeps nothing (ER-33).
pub fn kept(reuse: &BTreeMap<String, String>, launch: &str) -> (Vec<String>, Vec<String>) {
    let (keep, run): (Vec<_>, Vec<_>) = reuse.iter().partition(|(_, env)| !launch.is_empty() && env.as_str() == launch);
    (
        keep.into_iter().map(|(p, _)| p.clone()).collect(),
        run.into_iter().map(|(p, _)| p.clone()).collect(),
    )
}

/// Applies `plan` to the legs of `job` (`crate` or `paddock-dev`). `linux_tests`: whether the Linux leg runs this workspace's tests
/// itself (false for the `crate` job: the coverage job does).
pub fn apply(legs: Vec<Value>, job: &str, plan: &ReusePlan, linux_tests: bool) -> Applied {
    let mut reused: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let legs = legs
        .into_iter()
        .map(|mut leg| {
            let os = leg["os"].as_str().unwrap_or("").to_string();
            let class = class_of_runner(&os);
            if leg["test_skip"].as_str() == Some("true")
                || (class == "Linux-X64" && !linux_tests)
                || !super::key::REUSED_CLASSES.contains(&class)
            {
                return leg;
            }
            let filter = normalize_filter(leg["test_filter"].as_str().unwrap_or(""));
            let Some(skip) = plan.by_class.get(class).and_then(|f| f.get(&filter)).filter(|m| !m.is_empty()) else {
                return leg;
            };
            // A leg with a package list cannot add back a package whose environment differs at its launch: it is left alone.
            if leg["test_packages"].as_str().is_some_and(|p| !p.trim().is_empty()) {
                return leg;
            }
            let env: BTreeMap<&String, &String> = skip.iter().map(|(p, r)| (p, &r.env)).collect();
            leg["test_cache_env"] = json!(json!(env).to_string());
            let notes: Vec<String> = skip.values().map(|r| r.note.clone()).collect();
            reused.insert(format!("{job}@{os}"), notes);
            leg
        })
        .collect();
    Applied { legs, reused }
}
