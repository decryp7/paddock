use super::*;

#[test]
fn a_dyno_core_change_regenerates_the_wire_fixtures_and_others_skip_it() {
    // Was a lefthook entry beside the pre-push command (fix/test-temp-group-and-wire-fixtures); the hook is one command now.
    let planned = plan_gates(&plan(), &change(&["apps/dyno/crates/dyno-core/src/protocol.rs"]), &facts());
    let g = run_gates(&planned).into_iter().find(|g| g.id == "dyno-wire-fixtures").cloned();
    let g = g.expect("dyno-wire-fixtures is planned for a dyno-core change");
    assert_eq!(
        (g.program.as_str(), g.args.join(" ")),
        ("sh", "apps/dyno/scripts/regen-wire-fixtures.sh".to_string())
    );
    assert!(g.heavy, "it runs cargo test");
    let other = plan_gates(&plan(), &change(&["apps/dyno/src/a.rs"]), &facts());
    assert!(!run_gates(&other).iter().any(|g| g.id == "dyno-wire-fixtures"));
    assert!(
        other
            .iter()
            .any(|p| matches!(p, Planned::Skip { id, .. } if id == "dyno-wire-fixtures")),
        "skipped with a reason, not silently"
    );
}

/// C100 in the push gate (user, 2026-11-17): a new conformance check that no CI line runs landed unwired twice (four checks on
/// 2026-11-12, C138 on 2026-11-17). The row runs on every push, as the conformance row does (ER-41; review: a hand list of C100's
/// inputs missed apps/dyno/paddock.ci.json, so a change from `--only C13` to C57 was skipped and passed, ER-42).
#[test]
fn the_gates_check_runs_on_every_push_whatever_changed_and_names_the_fix() {
    let unrelated = json!({"conformance": false, "apps": [], "packages": {}});
    for file in [
        "apps/dyno/paddock.ci.json",
        "conformance/src/checks/C138-new.mjs",
        "conformance/paddock.ci.json",
        "docs/gates.toml",
        ".gitea/workflows/ci.yml",
        ".gitea/actions/app-gates/action.yml",
        "package.json",
        "crates/paddock-proc/src/lib.rs",
        "docs/x.md",
    ] {
        let planned = plan_gates(&unrelated, &change(&[file]), &facts());
        let g = run_gates(&planned)
            .into_iter()
            .find(|g| g.id == "gates-register")
            .cloned()
            .unwrap_or_else(|| panic!("gates-register is not planned for {file}: {planned:?}"));
        assert_eq!(
            (g.program.as_str(), g.args.join(" ")),
            ("/x/dev", "gates check".to_string()),
            "{file}"
        );
        assert!(!g.heavy && g.rank == 0, "a cheap gate: it starts before any Clippy");
        assert!(g.next.contains("::error") && g.next.contains("ADR 0060"), "{}", g.next);
    }
    let none = plan_gates(&unrelated, &change(&[]), &facts());
    assert!(ids(&none).contains(&"gates-register".to_string()), "also for an empty change");
}

/// A plan that reaches a project in full and names none of its workspaces (`dev` once planned `packages: {}` beside `crates: true`)
/// is not "the change reaches no Cargo workspace": the row is not measured, never a skip (ER-33). Positive control: a plan that
/// reaches no project is still the skip, and a narrowed project (a graph record) is not a whole reach.
#[test]
fn a_whole_reach_with_no_named_workspace_is_not_measured_and_never_a_skip() {
    let row = |plan: serde_json::Value| {
        plan_gates(&plan, &change(&["dev"]), &facts())
            .into_iter()
            .find(|p| matches!(p, Planned::Skip { id, .. } | Planned::NotMeasured { id, .. } if id == "fmt, clippy, lockfiles"))
            .expect("the row")
    };
    let broken = row(json!({"crates": true, "paddockDev": true, "apps": ["x"], "packages": {}}));
    assert!(
        matches!(&broken, Planned::NotMeasured { reason, .. } if reason.contains("crates, paddock-dev, app:x")),
        "{broken:?}"
    );
    assert!(matches!(
        row(json!({"crates": false, "apps": [], "packages": {}})),
        Planned::Skip { .. }
    ));
    let narrowed = row(json!({"crates": true, "apps": [], "packages": {}, "graph": {"crates": {"targets": []}}}));
    assert!(matches!(narrowed, Planned::Skip { .. }), "{narrowed:?}");
}

/// The rows `./dev` runs itself never start a test program as paddock-dev (train 14, runs 8245 and 8248: `gates check` started the
/// unit-test harness, which ran every test named `gates` or `check` again inside the test that started it). In a test process the
/// program is unknown, so the rows are not measured, with the reason; never a guessed `./dev`.
#[test]
fn the_rows_dev_runs_itself_are_not_measured_when_this_program_is_a_test_program() {
    let why = crate::tool_cache::self_exe()
        .expect_err("a unit-test process is a test program")
        .to_string();
    let f = Facts {
        dev_exe: Err(why.clone()),
        ..facts()
    };
    let unrelated = json!({"conformance": false, "apps": [], "packages": {}});
    let planned = plan_gates(&unrelated, &change(&["crates/paddock-proc/src/lib.rs"]), &f);
    let rows = ["gates-register", "conformance", "conformance-tests"];
    assert!(!ids(&planned).iter().any(|i| rows.contains(&i.as_str())), "{planned:?}");
    for id in rows {
        assert!(
            planned
                .iter()
                .any(|p| matches!(p, Planned::NotMeasured { id: i, reason, .. } if i == id && reason.contains(&why))),
            "{id} is not 'not measured' with the reason: {planned:?}"
        );
    }
    // Positive control: with the program known, the same plan runs all three.
    let known = plan_gates(&unrelated, &change(&["crates/paddock-proc/src/lib.rs"]), &facts());
    for id in rows {
        assert!(ids(&known).contains(&id.to_string()), "{id}: {known:?}");
    }
}

