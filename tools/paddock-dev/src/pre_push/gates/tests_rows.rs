// Extracted from gates.rs (user decision 417): one file per gate row, so a row changes in one place.
use super::super::skip::{NotHere, SkipReason};
use super::{
    Change, Facts, Gate, Need, Planned, app_of_workspace, build_dir, dev_run, gate, inactive_app, is_gate_workspace, strs,
    touched_workspaces,
};
use serde_json::Value;
use std::collections::BTreeSet;

/// The member gate's test row: this program's `ci test-cache run` (ADR 0116, ER-49), which runs CI's `ci` profile nextest command ([`crate::test_cache::cmd`], `--no-tests=fail` unless reuse left nothing to run, every feature in `crates`, an app's own nextest configuration) with each package
/// whose inputs did not change since a green run left out and its pass stored when it passes whole. Reuse is on only when
/// `docs/test-cache.toml` has recorded two clean shadow runs; until then every package runs and the passes are recorded (shadow). The build
/// folder goes in as cargo configuration (`--build-dir`), never as `CARGO_TARGET_DIR` (sccache hashes it).
pub(super) fn test_cache_args(ws: &str, facts: &Facts, filter: &str) -> Vec<String> {
    let dir = (facts.target_dir.is_some() || facts.kept_targets.is_some()).then(|| build_dir(facts, ws, None));
    test_cache_command(ws, dir.as_deref(), facts.nextest_config.get(ws).map(String::as_str), filter)
}

/// The one builder of the `ci test-cache run` arguments of a host-test row, from plain values: the local rows reach it through
/// [`test_cache_args`] and the remote gate job (`ci gate-run`) calls it with the CI runner's own values (no build folder; the app's
/// `nextestConfig`, repository-relative), so a remote row runs the command a local one does (ER-22, ER-49).
pub fn test_cache_command(ws: &str, build_dir: Option<&str>, nextest_config: Option<&str>, filter: &str) -> Vec<String> {
    let mut args = strs(&["ci", "test-cache", "run", "--workspace", ws]);
    if let Some(dir) = build_dir {
        args.extend(["--build-dir".to_string(), dir.to_string()]);
    }
    if let Some(cfg) = nextest_config {
        let up = "../".repeat(ws.split('/').filter(|p| !p.is_empty()).count());
        args.extend(["--nextest-config".to_string(), format!("{up}{cfg}")]);
    }
    if !filter.trim().is_empty() {
        args.extend(["--filter".to_string(), filter.to_string()]);
    }
    args
}

/// `args` (a [`test_cache_args`] list) with its `--filter` set to `filter` (added when there is none, removed when `filter` is empty).
pub fn with_filter(args: &[String], filter: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--filter" {
            it.next();
        } else {
            out.push(a.clone());
        }
    }
    if !filter.trim().is_empty() {
        out.extend(["--filter".to_string(), filter.to_string()]);
    }
    out
}

/// The tests of `ws` its host run selects: the plan's reached packages as CI's member run narrows them ([`Facts::test_filters`]).
pub(super) fn reached_filter<'a>(ws: &str, facts: &'a Facts) -> &'a str {
    facts.test_filters.get(ws).map(String::as_str).unwrap_or("")
}

/// One workspace's host tests through the test cache (`ci test-cache run`), narrowed by `filter` (empty: the whole workspace): the one
/// builder of the `tests <ws>` and `overlap-tests <ws>` rows (ER-22).
pub(super) fn tests_gate(id: String, ws: &str, facts: &Facts, filter: &str, next: String) -> Gate {
    let mut g = Gate {
        heavy: true,
        need: Need::Tool("cargo-nextest".into()),
        env: vec![("RUSTUP_AUTO_INSTALL".into(), "0".into())],
        ci_env: true,
        ..gate(id, "", "", &[], 5, next)
    };
    g.args = test_cache_args(ws, facts, filter);
    g.build_dir = Some(build_dir(facts, ws, None));
    // The row's tests may record that they could not look (`paddock_testkit::not_measured`); the executor reads the file after the run.
    g.reads_not_measured = true;
    g.remote = Some(Box::new(super::RemoteInfo {
        workspace: ws.to_string(),
        filter: filter.to_string(),
    }));
    g.flaky = Some(Box::new(super::super::flaky::Grading {
        workspace: ws.to_string(),
        reach: facts.flaky_reach.clone(),
    }));
    g
}

