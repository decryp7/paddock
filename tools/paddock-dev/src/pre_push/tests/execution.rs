use super::*;

/// The JSON a reader gets names a failed row's cause and its step log, not the verdict alone (ER-27): `merge sync-member` read only
/// the verdict, so train z's failed `gates-register` printed no reason and no log. A pass carries neither.
#[test]
fn a_failed_row_names_its_cause_and_its_log_in_the_json() {
    let planned = plan_gates(&plan(), &change(&["crates/a.rs"]), &facts());
    let rows = run_all(
        &planned,
        &Fake {
            fail: vec!["fmt crates".into()],
            ..Fake::default()
        },
    );
    let report = render("h", &rows);
    let gates = report.data["gates"].as_array().expect("gates");
    let row = |id: &str| gates.iter().find(|g| g["id"] == id).unwrap_or_else(|| panic!("{id}: {gates:?}"));
    let failed = row("fmt crates");
    assert_eq!(failed["verdict"], "failed");
    assert!(failed["reason"].as_str().is_some_and(|r| r.contains("exit 1")), "{failed}");
    assert_eq!(failed["log"], "/logs/fmt crates.log", "{failed}");
    assert!(failed["next"].as_str().is_some_and(|n| n.contains("Re-run alone")), "{failed}");
    let passed = row("lockfile crates");
    assert!(passed.get("reason").is_none() && passed.get("log").is_none(), "{passed}");
}

#[test]
fn a_failure_is_one_line_with_the_cause_the_next_step_and_the_rerun_command() {
    let planned = plan_gates(&plan(), &change(&["crates/a.rs"]), &facts());
    let rows = run_all(
        &planned,
        &Fake {
            fail: vec!["fmt crates".into()],
            ..Fake::default()
        },
    );
    let report = render("h", &rows);
    assert_eq!(report.exit, Exit::Findings);
    let line = report
        .text
        .lines()
        .find(|l| l.contains("::error::fmt crates"))
        .unwrap_or_else(|| panic!("{}", report.text));
    assert!(
        line.contains("exit 1")
            && line.contains("Next step: format your own files")
            && line.contains("Re-run alone: cd crates && cargo fmt --all --check"),
        "{line}"
    );
    assert!(report.text.contains("error: boom"), "the tail of the output is shown");
    // A failure beats a not-measured row; a broken check beats both.
    let rows = run_all(
        &planned,
        &Fake {
            fail: vec!["fmt crates".into()],
            ..Fake::default()
        },
    );
    assert_eq!(render("h", &rows).exit, Exit::Findings);
}

#[test]
fn everything_green_exits_zero_and_cheap_gates_start_first() {
    let planned = plan_gates(&plan(), &change(&["crates/a.rs"]), &facts());
    let fake = Fake::default();
    let rows = run_all(&planned, &fake);
    assert_eq!(render("h", &rows).exit, Exit::Ok);
    let ran = fake.ran.lock().unwrap().clone();
    let first_clippy = ran.iter().position(|r| r.starts_with("clippy")).unwrap();
    let last_cheap = ran
        .iter()
        .rposition(|r| r.starts_with("fmt") || r == "conformance" || r == "commit-lint")
        .unwrap();
    assert!(
        last_cheap < first_clippy,
        "fmt, conformance and commit-lint before any Clippy: {ran:?}"
    );
}

