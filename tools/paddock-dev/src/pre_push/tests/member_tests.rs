use super::*;
use crate::pre_push::gates::inactive_reason;

const FILES: &[&str] = &["crates/paddock-proc/src/lib.rs", "tools/paddock-dev/src/a.rs"];

fn plan2() -> serde_json::Value {
    json!({
        "conformance": true,
        "apps": ["dyno"],
        "packages": {
            "crates": ["paddock-proc", "paddock-chromium"],
            "tools/paddock-dev": ["paddock-dev"],
            "apps/dyno": ["dyno-app", "dyno-core"],
        }
    })
}

fn member() -> Facts {
    let mut f = facts();
    f.test_filters
        .insert("crates".into(), "package(=paddock-proc) | package(=paddock-chromium)".into());
    f
}

/// A workspace the plan reaches in full (an empty package list: `dev` or a register under `docs/` that its tests read, no file of its own
/// changed) is tested whole; one reached through Cargo alone (named packages) is not, its own changed files decide (ER-33). Positive
/// control: a change of no input of the tool with the workspace named by packages plans no tests row for it.
#[test]
fn a_workspace_reached_in_full_is_tested_whole_though_no_file_of_its_own_changed() {
    let mut dev = Facts {
        member_gate: false,
        ..facts()
    };
    dev.test_filters.insert("tools/paddock-dev".into(), String::new());
    let whole = json!({"conformance": true, "apps": [], "packages": {"tools/paddock-dev": [], "crates": ["paddock-proc"]}});
    let planned = plan_gates(&whole, &change(&["dev"]), &dev);
    assert!(
        ids(&planned).contains(&"tests tools/paddock-dev".to_string()),
        "{:?}",
        ids(&planned)
    );
    assert!(
        !ids(&planned).contains(&"tests crates".to_string()),
        "named packages only: {:?}",
        ids(&planned)
    );
    let named = json!({"conformance": true, "apps": [], "packages": {"tools/paddock-dev": ["paddock-dev"]}});
    // `dev` is itself a declared input that reaches the tool (decision 840), so the control changes a file the tool does not read.
    let planned = plan_gates(&named, &change(&["crates/paddock-proc/src/lib.rs"]), &dev);
    assert!(
        !ids(&planned).contains(&"tests tools/paddock-dev".to_string()),
        "{:?}",
        ids(&planned)
    );
}

/// ER-33, build decision 255: every row that runs nextest (`tests <ws>`, the developer's push and the member gate alike; `overlap-tests <ws>`
/// is built by the same `tests_gate`) reads the not-measured file; a row of another kind does not. Delete the flag in `tests_gate` and this goes red (call site, rule 106: `gates::tests_gate`).
#[test]
fn every_nextest_row_reads_the_not_measured_file_and_no_other_row_does() {
    let mut facts = Facts {
        member_gate: false,
        ..member()
    };
    facts
        .test_filters
        .insert("tools/paddock-dev".into(), "package(=paddock-dev)".into());
    let planned = plan_gates(&plan2(), &change(&["tools/paddock-dev/src/check/c141.rs"]), &facts);
    let rows = run_gates(&planned);
    let tests: Vec<_> = rows.iter().filter(|g| g.id.starts_with("tests ")).collect();
    assert!(!tests.is_empty(), "the control: a tests row is planned: {:?}", ids(&planned));
    assert!(tests.iter().all(|g| g.reads_not_measured), "{tests:?}");
    assert!(
        rows.iter().filter(|g| !g.id.starts_with("tests ")).all(|g| !g.reads_not_measured),
        "only the nextest rows read it"
    );
}