/// Doctests are off (user 2026-11-24; crates/README.md, "Doctests"): no push or member gate plans `cargo test --doc` for any workspace,
/// the foundation's included, and the table names the row as off, a skip, never a pass.
#[test]
fn no_doctest_row_is_planned_and_the_doctests_row_says_they_are_off() {
    let files = [
        "crates/paddock-proc/src/lib.rs",
        "apps/dyno/src/a.rs",
        "apps/pitwall/src/a.rs",
        "crates/Cargo.toml",
    ];
    for f in [
        facts(),
        Facts {
            member_gate: false,
            ..facts()
        },
    ] {
        let planned = plan_gates(&plan(), &change(&files), &f);
        for g in run_gates(&planned) {
            assert!(
                !g.id.starts_with("doctest") && !(g.args.iter().any(|a| a == "--doc")),
                "{} runs doctests: {}",
                g.id,
                g.rerun()
            );
        }
        let reason = planned
            .iter()
            .find_map(|p| match p {
                Planned::Skip { id, reason } if id == "doctests" => Some(reason.text()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no doctests row: {planned:?}"));
        assert_eq!(reason, super::super::gates::DOCTESTS_OFF);
        let rows = run_all(&planned, &Fake::default());
        let report = render("h", &rows);
        let row = report.data["gates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == "doctests")
            .cloned()
            .unwrap();
        assert_eq!(row["verdict"], "skipped", "{row}");
    }
    // Positive control: a change that reaches no Cargo workspace has no doctests row (it is named only where a workspace is reached).
    let none = json!({"conformance": false, "apps": [], "packages": {}});
    let planned = plan_gates(&none, &change(&["docs/x.md"]), &facts());
    assert!(
        !planned.iter().any(|p| matches!(p, Planned::Skip { id, .. } if id == "doctests")),
        "{planned:?}"
    );
}

/// The row table's fixed rows are what a pass record is compared with: it must list every row the planner can add besides the per-workspace ones, so a
/// new row cannot leave an older pass usable.
#[test]
fn the_row_set_of_a_pass_record_is_every_fixed_row_the_planner_can_plan() {
    let c = Change {
        files: vec![
            "crates/paddock-proc/src/lib.rs".into(),
            "crates/paddock-proc/Cargo.toml".into(),
            "apps/dyno/crates/dyno-core/src/a.rs".into(),
        ],
        ranges: vec!["abc..HEAD".into()],
        // The moved-path row runs only for a push that renames or deletes a file.
        moved: true,
        ..Change::default()
    };
    let mut f = facts();
    f.goldens = Ok(vec!["ci-run-golden".into()]);
    let planned = plan_gates(&plan(), &c, &f);
    let mut fixed: Vec<String> = ids(&planned)
        .into_iter()
        .filter(|id| !crate::gate_rows::kind_of(id).is_some_and(|k| k.per_workspace))
        .collect();
    fixed.sort();
    // `rule54` is never a run gate: it plans a skip, or a not-measured row with the trial command (its own test, above).
    let mut want: Vec<String> = crate::gate_rows::row_set()
        .iter()
        .filter(|s| **s != "rule54")
        .map(|s| s.to_string())
        .collect();
    want.sort();
    assert_eq!(fixed, want, "add the new row to the table in gate_rows.rs");
}

/// The golden row (recurring class, ER-21: a change altered what a golden records, the push passed because it ran no golden test, and a
/// CI trial went red three times in two days): a change to a file a golden reads plans `./dev gen check --only <the goldens it reaches>`,
/// and a change nothing reaches skips the row with the reason. The inputs are read from the registry, not typed here.
#[test]
fn a_change_to_a_file_a_golden_reads_plans_the_golden_row_and_any_other_change_skips_it() {
    let reg = real_registry();
    for (file, golden) in [
        (".gitea/actions/setup-rust/action.yml", "ci-run-golden"),
        ("tools/paddock-dev/src/ci_run/mod.rs", "ci-run-golden"),
        ("tools/paddock-dev/src/plan.rs", "planner-golden"),
        ("docs/repo-graph.toml", "planner-golden"),
        ("tools/paddock-dev/src/ci_host/mod.rs", "ci-host-golden"),
    ] {
        let mut f = facts();
        f.goldens = Ok(reg.row_due(&[file.to_string()], &BTreeSet::new()));
        let planned = plan_gates(&plan(), &change(&[file]), &f);
        let row = run_gates(&planned)
            .into_iter()
            .find(|g| g.id == "goldens")
            .unwrap_or_else(|| panic!("{file} plans no goldens row: {:?}", ids(&planned)));
        assert_eq!(&row.args[..2], ["gen", "check"], "{file}: {:?}", row.args);
        assert!(
            row.args.iter().any(|a| a.split(',').any(|id| id == golden)),
            "{file} must run {golden}: {:?}",
            row.args
        );
    }
    let mut f = facts();
    f.goldens = Ok(reg.row_due(&["docs/x.md".to_string()], &BTreeSet::new()));
    let planned = plan_gates(&plan(), &change(&["docs/x.md"]), &f);
    assert!(
        planned
            .iter()
            .any(|p| matches!(p, Planned::Skip { id, reason } if id == "goldens" && reason.text().contains("golden"))),
        "{:?}",
        ids(&planned)
    );
    // A model that could not be asked is not a pass: the row says so (ER-33).
    f.goldens = Err("the model could not be built".into());
    let planned = plan_gates(&plan(), &change(&["docs/x.md"]), &f);
    assert!(
        planned
            .iter()
            .any(|p| matches!(p, Planned::NotMeasured { id, .. } if id == "goldens")),
        "{planned:?}"
    );
}

/// Decision 270 (2026-12-05, option B; ER-33, ER-52): an inactive app's test that reads a changed file as text runs in the push and member
/// gate (CI plans nothing of the app), narrowed to exactly that test; an active app's audit is CI's, a change that reaches none skips the
/// row with the reason, and a missing nextest is not measured. Positive control: the same plan with the app active runs no such row, and
/// the same facts with no `textAudits` in the plan skip it, so the row is the audit's and not a default.
#[test]
fn a_text_audit_of_an_inactive_app_runs_just_its_test_and_an_active_one_does_not() {
    let mut f = facts();
    f.inactive = Ok(BTreeSet::from(["pitwall".to_string()]));
    let planned = plan_gates(&plan_with_text_audit(), &change(&["crates/paddock-proc/src/identity.rs"]), &f);
    let row = run_gates(&planned)
        .into_iter()
        .find(|g| g.id == "text-audits apps/pitwall")
        .unwrap_or_else(|| panic!("no text-audits row: {:?}", ids(&planned)));
    let filter = row
        .args
        .windows(2)
        .find(|w| w[0] == "--filter")
        .map(|w| w[1].clone())
        .unwrap_or_default();
    assert_eq!(
        filter,
        "(package(=pitwall-server) & test(=service::tests::the_elevated_registration_touches_no_folder_the_user_controls))"
    );
    assert!(
        matches!(row.need, Need::Tool(ref t) if t == "cargo-nextest"),
        "a missing nextest is not measured, never a pass"
    );
    assert!(crate::gate_rows::kind_of(&row.id).is_some(), "the row table names it");
    // Positive controls.
    f.inactive = Ok(BTreeSet::new());
    let planned = plan_gates(&plan_with_text_audit(), &change(&["crates/paddock-proc/src/identity.rs"]), &f);
    assert!(
        !ids(&planned).iter().any(|i| i.starts_with("text-audits")),
        "an active app's tests are CI's"
    );
    f.inactive = Ok(BTreeSet::from(["pitwall".to_string()]));
    let planned = plan_gates(&plan(), &change(&["docs/x.md"]), &f);
    assert!(
        planned
            .iter()
            .any(|p| matches!(p, Planned::Skip { id, reason } if id == "text-audits" && reason.text().contains("text audit"))),
        "{:?}",
        ids(&planned)
    );
}

/// Decision 228 (the yank train regenerated 20 Cargo.lock files and THIRD_PARTY_NOTICES went stale; neither the push nor the member gate
/// ran `gen check`): the row that runs `./dev gen check --only <ids>` covers every generator the change touches, not only the goldens.
/// A Cargo.lock selects its lockfile entry and the notices entry that names it, a docs-only push selects none and the skip says why.
/// The inputs are read from the registry (ER-42).
#[test]
fn a_change_to_a_lockfile_plans_the_generator_row_with_its_lockfile_and_notices_and_a_docs_change_skips_it() {
    let reg = real_registry();
    let file = "apps/debrief/Cargo.lock";
    let mut f = facts();
    f.goldens = Ok(reg.row_due(&[file.to_string()], &BTreeSet::new()));
    let planned = plan_gates(&plan(), &change(&[file]), &f);
    let row = run_gates(&planned)
        .into_iter()
        .find(|g| g.id == "goldens")
        .unwrap_or_else(|| panic!("{file} plans no generator row: {:?}", ids(&planned)));
    assert_eq!(&row.args[..2], ["gen", "check"], "{:?}", row.args);
    for want in ["cargo-lock-debrief", "notices-debrief"] {
        assert!(
            row.args.iter().any(|a| a.split(',').any(|id| id == want)),
            "{file} must run {want}: {:?}",
            row.args
        );
    }
    // Control: a generator the change does not touch is not run (nothing for an unrelated push).
    assert!(
        !row.args
            .iter()
            .any(|a| a.split(',').any(|id| id == "notices-dyno" || id == "cargo-lock-dyno")),
        "{:?}",
        row.args
    );
    let mut f = facts();
    f.goldens = Ok(reg.row_due(&["docs/x.md".to_string()], &BTreeSet::new()));
    let planned = plan_gates(&plan(), &change(&["docs/x.md"]), &f);
    assert!(
        planned.iter().any(
            |p| matches!(p, Planned::Skip { id, reason } if id == "goldens" && reason.text().contains("generator") && reason.text().contains("docs/generators.toml"))
        ),
        "{:?}",
        ids(&planned)
    );
}

/// The goldens row starts `./dev gen check`, whose builds take a `throttle` slot of their own. A member gate for a train gave its other
/// rows the train lane and left this child at normal priority, so every train row overtook it (the row took 424 to 589 s of which the
/// build was 12 to 23 s): the row passes the run's priority to the child (`--priority train`), and a normal run passes nothing.
#[test]
fn a_member_gate_with_train_priority_plans_the_golden_row_with_the_train_flag_and_a_normal_one_does_not() {
    use crate::priority::Priority;
    let file = "tools/paddock-dev/src/ci_run/mod.rs";
    let reg = real_registry();
    for (priority, want) in [(Priority::Train, true), (Priority::Normal, false)] {
        let mut f = facts();
        f.priority = priority;
        f.goldens = Ok(reg.row_due(&[file.to_string()], &BTreeSet::new()));
        let planned = plan_gates(&plan(), &change(&[file]), &f);
        let row = run_gates(&planned)
            .into_iter()
            .find(|g| g.id == "goldens")
            .expect("the goldens row");
        let has = row.args.windows(2).any(|w| w == ["--priority", "train"]);
        assert_eq!(has, want, "{priority:?}: {:?}", row.args);
    }
}

/// The class (queue time counted as run time, ER-21): every row whose `./dev` child takes a `throttle` slot of its own
/// ([`gates::SLOT_TAKING_DEV_COMMANDS`]) passes the run's priority on and is marked for the queue status channel, whatever row it is;
/// no other row carries the mark. And such a row is never heavy itself (ER-43): a row that held a slot while its child waited for
/// another would wait for the capacity its own work needs.
#[test]
fn every_row_whose_dev_child_takes_a_slot_passes_the_priority_on_and_none_holds_a_slot_itself() {
    use crate::priority::Priority;
    let mut f = facts();
    f.priority = Priority::Train;
    f.goldens = Ok(vec!["ci-run-golden".into()]);
    let c = Change {
        files: vec![
            "crates/paddock-proc/src/lib.rs".into(),
            "crates/paddock-proc/Cargo.toml".into(),
            "apps/dyno/crates/dyno-core/src/a.rs".into(),
        ],
        ranges: vec!["abc..HEAD".into()],
        base: Some("origin/main".into()),
        moved: false,
    };
    let planned = plan_gates(&plan(), &c, &f);
    let dev = f.dev_exe.clone().expect("a dev program");
    let mut slot_takers = Vec::new();
    for g in run_gates(&planned) {
        let takes = g.program == dev
            && super::super::gates::SLOT_TAKING_DEV_COMMANDS
                .iter()
                .any(|cmd| g.args.len() >= cmd.len() && g.args.iter().zip(cmd.iter()).all(|(a, b)| a == b));
        assert_eq!(
            g.children_queue, takes,
            "{}: the mark must be exactly the slot-taking dev children: {:?}",
            g.id, g.args
        );
        if takes {
            slot_takers.push(g.id.clone());
            assert!(g.args.windows(2).any(|w| w == ["--priority", "train"]), "{}: {:?}", g.id, g.args);
            assert!(!g.heavy, "{} holds a slot while its child queues for another (ER-43)", g.id);
        }
    }
    assert!(
        slot_takers.contains(&"goldens".to_string()),
        "the control: the goldens row is one: {slot_takers:?}"
    );
}

/// The shared-crate dependency guard runs when a manifest, a lockfile, the hack config or the pins file changed, with `./dev locks guard`
/// (ER-41: the files that can bring in its class), and a push of anything else skips it with the reason.
#[test]
fn the_locks_guard_row_runs_for_a_manifest_a_lockfile_the_hack_config_or_the_pins_file() {
    for file in [
        "crates/paddock-repo-graph/Cargo.toml",
        "apps/dyno/Cargo.lock",
        "crates/.config/hakari.toml",
        "docs/shared-crate-features.toml",
    ] {
        let planned = plan_gates(&plan(), &change(&[file]), &facts());
        let row = planned
            .iter()
            .find_map(|p| match p {
                Planned::Run(g) if g.id == "locks-guard" => Some(g),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{file}: {:?}", ids(&planned)));
        assert_eq!(row.args, ["locks", "guard"], "{file}");
    }
    let planned = plan_gates(&plan(), &change(&["crates/paddock-repo-graph/src/lib.rs", "docs/x.md"]), &facts());
    assert!(
        planned
            .iter()
            .any(|p| matches!(p, Planned::Skip { id, reason } if id == "locks-guard" && reason.text().contains("Cargo.toml"))),
        "{:?}",
        ids(&planned)
    );
}

#[test]
fn what_the_change_does_not_reach_is_skipped_with_a_reason() {
    let docs = json!({"conformance": false, "apps": [], "packages": {}});
    let c = Change {
        files: vec!["docs/x.md".into()],
        ranges: vec![],
        ..Change::default()
    };
    let planned = plan_gates(&docs, &c, &facts());
    // Conformance, its tests and the gate register run on every push, whatever the plan says (ER-41); the rest of the fixed rows
    // either run too (a row that runs whatever changed, like the member audits) or are skipped with a reason. The list is read
    // from the row table and the planner's own answer, never typed here (ER-42): a new row cannot break this test.
    let run = ids(&planned);
    for always in ["conformance", "conformance-tests", "gates-register"] {
        assert!(run.contains(&always.to_string()), "{always} runs on every push: {run:?}");
    }
    let skipped_ids: Vec<String> = planned
        .iter()
        .filter_map(|p| {
            if let Planned::Skip { id, .. } = p {
                Some(id.as_str())
            } else {
                None
            }
        })
        .flat_map(|id| id.split(", "))
        .map(String::from)
        .collect();
    for row in crate::gate_rows::row_set() {
        assert!(
            run.iter().any(|r| r == row) || skipped_ids.iter().any(|s| s == row),
            "{row} is neither run nor skipped with a reason for a docs change: run {run:?}, skipped {skipped_ids:?}"
        );
    }
    assert!(
        run.iter().all(|r| crate::gate_rows::row_set().contains(&r.as_str())),
        "a docs change plans only fixed rows: {run:?}"
    );
    let skipped: Vec<String> = planned
        .iter()
        .filter_map(|p| {
            if let Planned::Skip { reason, .. } = p {
                Some(reason.text())
            } else {
                None
            }
        })
        .collect();
    assert!(skipped.len() >= 5 && skipped.iter().all(|r| !r.is_empty()), "{skipped:?}");
    // An app-only change: Windows only where CI lints it.
    let app = plan_gates(&plan(), &change(&["apps/debrief/src/a.rs"]), &facts());
    let got = ids(&app);
    assert!(
        !got.contains(&"clippy-windows apps/debrief".to_string()),
        "debrief has no windowsClippy: {got:?}"
    );
}

/// A workspace without a `paddock.ci.json` (tools/paddock-dev) says why it has no Windows lint: CI's own job lints it natively on
/// its Windows leg. The app wording stays for apps, which can opt in with `windowsClippy`.
#[test]
fn the_windows_skip_reason_names_the_real_cause_per_workspace() {
    assert!(windows_skip_reason("tools/paddock-dev").contains("Windows leg natively"));
    assert!(!windows_skip_reason("tools/paddock-dev").contains("windowsClippy"));
    assert!(windows_skip_reason("apps/debrief").contains("windowsClippy"));
}

/// The Windows Clippy (xwin, native on the Mac) also covers the developer tools (user, 2026-11-26: four Windows-only CI failures in
/// `tools/paddock-dev` in one day, the latest an import used only by `cfg(unix)` tests). The plan selects it like the other rows: a tool
/// the change reaches gets the row, as a heavy row (so it runs beside the others and reuses sccache through the gate's wrapper) in its
/// own `xwin` build folder; a tool the change does not reach gets none.
#[test]
fn the_windows_lint_runs_for_paddock_dev_and_throttle_when_the_plan_reaches_them() {
    let mut p = plan();
    p["packages"]["tools/paddock-dev"] = json!(["paddock-dev"]);
    p["packages"]["tools/throttle"] = json!(["throttle"]);
    let f = facts();
    for (tool, files) in [
        ("tools/paddock-dev", &["tools/paddock-dev/src/pre_push/tests.rs"][..]),
        ("tools/throttle", &["tools/throttle/src/main.rs"][..]),
    ] {
        let planned = plan_gates(&p, &change(files), &f);
        let row = run_gates(&planned)
            .into_iter()
            .find(|g| g.id == format!("clippy-windows {tool}"))
            .unwrap_or_else(|| panic!("no Windows lint planned for {tool}: {:?}", ids(&planned)));
        // The flags that make an import used only by `cfg(unix)` tests red: the tests are compiled (`--all-targets`) and warnings deny.
        assert_eq!(
            row.args.join(" "),
            "xwin clippy --config build.target-dir='/t/xwin' --target x86_64-pc-windows-msvc --workspace --all-targets --locked -- -D warnings",
            "{tool}"
        );
        assert_eq!(
            (row.cwd.as_str(), row.heavy),
            (tool, true),
            "a heavy row in the tool's own folder: it runs beside the others"
        );
        assert_eq!(row.need, Need::Tool("cargo-xwin".into()));
        assert!(
            row.build_dir.as_deref().is_some_and(|d| d.ends_with("/xwin")),
            "{:?}",
            row.build_dir
        );
        assert!(
            row.env.iter().all(|(k, _)| !k.starts_with("CARGO_")),
            "sccache hashes CARGO_* variables"
        );
    }
    // Selected by the plan: a change that reaches neither tool plans neither row; an app without `windowsClippy` keeps its own reason.
    let planned = plan_gates(&p, &change(&["tools/paddock-dev/src/a.rs", "apps/debrief/src/a.rs"]), &f);
    assert!(
        !ids(&planned).iter().any(|i| i == "clippy-windows tools/throttle"),
        "{:?}",
        ids(&planned)
    );
    let app = planned
        .iter()
        .find_map(|g| match g {
            Planned::Skip { id, reason } if id == "clippy-windows apps/debrief" => Some(reason.text()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no Windows skip for debrief: {planned:?}"));
    assert!(app.contains("windowsClippy"), "{app}");
}

/// ER-41 (user, 2026-11-14): a branch's touched-file tests passed and the full conformance run failed (lib-usage.test.mjs on
/// fix/spotter-release-plan-verdict; train 8's registry entry that sliced ci.yml with sed). The push gate runs the conformance row
/// and the conformance tests on every push, even one the plan says does not reach them.
#[test]
fn conformance_and_its_tests_run_on_every_push_whatever_changed() {
    let unrelated = json!({"conformance": false, "apps": [], "packages": {}});
    for files in [&["docs/x.md"][..], &["apps/dyno/app/src/a.ts"], &["Mystery"], &[]] {
        let planned = plan_gates(&unrelated, &change(files), &facts());
        let by = |id: &str| run_gates(&planned).into_iter().find(|g| g.id == id).cloned();
        let row = by("conformance").unwrap_or_else(|| panic!("conformance is not run for {files:?}: {planned:?}"));
        assert_eq!(
            (row.program.as_str(), row.args.join(" ")),
            ("/x/dev", "ci run conformance paddock".to_string())
        );
        let tests = by("conformance-tests").unwrap_or_else(|| panic!("the conformance tests are not run for {files:?}: {planned:?}"));
        assert_eq!(
            (tests.program.as_str(), tests.args.join(" "), tests.cwd.as_str()),
            ("/x/dev", "ci run conformance tests".to_string(), ""),
            "CI's own step (`./dev ci run conformance tests`, the `tests` list of conformance/paddock.ci.json)"
        );
        assert_eq!(tests.rank, 0, "a cheap gate: it starts before any Clippy");
        assert_eq!(
            tests.env,
            [("PADDOCK_GATE_TARGET_DIR".to_string(), "/t".to_string())],
            "no test-process cap is set (user decision 652): node's own default applies"
        );
    }
}

/// The member gate of `./dev merge check --gates` runs this push gate on the merge commit, so the audits are in the member gate
/// when they are in this plan for every change (ER-41; user, 2026-11-17).
#[test]
fn the_member_audits_run_in_the_member_gate_whatever_changed_through_the_one_declared_profile_and_block() {
    let unrelated = json!({"conformance": false, "apps": [], "packages": {}});
    for files in [&["docs/x.md"][..], &["tools/paddock-dev/src/a.rs"], &["Mystery"], &[]] {
        let planned = plan_gates(&unrelated, &change(files), &facts());
        let g = run_gates(&planned)
            .into_iter()
            .find(|g| g.id == "member-audits")
            .cloned()
            .unwrap_or_else(|| panic!("the member audits are not run for {files:?}: {planned:?}"));
        assert_eq!(
            (g.program.as_str(), g.cwd.as_str(), g.args.join(" ")),
            (
                "cargo",
                "tools/paddock-dev",
                format!("nextest run --config build.target-dir='/t' --profile {AUDIT_PROFILE} --locked --no-tests=fail")
            ),
            "the audits are selected by the profile's declared filter, not by a list here (ER-42); an empty selection fails (ER-33)"
        );
        assert!(
            !g.env.iter().any(|(k, _)| k == "CARGO_TARGET_DIR" || k == "CARGO_BUILD_TARGET_DIR"),
            "the build folder is cargo configuration, never a CARGO_TARGET_DIR variable (sccache hashes it; cargo_target_lint): {:?}",
            g.env
        );
        assert!(g.heavy, "it compiles the test binary: through heavy with its core cap (ER-24)");
        assert_eq!(
            g.need,
            Need::Tool("cargo-nextest".into()),
            "no nextest is not measured, never a pass"
        );
        assert!(
            g.env.contains(&("RUSTUP_AUTO_INSTALL".to_string(), "0".to_string())),
            "ER-45: {:?}",
            g.env
        );
        assert!(g.next.contains(AUDIT_PROFILE), "{}", g.next);
    }
}

/// The source audits (the tool's own tests named `no_source_*`) are in the member gate by one name rule in the declared profile, not
/// by a list (ER-42): the rule selects every one of them. No process is started (a test restarting its own harness is a use the
/// self_exe audit rightly lists): the audits are found by reading the tool's own `src` for their names, as the audits themselves
/// read it, and matched against the filter's regexes. The positive control takes the rule's clause out of the REAL filter: both audits
/// drop out of the selection, so the gate would run none of them (and `--no-tests=fail` does not notice while the `it` audits run).
#[test]
fn the_member_gate_runs_the_source_audits_by_their_name_rule() {
    use super::super::gates::split_audit_filter;
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    let mut stack = vec![src];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "rs") {
                files.push(p);
            }
        }
    }
    assert!(files.len() > 50, "the scan read {} files: wrong folder?", files.len());
    let found = regex::Regex::new(concat!("fn ", "(no_source_file_[a-z0-9_]+)\\(")).unwrap();
    let mut names: Vec<String> = Vec::new();
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap();
        names.extend(
            found
                .captures_iter(&text)
                .map(|c| format!("{}::{}", f.file_stem().unwrap().to_string_lossy(), &c[1])),
        );
    }
    assert!(
        [
            "tool_cache::no_source_file_reads_its_own_path",
            "git_env::no_source_file_starts_git"
        ]
        .iter()
        .all(|n| names.iter().any(|x| x.starts_with(n))),
        "the scan found {names:?}"
    );
    let text = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".config/nextest.toml")).unwrap();
    let doc: toml::Table = text.parse().unwrap();
    let whole = doc["profile"][AUDIT_PROFILE]["default-filter"].as_str().unwrap().to_string();
    let selected = |filter: &str| -> Vec<String> {
        let (_, rest) = split_audit_filter(filter).expect("the filter starts with its binary(it) group");
        let re: Vec<regex::Regex> = rest
            .split("test(/")
            .skip(1)
            .map(|c| regex::Regex::new(c.split("/)").next().unwrap()).unwrap())
            .collect();
        names.iter().filter(|n| re.iter().any(|r| r.is_match(n))).cloned().collect()
    };
    assert_eq!(
        selected(&whole).len(),
        names.len(),
        "every source audit is selected: {:?}",
        selected(&whole)
    );
    // The control: the real filter without the rule's clause selects none of them.
    let clause = "| test(/::no_source_file_/)";
    assert!(whole.contains(clause), "the rule's clause is in the profile: {whole}");
    let without = whole.replacen(clause, "", 1);
    assert!(
        selected(&without).is_empty(),
        "without the clause the audits drop out: {:?}",
        selected(&without)
    );
}

/// Every `kind(lib) & test(/regex/)` clause of the member-audits filter selects at least one test of the lib, so a renamed lib audit
/// (the ownership test, train 2026-11-26-c) cannot drop out of the member gate silently: `--no-tests=fail` only sees an empty selection
/// as a whole (ER-33). The lib's test names are read from its sources (a test never starts its own test program: tool_cache's
/// `no_source_file_reads_its_own_path_except_through_self_exe`): each `#[test]` function as `<module path>::<name>` and
/// `<module path>::tests::<name>`. The control: a clause whose regex names no test is found empty.
#[test]
fn every_lib_clause_of_the_member_audits_selects_a_test_of_the_lib() {
    use super::super::gates::split_audit_filter;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(root.join(".config/nextest.toml")).unwrap();
    let doc: toml::Table = text.parse().unwrap();
    let whole = doc["profile"][AUDIT_PROFILE]["default-filter"].as_str().unwrap().to_string();
    let (_, rest) = split_audit_filter(&whole).expect("the filter starts with its binary(it) group");
    let clauses: Vec<String> = rest
        .split("kind(lib)")
        .skip(1)
        .filter_map(|c| c.split("test(/").nth(1).and_then(|r| r.split("/)").next()).map(str::to_string))
        .collect();
    assert!(!clauses.is_empty(), "the filter has a kind(lib) clause: {rest}");
    let src = root.join("src");
    let inline_mod = regex::Regex::new(r"(?m)^\s*(?:pub(?:\([a-z]+\))? )?mod ([a-z0-9_]+)\s*\{").unwrap();
    let test_fn = regex::Regex::new(r"#\[test\]\s*(?:#\[[^\]]*\]\s*)*fn ([a-z0-9_]+)\(").unwrap();
    let mut names = Vec::new();
    let mut stack = vec![src.clone()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            if p.extension().is_none_or(|x| x != "rs") {
                continue;
            }
            let rel = p.strip_prefix(&src).unwrap().with_extension("");
            let mut parts: Vec<String> = rel.iter().map(|c| c.to_string_lossy().to_string()).collect();
            if parts.last().is_some_and(|l| l == "mod" || l == "lib" || l == "main") {
                parts.pop();
            }
            let module = parts.join("::");
            let text = std::fs::read_to_string(&p).unwrap();
            for c in test_fn.captures_iter(&text) {
                let prefix = if module.is_empty() { String::new() } else { format!("{module}::") };
                names.push(format!("{prefix}{}", &c[1]));
                names.push(format!("{prefix}tests::{}", &c[1]));
                // A test in an inline module of the file (`mod command_tree_snapshot { #[test] fn .. }` in cli.rs): the nearest inline
                // module before it, by position (an approximation: a module that closed before the test is not tracked).
                let before = &text[..c.get(0).map_or(0, |m| m.start())];
                if let Some(m) = inline_mod.captures_iter(before).last() {
                    names.push(format!("{prefix}{}::{}", &m[1], &c[1]));
                }
            }
        }
    }
    assert!(names.len() > 200, "the lib's tests were read: {}", names.len());
    let selects = |re: &str| {
        let re = regex::Regex::new(re).unwrap_or_else(|e| panic!("`{re}` is not a regex: {e}"));
        names.iter().any(|n| re.is_match(n))
    };
    for c in &clauses {
        assert!(
            selects(c),
            "the {AUDIT_PROFILE} lib clause `{c}` matches no test of the lib: renamed or removed (.config/nextest.toml)"
        );
    }
    assert!(
        selects("^repo_model::tests::graph_every_tracked_file_of_the_tree_has_an_owner"),
        "the reader finds the ownership test"
    );
    assert!(
        !selects("^repo_model::tests::graph_every_tracked_file_renamed_away"),
        "the control finds an empty clause"
    );
}

/// The modules of `tests/it` the member-audits filter takes whole: the alternation of its first name class (`test(/^(a|b|c)::/)`).
fn member_audit_it_modules() -> std::collections::BTreeSet<String> {
    use super::super::gates::split_audit_filter;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(root.join(".config/nextest.toml")).unwrap();
    let doc: toml::Table = text.parse().unwrap();
    let whole = doc["profile"][AUDIT_PROFILE]["default-filter"].as_str().unwrap().to_string();
    let (group, _) = split_audit_filter(&whole).expect("the filter starts with its binary(it) group");
    let class = regex::Regex::new(r"test\(/\^\(([a-z0-9_|]+)\)::/\)").unwrap();
    class.captures(&group).expect("the first name class of the binary(it) group")[1]
        .split('|')
        .map(str::to_string)
        .collect()
}

/// A change to a workflow or action is judged by the tests that read `.gitea/` (landings 58 and 59 and four reds of 2026-12-21 came from
/// tests a developer's push did not run): every file of `tests/it` that names `.gitea` is a module the member-audits filter takes, with no
/// list of exceptions, so a new such file is red here until it is in the filter (ER-33, ER-41). The controls: the real cases that went red.
#[test]
fn every_it_file_that_names_gitea_is_a_member_audits_module() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let modules = member_audit_it_modules();
    let mut named = 0;
    let mut missing = Vec::new();
    for e in std::fs::read_dir(root.join("tests/it")).unwrap().flatten() {
        let p = e.path();
        if p.extension().is_none_or(|x| x != "rs") {
            continue;
        }
        let stem = p.file_stem().unwrap().to_string_lossy().to_string();
        if std::fs::read_to_string(&p).unwrap().contains(".gitea") {
            named += 1;
            if !modules.contains(&stem) && stem != "main" {
                missing.push(stem);
            }
        }
    }
    assert!(named > 20, "the control: the files that name .gitea were found ({named})");
    assert!(
        missing.is_empty(),
        "tests/it files that name `.gitea` and are not a module of the {AUDIT_PROFILE} filter (add them to its first name class in .config/nextest.toml): {missing:?}"
    );
    assert!(
        !modules.contains("a_module_nobody_wrote"),
        "the control: the reader tells a module from a stranger"
    );
}

/// The three real cases of 2026-12-21 where a push passed and a later run was red, each named by its module and test: a push's filter
/// (the profile's modules minus the `graph_` and `tree_` cost classes, [`audit_dev_filter`]) runs the first, the member gate (the whole
/// profile) runs the second, and the conformance row runs the third. The second is a `graph_` test, so a push leaves it to the member gate
/// by design; it must not be selected by a push.
#[test]
fn the_real_cases_of_a_workflow_change_are_selected_where_they_are_meant_to_run() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let modules = member_audit_it_modules();
    let in_push = |module: &str, name: &str| modules.contains(module) && crate::test_cost::declared(name).is_none();
    // 1. job-record/action.yml reading `env.` (C184): job_model, a plain test.
    let job_record = "the_job_record_action_uploads_through_the_pinned_fork_and_calls_the_command_it_has";
    assert!(
        std::fs::read_to_string(root.join("tests/it/job_model.rs"))
            .unwrap()
            .contains(job_record),
        "the case exists"
    );
    assert!(in_push("job_model", job_record), "a push runs the job-record action's audit");
    // 2. a `run:` line of ci.yml that gates no clippy or nextest line: packages, a `graph_` test (the member gate's).
    let graph = "graph_the_real_ci_model_gates_a_clippy_and_a_nextest_line_for_every_workspace_member";
    assert!(
        std::fs::read_to_string(root.join("tests/it/packages.rs")).unwrap().contains(graph),
        "the case exists"
    );
    assert!(
        modules.contains("packages") && !in_push("packages", graph),
        "the member gate takes it, a push leaves a graph_ test out"
    );
    // 3. app-gates/action.yml: the conformance test that loads the action runs in the conformance row.
    let mjs = root.join("../../conformance/test/app-gates-member-filter.test.mjs");
    assert!(
        std::fs::read_to_string(mjs).unwrap().contains("loadAction('app-gates')"),
        "the case exists"
    );
}