#[test]
fn the_conformance_gate_runs_the_contracts_list_and_a_broken_contract_is_broken_never_a_pass() {
    // The real tree: the arguments the gate runs are the contract's (the one copy CI's `./dev ci run conformance paddock` runs).
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let args = crate::ci_run::contract::conformance_args_at(&root).unwrap();
    let f = Facts {
        conformance: Some(Ok(args.clone())),
        ..facts()
    };
    let planned = plan_gates(&plan(), &change(&["crates/a.rs"]), &f);
    let g = run_gates(&planned).into_iter().find(|g| g.id == "conformance").unwrap();
    assert_eq!(
        (g.program.as_str(), g.args.clone()),
        ("/x/dev", ["ci", "run", "conformance", "paddock"].map(String::from).to_vec()),
        "through the executor, like CI"
    );
    assert!(!args.is_empty());
    // An unreadable contract: the gate is BROKEN (exit 7), it does not silently run nothing.
    let f = Facts {
        conformance: Some(Err("conformance/paddock.ci.json cannot be read".into())),
        ..facts()
    };
    let planned = plan_gates(&plan(), &change(&["crates/a.rs"]), &f);
    assert!(
        planned
            .iter()
            .any(|p| matches!(p, Planned::Broken { id, .. } if id == "conformance"))
    );
}