/// User decision 292 (ER-12): every row that runs nextest carries the grading of a FLAKY test (its workspace and the change's reach,
/// from the facts); no other row does. Delete the assignment in `tests_gate` and this goes red (call site, rule 106: `gates::tests_gate`).
#[test]
fn every_nextest_row_carries_the_flaky_grading_with_its_workspace_and_no_other_row_does() {
    let mut facts = Facts {
        member_gate: false,
        ..member()
    };
    facts
        .test_filters
        .insert("tools/paddock-dev".into(), "package(=paddock-dev)".into());
    facts.flaky_reach = Err("the control: an unknown reach".into());
    let planned = plan_gates(&plan2(), &change(&["tools/paddock-dev/src/check/c141.rs"]), &facts);
    let rows = run_gates(&planned);
    let tests: Vec<_> = rows.iter().filter(|g| g.id.starts_with("tests ")).collect();
    assert!(!tests.is_empty(), "the control: a tests row is planned: {:?}", ids(&planned));
    for g in &tests {
        let grading = g.flaky.as_ref().unwrap_or_else(|| panic!("{} has no grading", g.id));
        assert_eq!(format!("tests {}", grading.workspace), g.id);
        assert_eq!(
            grading.reach,
            Err("the control: an unknown reach".to_string()),
            "the facts' reach, not another"
        );
    }
    assert!(
        rows.iter().filter(|g| !g.id.starts_with("tests ")).all(|g| g.flaky.is_none()),
        "only the nextest rows grade"
    );
}

/// User decision 292 (ER-12): the FLAKY tests a row passed with are filed in the lessons file of the checkout, once per test and
/// commit; a failure to file warns and never changes a verdict.
#[test]
fn the_flaky_tests_outside_the_reach_are_filed_in_the_lessons_file_once() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("docs")).unwrap();
    std::fs::write(d.path().join("docs/lessons.md"), "# Lessons\n").unwrap();
    let mut row = Row::not_measured("x", "y");
    row.log = Some("/runs/a.log".into());
    row.flaky_outside = vec![crate::pre_push::flaky::Outside {
        test: "paddock-ipc::it peer::tests::a".into(),
        why: "w".into(),
    }];
    let rows = vec![("tests crates".to_string(), row)];
    crate::pre_push::file_flaky_outside(d.path(), Some("b3c254a2d50f1f21e4ce1be3721994e8070e6be5"), &rows);
    crate::pre_push::file_flaky_outside(d.path(), Some("b3c254a2d50f1f21e4ce1be3721994e8070e6be5"), &rows);
    let text = std::fs::read_to_string(d.path().join("docs/lessons.md")).unwrap();
    assert_eq!(
        text.matches("`paddock-ipc::it peer::tests::a` (gate row tests crates, commit b3c254a2d); log /runs/a.log")
            .count(),
        1,
        "{text}"
    );
    // No commit and no lessons file: a warning, nothing written, no panic.
    crate::pre_push::file_flaky_outside(d.path(), None, &rows);
    crate::pre_push::file_flaky_outside(&d.path().join("missing"), Some("abc"), &rows);
    assert_eq!(std::fs::read_to_string(d.path().join("docs/lessons.md")).unwrap(), text);
}