/// A developer's push runs the audits when the change reaches anything they read (they scan the whole tree: the tool's sources, the
/// shared crates, conformance, the registers), so a builder meets safe_remove_lint, the parity corpus and the allow-list parity before
/// the train does (the recurring miss of 2026-11-28: a push passed, the member gate failed member-audits). It skips with a reason only
/// when every changed file is prose no audit reads ([`AUDIT_BLIND`]), and the member gate runs them whatever changed.
#[test]
fn a_developers_push_runs_the_member_audits_when_a_change_reaches_what_they_read_and_skips_prose_only_changes() {
    let off = Facts {
        member_gate: false,
        ..facts()
    };
    for files in [
        &["tools/paddock-dev/src/test_cache/probe.rs"][..],
        &["crates/a.rs"],
        &["docs/gates.toml"],
        &["docs/adr/0001-x.md", "tools/paddock-dev/src/a.rs"],
        &["Mystery"],
        &[],
    ] {
        let planned = plan_gates(&plan(), &change(files), &off);
        assert!(ids(&planned).contains(&"member-audits".to_string()), "{files:?}: {planned:?}");
    }
    for files in [&["docs/adr/0999-x.md"][..], &["docs/research/a.md", "docs/plans/b.md"]] {
        let planned = plan_gates(&plan(), &change(files), &off);
        assert!(
            !ids(&planned).contains(&"member-audits".to_string()),
            "{files:?}: {:?}",
            ids(&planned)
        );
        assert!(
            planned
                .iter()
                .any(|p| matches!(p, Planned::Skip { id, reason } if id == "member-audits" && reason.text().contains("no audit reads"))),
            "skipped with its reason: {planned:?}"
        );
    }
    // The developer's run is the source audits only: the member gate's command plus the declared filter; the gate itself has none.
    let dev = plan_gates(&plan(), &change(&["tools/paddock-dev/src/test_cache/probe.rs"]), &off);
    let g = run_gates(&dev).into_iter().find(|g| g.id == "member-audits").expect("planned");
    let args = g.args.join(" ");
    assert!(args.ends_with(&format!("-E {}", audit_dev_filter())), "{args}");
    assert!(
        audit_dev_filter().contains("test(/(^|::)graph_[^:]*$/)") && audit_dev_filter().contains("test(/(^|::)tree_[^:]*$/)"),
        "the class filters come from test_cost::Class: {}",
        audit_dev_filter()
    );
    let gate = plan_gates(&plan(), &change(&["tools/paddock-dev/src/test_cache/probe.rs"]), &facts());
    let g = run_gates(&gate).into_iter().find(|g| g.id == "member-audits").expect("planned");
    assert!(!g.args.iter().any(|a| a == "-E"), "the member gate runs every audit: {:?}", g.args);
    // Positive control (ER-33): a change with an unknown base is never judged prose-only, and the member gate runs whatever changed.
    let unknown = Change {
        base: None,
        ..change(&["docs/adr/0999-x.md"])
    };
    assert!(ids(&plan_gates(&plan(), &unknown, &off)).contains(&"member-audits".to_string()));
    assert!(ids(&plan_gates(&plan(), &change(&["docs/adr/0999-x.md"]), &facts())).contains(&"member-audits".to_string()));
}