/// The host and xwin Clippy read cargo's JSON messages for progress and name the build folder they use (so a cold one is
/// told from a warm one); every other row reads output lines. The folder is the one the row is given (`--config build.target-dir`).
#[test]
fn the_cargo_rows_read_json_progress_and_name_their_build_folder() {
    use crate::pre_push::progress::Progress;
    let mut f = facts();
    f.target_dir = None;
    f.builds = BuildsIn::Shared("/kept".into());
    let planned = plan_gates(&plan(), &change(&["crates/a.rs"]), &f);
    let get = |id: &str| {
        planned
            .iter()
            .find_map(|p| match p {
                Planned::Run(g) if g.id == id => Some(g.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no row {id}"))
    };
    for id in ["clippy crates", "clippy-windows crates"] {
        assert_eq!(get(id).progress, Progress::CargoJson, "{id}");
    }
    assert_eq!(
        get("clippy crates").build_dir.as_deref(),
        Some(format!("/kept{SEP}crates").as_str())
    );
    assert_eq!(
        get("clippy-windows crates").build_dir.as_deref(),
        Some(format!("/kept{SEP}crates/xwin").as_str())
    );
    assert_eq!(get("conformance-tests").progress, Progress::Lines);
    assert_eq!(get("conformance-tests").build_dir, None);
}

#[test]
fn a_gate_that_cannot_start_is_not_measured_never_passed() {
    let rows = run_all(
        &crates_gates(),
        &Fake {
            unstartable: vec!["fmt crates".into()],
            ..Fake::default()
        },
    );
    assert!(matches!(nm(&verdicts(&rows)["fmt crates"]), Some((reason, _)) if reason.contains("not installed")));
    assert_eq!(render("h", &rows).exit, Exit::NotMeasured);
}

#[test]
fn a_crashed_runner_and_a_row_that_never_ran_are_not_measured() {
    let fake = Fake {
        panics: vec!["fmt crates".into()],
        ..Fake::default()
    };
    let rows = run_all(&crates_gates(), &fake);
    let v = verdicts(&rows);
    assert!(matches!(nm(&v["fmt crates"]), Some((reason, _)) if reason.contains("crashed")));
    assert!(passed(&v["lockfile apps/dyno"]), "the other gates still ran");
    // A signal stops the rest: nothing starts, every gate that would run is not measured, none passes.
    let fake = Fake::default();
    let rows = run_all_with(
        &crates_gates(),
        &fake,
        &RunOpts {
            queue_stall: QUEUE_STALL,
            stop: &AtomicBool::new(true),
            subject: &test_subject(),
            reuse: None,
        },
    );
    assert!(fake.ran.lock().unwrap().is_empty());
    assert!(matches!(nm(&verdicts(&rows)["fmt crates"]), Some((reason, _)) if reason.contains("interrupted")));
}

#[test]
fn a_timeout_is_not_measured_and_does_not_tell_you_to_fix_lints() {
    let rows = run_all(
        &crates_gates(),
        &Fake {
            cut_short: vec!["clippy crates".into()],
            ..Fake::default()
        },
    );
    let Some((reason, next)) = nm(&verdicts(&rows)["clippy crates"]) else {
        panic!("{rows:?}")
    };
    assert!(
        reason.contains("timed out")
            && reason.contains("/logs/x.log")
            && next.contains("re-run it alone")
            && !next.contains("fix the lints"),
        "{reason} {next}"
    );
    assert_eq!(render("h", &rows).exit, Exit::NotMeasured);
}

/// ADR 0089: the row reads how the run ended; a failed run is a finding, never a pass (delete `done.success` and this goes red).
#[test]
fn a_row_from_a_run_reads_its_exit() {
    let run = |success: bool| Done {
        success,
        how: if success { "exit 0" } else { "exit 1" }.into(),
        tail: String::new(),
        log: None,
        timing: None,
        ending: crate::pre_push::exec::Ending::Exited,
    };
    assert_eq!(
        Row::from_run("g", &test_subject(), &run(true), "g (exit 1)", 1.0).kind(),
        Kind::Passed
    );
    let failed = Row::from_run("g", &test_subject(), &run(false), "g (exit 1)", 1.0);
    assert_eq!(failed.kind(), Kind::Failed);
    assert!(failed.reason().contains("g (exit 1)"));
}

#[test]
fn the_worst_finding_decides_the_exit_code_7_then_5_then_6() {
    let nm = Row::not_measured("r", "n");
    let failed = Row::failed("g", &test_subject(), "c".into(), String::new(), "n".into(), 1.0);
    let broken = Row::broken("c", "n");
    let row = |id: &str, v: &Row| (id.to_string(), v.clone());
    let all = [row("a", &nm), row("b", &failed), row("c", &broken)];
    assert_eq!(render("h", &all).exit, Exit::CheckBroken);
    assert_eq!(render("h", &all[..2]).exit, Exit::Findings);
    assert_eq!(render("h", &all[..1]).exit, Exit::NotMeasured);
    assert_eq!(render("h", &[row("x", &ran_ok("x", 0.1))]).exit, Exit::Ok);
}

#[test]
fn pitwalls_deny_needs_cargo_deny_and_an_empty_script_list_is_a_broken_check() {
    let planned = crates_gates();
    let deny = run_gates(&planned).into_iter().find(|g| g.id.starts_with("pitwall-deny")).unwrap();
    assert_eq!(deny.need, Need::Tool("cargo-deny".into()));
    let rows = run_all(
        &planned,
        &Fake {
            no_tools: vec!["cargo-deny".into()],
            ..Fake::default()
        },
    );
    assert!(matches!(nm(&verdicts(&rows)["pitwall-deny (licences, bans, sources)"]), Some((reason, _)) if reason.contains("cargo-deny")));
    let mut f = facts();
    for (tests, says) in [
        (Ok(vec![]), "has no *.test.mjs file"),
        (Err("no right".to_string()), "is not known: no right"),
    ] {
        f.pitwall_tests = tests;
        let planned = plan_gates(&plan(), &change(&["apps/pitwall/a.rs"]), &f);
        assert!(
            planned
                .iter()
                .any(|p| matches!(p, Planned::Broken { id, cause, .. } if id == "pitwall-scripts" && cause.contains(says))),
            "{says}"
        );
        assert!(!ids(&planned).contains(&"pitwall-scripts".to_string()));
    }
}

#[test]
fn the_table_names_what_ci_runs_that_this_gate_does_not() {
    let report = render("h", &run_all(&crates_gates(), &Fake::default()));
    for what in [
        "hakari",
        "machete",
        "cargo deny outside Pitwall",
        "TypeScript",
        "Linux Clippy and Linux tests",
        "reached only through dependencies",
    ] {
        assert!(report.text.contains(what), "{what} missing:\n{}", report.text);
    }
}

#[test]
fn a_named_not_measured_gate_may_pass_and_the_use_is_logged() {
    let state = tempfile::tempdir().unwrap();
    // A developer's push, on a machine without cargo-xwin: the Windows Clippy is the one row that cannot be measured.
    let push = Facts {
        member_gate: false,
        ..facts()
    };
    let mut rows = run_all(
        &plan_gates(&plan(), &change(&["crates/a.rs"]), &push),
        &Fake {
            no_tools: vec!["cargo-xwin".into()],
            ..Fake::default()
        },
    );
    assert_eq!(render("h", &rows).exit, Exit::NotMeasured);
    // A name that is not the gate's accepts nothing.
    accept_not_measured(&mut rows, &["clippy-windows".into()], state.path());
    assert_eq!(render("h", &rows).exit, Exit::NotMeasured);
    accept_not_measured(&mut rows, &["clippy-windows crates".into()], state.path());
    let report = render("h", &rows);
    assert_eq!(report.exit, Exit::Ok);
    assert!(report.text.contains("ACCEPTED      clippy-windows crates") && report.text.contains("logged"));
    assert!(
        report.text.contains("Pushed with 1 accepted not-measured row(s)") && !report.text.contains("Safe to push"),
        "{}",
        report.text
    );
    let log = std::fs::read_to_string(state.path().join("overrides.log")).unwrap();
    assert!(log.contains("gate=clippy-windows crates") && log.contains("cargo-xwin"), "{log}");
}

#[test]
fn the_pushed_commits_are_read_from_gits_pre_push_lines() {
    let zero = "0".repeat(40);
    let input = format!(
        "refs/heads/a aaa111 refs/heads/a {zero}\nrefs/heads/gone {zero} refs/heads/gone bbb222\nrefs/heads/c ccc333 refs/heads/c ddd444\n"
    );
    assert_eq!(parse_refs(&input), ["aaa111", "ccc333"], "a deletion pushes no commit");
    assert!(parse_refs("").is_empty());
}

#[test]
fn several_pushed_ranges_are_linted_each() {
    let c = Change {
        files: vec!["crates/a.rs".into()],
        ranges: vec!["m1..a".into(), "m2..b".into()],
        ..Change::default()
    };
    let got = ids(&plan_gates(&plan(), &c, &facts()));
    assert!(
        got.contains(&"commit-lint m1..a".to_string()) && got.contains(&"commit-lint m2..b".to_string()),
        "{got:?}"
    );
}

#[test]
fn only_workspaces_with_a_changed_file_of_their_own_are_linted() {
    let planned = plan_gates(&plan(), &change(&["crates/paddock-proc/src/lib.rs"]), &facts());
    let got = ids(&planned);
    for want in [
        "fmt crates",
        "clippy crates",
        "clippy-windows crates",
        "lockfile apps/dyno",
        "lockfile apps/pitwall",
    ] {
        assert!(got.contains(&want.to_string()), "{want}: {got:?}");
    }
    for not in [
        "fmt apps/dyno",
        "clippy apps/dyno",
        "clippy-windows apps/dyno",
        "clippy apps/pitwall",
    ] {
        assert!(!got.contains(&not.to_string()), "{not} is a dependent's: CI covers it: {got:?}");
    }
    let skip = planned
        .iter()
        .find_map(|p| {
            if let Planned::Skip { id, reason } = p {
                (id == "clippy dependents").then_some(reason.text())
            } else {
                None
            }
        })
        .unwrap();
    assert!(skip.contains("apps/dyno") && skip.contains("CI covers"), "{skip}");
    // The longest workspace folder owns a file: a fuzz or sub-workspace file is not its parent's.
    let own = super::super::gates::own_workspaces(
        &plan(),
        &[
            "apps/debrief/src/a.rs".to_string(),
            "apps/dyno/notes.txt".to_string(),
            "docs/x.md".to_string(),
        ],
    );
    assert_eq!(own.into_iter().collect::<Vec<_>>(), ["apps/debrief", "apps/dyno"]);
}