/// User decision 164 (2026-11-29): a developer's push runs the host tests of the workspaces it touches, narrowed to the packages the
/// plan reaches, through the same row builder as the member gate (`ci test-cache run`, so a trusted pass record is reused).
/// A docs-only change skips them with the reason. The positive control: the member gate plans the same row for the same change.
#[test]
fn a_developers_push_runs_the_tests_of_the_packages_it_reaches_and_a_docs_change_skips_them() {
    let mut dev = Facts {
        member_gate: false,
        ..member()
    };
    dev.test_filters.insert("tools/paddock-dev".into(), "package(=paddock-dev)".into());
    // A manifest is a graph input (decision 450), so the row is whole here and equal to the member gate's.
    let c141 = change(&["tools/paddock-dev/src/check/c141.rs", "tools/paddock-dev/Cargo.lock"]);
    let planned = plan_gates(&plan2(), &c141, &dev);
    let g = *run_gates(&planned)
        .iter()
        .find(|g| g.id == "tests tools/paddock-dev")
        .unwrap_or_else(|| panic!("a developer's push plans the tests row: {:?}", ids(&planned)));
    assert!(g.heavy && g.ci_env, "the row is CI's own test command, heavy: {g:?}");
    assert_eq!(&g.args[..3], ["ci", "test-cache", "run"], "through the test cache: {:?}", g.args);
    assert!(
        g.args.windows(2).any(|w| w == ["--filter", "package(=paddock-dev)"]),
        "narrowed to the reached packages: {:?}",
        g.args
    );
    assert!(
        !ids(&planned).contains(&"tests crates".to_string()),
        "an untouched workspace is not tested"
    );
    // The member gate builds the very same row (ER-22: one builder).
    let member_rows = plan_gates(
        &plan2(),
        &c141,
        &Facts {
            member_gate: true,
            ..dev.clone()
        },
    );
    let m = *run_gates(&member_rows)
        .iter()
        .find(|g| g.id == "tests tools/paddock-dev")
        .expect("member row");
    assert_eq!(m.args, g.args);
    // A docs-only change runs no test and says why.
    let docs = plan_gates(&plan2(), &change(&["tools/paddock-dev/README.md", "docs/x.md"]), &dev);
    assert!(!ids(&docs).iter().any(|i| i.starts_with("tests")), "{:?}", ids(&docs));
    assert!(
        docs.iter()
            .any(|p| matches!(p, Planned::Skip { id, reason } if id == "tests" && reason.text().contains("documentation"))),
        "{docs:?}"
    );
    let planned = plan_gates(&plan2(), &change(&["crates/paddock-proc/README.md"]), &member());
    assert!(!ids(&planned).iter().any(|i| i.starts_with("tests")), "{:?}", ids(&planned));
}

/// ER-33: a plan with no package list does not say what the change reaches, so the tests are not measured, never a pass or a skip;
/// the positive control is the same change with a plan that names its packages.
#[test]
fn a_plan_with_no_reach_leaves_the_tests_not_measured() {
    let dev = Facts {
        member_gate: false,
        ..member()
    };
    let blind = json!({"conformance": true, "apps": []});
    let planned = plan_gates(&blind, &change(&["tools/paddock-dev/src/check/c141.rs"]), &dev);
    assert!(
        planned
            .iter()
            .any(|p| matches!(p, Planned::NotMeasured { id, .. } if id == "tests")),
        "{planned:?}"
    );
    let seen = plan_gates(&plan2(), &change(&["tools/paddock-dev/src/check/c141.rs"]), &dev);
    assert!(ids(&seen).contains(&"tests tools/paddock-dev".to_string()), "{:?}", ids(&seen));
}

/// The train's split (ER-53): the fast set is every row but the host tests, and holds the rows the plan names (fmt, lockfiles,
/// commit-lint, gates-register, conformance, Clippy, conformance-tests, member-audits); the slow set is the host tests alone; the two
/// together are the plan.
#[test]
fn the_fast_and_slow_sets_split_the_member_gate_at_the_host_tests() {
    use crate::pre_push::train_split::{RowSet, select};
    // The slow rows are the host tests CI runs (`tests <ws>` with a CI home); `text-audits <ws>` (an inactive app's tests that read files
    // as text) has none, so it is fast and stays required locally (decision 550).
    let is_host_tests = |i: &str| {
        ["tests"]
            .iter()
            .any(|k| i == *k || i.strip_prefix(*k).is_some_and(|r| r.starts_with(' ')))
    };
    let planned = plan_gates(&plan2(), &change(FILES), &member());
    let all = ids_of_all(&planned);
    let fast = ids_of_all(&select(planned.clone(), RowSet::Fast));
    let slow = ids_of_all(&select(planned, RowSet::Slow));
    assert!(!slow.is_empty() && slow.iter().all(|i| is_host_tests(i)), "{slow:?}");
    assert!(fast.iter().all(|i| !is_host_tests(i)), "{fast:?}");
    for want in [
        "fmt ",
        "lockfile ",
        "clippy ",
        "clippy-windows ",
        "commit-lint",
        "gates-register",
        "conformance",
        "conformance-tests",
        "member-audits",
        "text-audits",
    ] {
        assert!(fast.iter().any(|i| i.starts_with(want)), "{want} is a fast row: {fast:?}");
    }
    assert_eq!(fast.len() + slow.len(), all.len(), "nothing is dropped between the two sets");
}