/// ADR 0123 §7: the job-model check is a member-gate row (a layout change fails before a train, ER-9, ER-53), runs `./dev ci job-model check`
/// whatever changed (ER-41: ci.yml's layout can be broken from the planner or an action), and a developer's push skips it with the
/// reason. Removing the row fails this test (ER-33).
#[test]
fn the_job_model_row_runs_in_the_member_gate_whatever_changed_and_a_developers_push_skips_it() {
    let on = plan_gates(
        &plan(),
        &change(&["crates/a.rs"]),
        &Facts {
            member_gate: true,
            ..facts()
        },
    );
    let row = on
        .iter()
        .find_map(|p| match p {
            Planned::Run(g) if g.id == "job-model" => Some(g),
            _ => None,
        })
        .unwrap_or_else(|| panic!("the member gate has a job-model row: {:?}", ids(&on)));
    assert_eq!(row.args, ["ci", "job-model", "check"]);
    let off = plan_gates(
        &plan(),
        &change(&["crates/a.rs"]),
        &Facts {
            member_gate: false,
            ..facts()
        },
    );
    assert!(
        off.iter()
            .any(|p| matches!(p, Planned::Skip { id, reason } if id == "job-model" && reason.text().contains("--member-gate"))),
        "{off:?}"
    );
}