/// The `overlap-tests` rows (ER-21: three times a member green alone broke on the combined tree): `merge sync-member` names the
/// packages the member and main both changed ([`Facts::overlap`]), and the sync tip runs exactly those packages' tests, one row per
/// workspace, on this host. No package in common skips the row with the reason; an overlap that could not be told is not measured
/// (ER-33), never a pass. A developer's push does not ask, so it skips. Only workspaces
/// the push gate tests ([`is_gate_workspace`], the same set as `tests <ws>`) are targets: a cargo-fuzz workspace has no nextest `ci`
/// profile. Blocking from the start (user, 2026-11-28, in chat): a failing row ends sync-member non-zero; the tests are CI's own
/// established tests, not a new check. Measured in docs/benchmarks.md, "the overlap-tests row in sync-member".
pub(super) fn overlap_tests(facts: &Facts) -> Vec<Planned> {
    use super::super::overlap::Overlap;
    let id = || "overlap-tests".to_string();
    match &facts.overlap {
        Overlap::NotAsked => vec![Planned::Skip {
            id: id(),
            reason: SkipReason::NotHere(NotHere::SyncMemberOnly),
        }],
        Overlap::Unknown(why) => vec![Planned::NotMeasured {
            id: id(),
            reason: format!("the packages both the member and main changed could not be told: {why}"),
            next: "run the tests of the packages both sides changed yourself (`./dev plan <fork point> --explain` and the member's plan name them); this is not a finding in your change".into(),
        }],
        Overlap::Packages(by_ws) if !by_ws.keys().any(|ws| is_gate_workspace(ws)) => vec![Planned::Skip {
            id: id(),
            reason: SkipReason::NotHere(NotHere::OverlapDisjoint),
        }],
        Overlap::Packages(by_ws) => by_ws
            .iter()
            .filter(|(ws, _)| is_gate_workspace(ws))
            .map(|(ws, names)| {
                if let Some(reason) = inactive_app(facts, ws).map(|_| SkipReason::InactiveApp(app_of_workspace(ws).unwrap_or(ws).to_string())) {
                    return Planned::Skip { id: format!("overlap-tests {ws}"), reason };
                }
                // `All` (the other side reaches the whole workspace and so does this one): no filter, every test of it.
                let list = names.names().map(|n| n.iter().cloned().collect::<Vec<_>>());
                let (filter, what) = match &list {
                    Some(l) => (crate::plan_ci::package_filterset(l), l.join(", ")),
                    None => (String::new(), format!("the whole {ws} workspace")),
                };
                dev_run(
                    facts,
                    tests_gate(
                        format!("overlap-tests {ws}"),
                        ws,
                        facts,
                        &filter,
                        format!("a test of {what} fails on the sync tip (the member merged with main): fix it on the member, then re-sync"),
                    ),
                )
            })
            .collect(),
    }
}

/// The member gate's tests (user, 2026-11-25): the full nextest `ci` profile of every Cargo workspace the member touches (a workspace
/// with a changed file of its own, documentation aside), on this host (`tests <ws>`). The Linux tests, with the orphan guardian's
/// acting tests as uid 65534, are CI's Linux jobs on the Linux runner: no VM or container starts on this Mac (user, 2026-11-26;
/// docs/rules.md rule 101), so there is no `tests-linux` row. A developer's push runs the same rows (user decision 164, 2026-11-29: four
/// times a branch passed its author's push and failed the train's member gate on a host test the push skipped), narrowed to the packages
/// the change reaches ([`Facts::test_filters`]) and through the test cache, which reuses a trusted pass record. A docs-only change skips
/// them with the reason; a plan without a reach is not measured. An inactive app's rows are skipped and named. A missing nextest is not measured, never a pass.
/// Blocking from the start: the tests are CI's own established tests, not a new check (user, 2026-11-25). Measured in
/// docs/benchmarks.md, "Member gate: CI tests of the touched workspaces".
pub(super) fn member_tests(plan: &Value, change: &Change, facts: &Facts) -> Vec<Planned> {
    // The reach cannot be read (the plan has no per-workspace package list): nothing is known about what to test, which is
    // "not measured" and never a pass or a skip (ER-33).
    if !crate::plan::reached_workspaces(plan).listed {
        return vec![Planned::NotMeasured {
            id: "tests".into(),
            reason: "the planner gave no per-workspace package list, so the packages the change reaches are unknown".into(),
            next: "run `./dev plan origin/main --explain` to see the plan's error, or run the nextest `ci` profile of the touched workspaces yourself; this is not a finding in your change".into(),
        }];
    }
    let (candidates, off): (BTreeSet<String>, BTreeSet<String>) = touched_workspaces(plan, change, &facts.repo_inputs)
        .into_iter()
        .partition(|ws| inactive_app(facts, ws).is_none());
    let mut out: Vec<Planned> = Vec::new();
    for ws in &off {
        out.push(Planned::Skip {
            id: format!("tests {ws}"),
            reason: SkipReason::InactiveApp(app_of_workspace(ws).unwrap_or(ws).to_string()),
        });
    }
    if candidates.is_empty() {
        if off.is_empty() {
            out.push(Planned::Skip {
                id: "tests".into(),
                reason: SkipReason::DocsOnly,
            });
        }
        return out;
    }
    for ws in &candidates {
        // Decision 450: a developer's push leaves the whole-tree cost classes out unless the change reaches their inputs (never a pass:
        // the row's notice names what it left out).
        let narrowed = super::whole_tree::narrowed(ws, reached_filter(ws, facts), change, facts);
        let (filter, note) = match &narrowed {
            Some((f, n)) => (f.as_str(), Some(n.clone())),
            None => (reached_filter(ws, facts), None),
        };
        let mut g = tests_gate(
            format!("tests {ws}"),
            ws,
            facts,
            filter,
            "fix the test it names (its failed tests and first panic are above), then re-run the member gate".into(),
        );
        if let Some(n) = note {
            super::whole_tree::mark(&mut g, n);
        }
        out.push(dev_run(facts, g));
    }
    out
}