fn ids_of_all(planned: &[Planned]) -> Vec<String> {
    planned
        .iter()
        .map(|p| match p {
            Planned::Run(g) => g.id.clone(),
            Planned::Skip { id, .. } | Planned::NotMeasured { id, .. } | Planned::Broken { id, .. } => id.clone(),
        })
        .collect()
}

#[test]
fn an_inactive_apps_tests_are_skipped_and_named_as_inactive() {
    let off = Facts {
        inactive: Ok(BTreeSet::from(["dyno".to_string()])),
        ..member()
    };
    let planned = plan_gates(
        &plan2(),
        &change(&["apps/dyno/crates/dyno-core/src/a.rs", "crates/paddock-proc/src/lib.rs"]),
        &off,
    );
    assert!(
        !ids(&planned).iter().any(|i| i.starts_with("tests") && i.contains("apps/dyno")),
        "{:?}",
        ids(&planned)
    );
    assert!(
        planned
            .iter()
            .any(|p| matches!(p, Planned::Skip { id, reason } if id == "tests apps/dyno" && reason.text() == inactive_reason("dyno"))),
        "{planned:?}"
    );
    assert!(ids(&planned).contains(&"tests crates".to_string()));
}

/// The row table says how an inactive app's workspace is treated (`Inactive`): the planner must do exactly that for every
/// per-workspace kind, so a row that changes its policy in the planner and not in the table (or the reverse) is a red test.
#[test]
fn the_planner_treats_an_inactive_apps_rows_as_the_row_table_declares() {
    use crate::gate_rows::{Inactive, ROWS};
    let off = Facts {
        inactive: Ok(BTreeSet::from(["dyno".to_string()])),
        overlap: overlap_of("apps/dyno", &["dyno-app"]),
        ..member()
    };
    // The `text-audits` row is planned only for an audit the plan names (decision 270): name one of dyno's.
    let mut with_audit = plan2();
    with_audit["textAudits"] = json!([{
        "app": "dyno", "workspace": "apps/dyno", "package": "dyno-core", "test": "units::tests::x", "files": ["ui/a.json"]
    }]);
    let planned = plan_gates(&with_audit, &change(&["apps/dyno/crates/dyno-core/src/a.rs"]), &off);
    let mut checked = 0;
    for k in ROWS.iter().filter(|k| k.per_workspace) {
        let id = format!("{} apps/dyno", k.name);
        let ran = ids(&planned).contains(&id);
        let skipped = planned
            .iter()
            .any(|p| matches!(p, Planned::Skip { id: i, reason } if *i == id && reason.text() == inactive_reason("dyno")));
        match k.inactive {
            Inactive::Runs => assert!(ran, "{id} runs for an inactive app: {planned:?}"),
            Inactive::Skipped => assert!(skipped && !ran, "{id} is named inactive and never run: {planned:?}"),
        }
        checked += 1;
    }
    assert!(checked >= 6, "every per-workspace kind was checked");
}