/// A failing audit fails the gate (exit 1, one `::error::` line with the rerun command), and a runner without nextest or one that
/// cannot start it is never a pass.
#[test]
fn a_failing_member_audit_fails_the_gate_and_a_missing_nextest_is_not_measured() {
    let planned = plan_gates(&plan(), &change(&["crates/a.rs"]), &facts());
    let rows = run_all(
        &planned,
        &Fake {
            fail: vec!["member-audits".into()],
            ..Fake::default()
        },
    );
    let report = render("h", &rows);
    assert_eq!(report.exit, Exit::Findings, "{}", report.text);
    let line = report
        .text
        .lines()
        .find(|l| l.contains("::error::member-audits"))
        .unwrap_or_else(|| panic!("{}", report.text));
    assert!(
        line.contains(&format!(
            "Re-run alone: cd tools/paddock-dev && cargo nextest run --config {} --profile member-audits",
            super::super::gates::shell_quote("build.target-dir='/t'")
        )),
        "{line}"
    );
    let rows = run_all(
        &planned,
        &Fake {
            no_tools: vec!["cargo-nextest".into()],
            ..Fake::default()
        },
    );
    assert!(nm(&verdicts(&rows)["member-audits"]).is_some(), "not measured, never passed");
    assert_eq!(render("h", &rows).exit, Exit::NotMeasured);
    // The positive control: with every gate green the row passes, so the two verdicts above come from the audit and not from the harness.
    let rows = run_all(&planned, &Fake::default());
    assert!(passed(&verdicts(&rows)["member-audits"]));
}

#[test]
fn a_unreadable_conformance_line_makes_the_check_broken_not_passed() {
    let mut f = facts();
    f.conformance = Some(Err("ci.yml has no line".into()));
    let planned = plan_gates(&plan(), &change(&["crates/a.rs"]), &f);
    assert!(
        planned
            .iter()
            .any(|p| matches!(p, Planned::Broken { id, .. } if id == "conformance"))
    );
    let rows = run_all(&planned, &Fake::default());
    assert_eq!(render("h", &rows).exit, Exit::CheckBroken);
}

/// Decision 766 a: `./dev land` checks a merged tree whose registers may be newer than main's tool (land-20261218135240-79296 stopped on
/// an unknown key of `docs/ci-rule54.toml`, one the branch added and main's tool did not know). The rows that read the
/// tree's own registers (`gates-register`, `goldens`) run with the tree's own tool when one is named; every other row stays with this
/// program.
#[test]
fn the_self_check_rows_run_with_the_trees_own_tool_when_one_is_named() {
    let f = Facts {
        tree_exe: Some("/tree/paddock-dev".into()),
        goldens: Ok(vec!["check-lists".into()]),
        ..facts()
    };
    let unrelated = json!({"conformance": false, "apps": [], "packages": {}});
    let planned = plan_gates(&unrelated, &change(&["tools/paddock-dev/src/lib.rs"]), &f);
    let program = |id: &str| {
        run_gates(&planned)
            .into_iter()
            .find(|g| g.id == id)
            .unwrap_or_else(|| panic!("{id} not planned: {planned:?}"))
            .program
            .clone()
    };
    assert_eq!(program("gates-register"), "/tree/paddock-dev");
    assert_eq!(program("goldens"), "/tree/paddock-dev");
    assert_eq!(program("registrations"), "/x/dev", "a row of shared state stays with this program");
    assert_eq!(program("conformance"), "/x/dev");
    // Control: with no tree tool named, every dev row is this program.
    let plain = plan_gates(
        &unrelated,
        &change(&["tools/paddock-dev/src/lib.rs"]),
        &Facts { tree_exe: None, ..f },
    );
    assert!(
        run_gates(&plain)
            .iter()
            .filter(|g| g.id == "gates-register")
            .all(|g| g.program == "/x/dev")
    );
}