#[test]
fn a_failing_test_fails_the_gate_and_a_missing_nextest_is_not_measured() {
    let planned = plan_gates(&plan2(), &change(FILES), &member());
    let rows = run_all(
        &planned,
        &Fake {
            fail: vec!["tests crates".into()],
            ..Fake::default()
        },
    );
    let report = render("h", &rows);
    assert_eq!(report.exit, Exit::Findings, "{}", report.text);
    assert!(report.text.contains("::error::tests crates"), "{}", report.text);
    let rows = run_all(
        &planned,
        &Fake {
            no_tools: vec!["cargo-nextest".into()],
            ..Fake::default()
        },
    );
    assert!(nm(&verdicts(&rows)["tests crates"]).is_some());
    // The positive control: with every row green it passes, so the verdicts above come from the row.
    let rows = run_all(&planned, &Fake::default());
    assert!(passed(&verdicts(&rows)["tests crates"]));
}

/// No VM or container starts on this Mac (user, 2026-11-26; docs/rules.md rule 101): no planned row is a Linux row, and
/// no row's command is a container or VM tool, for a change that reaches every kind of row, in a developer's push and the member
/// gate. The Linux checks are CI's Linux jobs; the register names them CI-owned.
#[test]
fn no_row_starts_a_container_or_a_vm_and_the_linux_rows_are_ci_owned() {
    const FORBIDDEN: &[&str] = &["docker", "podman", "nerdctl", "orb", "orbctl", "vmrun", "linux-container.sh"];
    let files = [
        "crates/paddock-proc/src/guardian/a.rs",
        "tools/paddock-dev/src/a.rs",
        "apps/dyno/crates/dyno-core/src/a.rs",
    ];
    for member_gate in [false, true] {
        let f = Facts { member_gate, ..member() };
        let planned = plan_gates(&plan2(), &change(&files), &f);
        for g in run_gates(&planned) {
            assert!(
                !g.id.contains("linux"),
                "{}: a Linux row runs on this Mac (member_gate {member_gate})",
                g.id
            );
            for word in std::iter::once(&g.program).chain(g.args.iter()) {
                let base = word.rsplit('/').next().unwrap_or(word);
                assert!(!FORBIDDEN.contains(&base), "{}: starts {base} (member_gate {member_gate})", g.id);
            }
        }
        assert!(
            planned
                .iter()
                .all(|p| !matches!(p, Planned::NotMeasured { id, .. } | Planned::Broken { id, .. } if id.contains("linux"))),
            "no Linux row is left behind as not measured"
        );
    }
    assert!(
        crate::pre_push::gates::NOT_RUN
            .iter()
            .any(|(what, why)| what.contains("Linux") && why.contains("CI-owned")),
        "the register names the Linux rows CI-owned"
    );
}

fn by<'a>(planned: &'a [Planned], prefix: &str) -> &'a Gate {
    run_gates(planned)
        .into_iter()
        .find(|g| g.id.starts_with(prefix))
        .unwrap_or_else(|| panic!("no row {prefix}: {:?}", ids(planned)))
}

#[test]
fn a_touched_workspace_gets_its_ci_tests_on_the_host_with_heavys_thread_share() {
    let planned = plan_gates(&plan2(), &change(FILES), &member());
    let host = by(&planned, "tests crates");
    assert_eq!(
        host.cwd, "",
        "the test-cache command runs from the root and enters the workspace itself"
    );
    assert_ne!(
        host.program, "cargo",
        "the row is this program's `ci test-cache run`, never a bare nextest (ADR 0116)"
    );
    assert_eq!(
        host.args.join(" "),
        "ci test-cache run --workspace crates --build-dir /t --filter package(=paddock-proc) | package(=paddock-chromium)",
        "the plan's reached packages as CI's member run filters them; the command adds CI's profile, every feature in crates, the exclusion of reused packages and the record of passes"
    );
    assert!(host.heavy, "it compiles: through heavy (ER-24)");
    assert_eq!(
        host.need,
        Need::Tool("cargo-nextest".into()),
        "no nextest is not measured, never a pass"
    );
    assert!(host.env.contains(&("RUSTUP_AUTO_INSTALL".to_string(), "0".to_string())), "ER-45");
    assert!(
        host.env.iter().all(|(k, _)| k != "NEXTEST_TEST_THREADS"),
        "no thread count of ours is set (user decision 652); the caller's env wins (ER-47)"
    );
    assert!(
        host.env.iter().all(|(k, _)| !k.starts_with("CARGO_")),
        "sccache hashes CARGO_* variables"
    );
    let tool = by(&planned, "tests tools/paddock-dev");
    assert!(
        !tool.args.contains(&"--filter".to_string()) && tool.args.starts_with(&["ci".to_string(), "test-cache".to_string()]),
        "{:?}",
        tool.args
    );
}

/// User decision 450 (2026-12-16, build decision 481b; cost-vs-catch item 4): a developer's push leaves the `graph_` and `tree_` cost
/// classes (ADR 0121) out of `tests tools/paddock-dev` unless the change reaches the planner's or the graph's inputs
/// ([`crate::pre_push::gates::WHOLE_TREE_INPUTS`]); the member gate keeps them. The row says so in its notice (ER-33): a narrowed row is
/// never a plain pass.
fn dev_push() -> Facts {
    let mut f = Facts {
        member_gate: false,
        ..member()
    };
    f.test_filters.insert("tools/paddock-dev".into(), "package(=paddock-dev)".into());
    f
}

fn dev_tests_row(planned: &[Planned]) -> &Gate {
    run_gates(planned)
        .into_iter()
        .find(|g| g.id == "tests tools/paddock-dev")
        .expect("the tests row is planned")
}

#[test]
fn a_developers_push_drops_the_whole_tree_classes_when_no_planner_or_graph_input_changed() {
    let planned = plan_gates(&plan2(), &change(&["tools/paddock-dev/src/light.rs"]), &dev_push());
    let row = dev_tests_row(&planned);
    let at = row.args.iter().position(|a| a == "--filter").expect("the row carries a filter");
    let filter = &row.args[at + 1];
    for class in crate::test_cost::Class::ALL {
        assert!(filter.contains(&class.filter()), "the filter leaves out {}: {filter}", class.name());
    }
    assert!(filter.contains("package(=paddock-dev)"), "the reach stays: {filter}");
    assert!(
        row.notice.as_deref().is_some_and(|n| n.contains("graph_") && n.contains("tree_")),
        "{:?}",
        row.notice
    );
}

/// Decision 840: `./dev land`'s push check runs the dev tool's row whole. Its facts carry `land_set`, not `member_gate`, so without the
/// land exception the row would lose the `graph_` and `tree_` classes (about 36% of the tests) for a change that reaches no planner input,
/// and a land would pass on a row that CI's whole run then fails. The control is the developer's push of the same change, which narrows.
#[test]
fn the_land_and_slow_sets_plan_the_dev_tools_row_whole_for_a_land_change_and_a_developers_push_does_not() {
    let change = change(&["tools/paddock-dev/src/land/mod.rs"]);
    let land = Facts {
        land_set: true,
        ..dev_push()
    };
    let planned = plan_gates(&plan2(), &change, &land);
    let row = dev_tests_row(&planned);
    assert!(
        !row.args
            .iter()
            .any(|a| a.contains("not (") || a.contains("graph_") || a.contains("tree_")),
        "the land set's row is whole: {:?}",
        row.args
    );
    assert!(row.notice.is_none(), "no narrowing notice: {:?}", row.notice);
    let pushed = plan_gates(&plan2(), &change, &dev_push());
    let row = dev_tests_row(&pushed);
    assert!(
        row.args.iter().any(|a| a.contains("not (")),
        "the developer's push of it narrows: {:?}",
        row.args
    );
    // Another workspace's row stays as it was in the land set: only the dev tool's is whole.
    assert!(land.land_set && !land.member_gate);
}

/// Positive control: the same row reruns the classes when one input changes, whichever input it is.
#[test]
fn a_planner_or_graph_input_brings_the_whole_tree_classes_back() {
    for file in [
        "tools/paddock-dev/src/plan.rs",
        "tools/paddock-dev/src/plan_graph/reach.rs",
        "tools/paddock-dev/src/repo_model/reads.rs",
        "tools/paddock-dev/src/test_cost.rs",
        "docs/repo-graph.toml",
        "docs/gates.toml",
        "docs/kept-folders.toml",
        ".gitea/workflows/ci.yml",
        "rust-toolchain.toml",
        "tsconfig/base.json",
        "conformance/ci/some.sh",
        "crates/paddock-repo-graph/src/lib.rs",
        "crates/Cargo.toml",
        "package-lock.json",
    ] {
        let planned = plan_gates(&plan2(), &change(&["tools/paddock-dev/src/light.rs", file]), &dev_push());
        let row = dev_tests_row(&planned);
        assert!(
            !row.args.iter().any(|a| a.contains("graph_")),
            "{file} keeps the classes: {:?}",
            row.args
        );
        assert!(row.notice.is_none(), "{file}: the row is whole, no notice");
    }
    // A rename or a delete changes what the whole-tree tests read, whatever it touched (git rename detection): fail closed.
    let mut moved = change(&["tools/paddock-dev/src/light.rs"]);
    moved.moved = true;
    assert!(
        !dev_tests_row(&plan_gates(&plan2(), &moved, &dev_push()))
            .args
            .iter()
            .any(|a| a.contains("graph_"))
    );
    // No base: nothing is known about what changed, so the row is whole (ER-33).
    let mut unknown = change(&["tools/paddock-dev/src/light.rs"]);
    unknown.base = None;
    assert!(
        !dev_tests_row(&plan_gates(&plan2(), &unknown, &dev_push()))
            .args
            .iter()
            .any(|a| a.contains("graph_"))
    );
}

/// The member gate runs every test, and a workspace without the classes is never narrowed.
#[test]
fn the_member_gate_and_other_workspaces_keep_every_test() {
    let mut gate = member();
    gate.member_gate = true;
    gate.test_filters.insert("tools/paddock-dev".into(), "package(=paddock-dev)".into());
    let planned = plan_gates(&plan2(), &change(&["tools/paddock-dev/src/light.rs"]), &gate);
    assert!(!dev_tests_row(&planned).args.iter().any(|a| a.contains("graph_")));
    let planned = plan_gates(
        &plan2(),
        &change(&["crates/paddock-proc/src/lib.rs", "tools/paddock-dev/src/light.rs"]),
        &dev_push(),
    );
    let crates = run_gates(&planned)
        .into_iter()
        .find(|g| g.id == "tests crates")
        .expect("crates row");
    assert!(!crates.args.iter().any(|a| a.contains("graph_")), "{:?}", crates.args);
}

/// The declared inputs come from `docs/repo-graph.toml` itself (ER-42), read for real: a file of a declared input that reaches no
/// paddock-dev test (a lessons file) leaves the classes out, and declarations that cannot be read bring them back (ER-33).
#[test]
fn the_inputs_come_from_the_repo_graph_declarations_and_an_unreadable_file_fails_closed() {
    let planned = plan_gates(
        &plan2(),
        &change(&["tools/paddock-dev/src/light.rs", "docs/lessons.md"]),
        &dev_push(),
    );
    assert!(
        dev_tests_row(&planned).args.iter().any(|a| a.contains("graph_")),
        "a doc the graph does not hand to paddock-dev keeps the narrowing"
    );
    let mut facts = dev_push();
    facts.repo_inputs = Err("docs/repo-graph.toml cannot be read".into());
    let planned = plan_gates(&plan2(), &change(&["tools/paddock-dev/src/light.rs"]), &facts);
    assert!(!dev_tests_row(&planned).args.iter().any(|a| a.contains("graph_")));
}
