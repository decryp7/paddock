//! `dev coverage-gate` against the script it replaced (user decision 379): `tests/golden/coverage-gate/cases.json` holds what
//! `scripts/coverage-gate.mjs` printed and exited with on each case (the lcov text, the minimum),
//! recorded by running the script. The port must print the same lines and exit alike, less what its first line said about the attribute
//! lines of Tauri, which it left out until roadmap 1706. The usage case differs on purpose (module doc of `coverage_gate`).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_cli::Exit;
use paddock_dev::coverage_gate::{self, CoverageGateArgs, SECURITY, crate_of, gate};
use paddock_dev::js_value::{js_number, js_show, to_fixed2};
use serde_json::Value;
use std::path::Path;

fn cases() -> Vec<Value> {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/coverage-gate/cases.json");
    let v: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    assert!(v.len() > 15, "a loop over a few cases proves little");
    v
}

#[test]
fn every_recorded_case_prints_what_the_script_printed() {
    for c in cases() {
        let name = c["name"].as_str().unwrap();
        let minimum = c["minimum"].as_str().unwrap_or(coverage_gate::DEFAULT_MINIMUM);
        let (exit, lines) = gate(c["lcov"].as_str().unwrap(), minimum, &[]);
        // The one deliberate difference in the text: the warning names the file that holds the list now.
        let want = c["stdout"]
            .as_str()
            .unwrap()
            .replace("scripts/coverage-gate.mjs", "tools/paddock-dev/src/coverage_gate.rs");
        assert_eq!(format!("{}\n", lines.join("\n")), want, "{name}");
        assert_eq!(i64::from(exit.code()), c["exit"].as_i64().unwrap(), "{name}");
    }
}

#[test]
fn the_cases_hold_every_kind_of_answer() {
    let all = cases();
    for code in [0, 1] {
        assert!(all.iter().any(|c| c["exit"] == code), "positive control: a case exits {code}");
    }
    let said = |t: &str| all.iter().any(|c| c["stdout"].as_str().unwrap().contains(t));
    for t in [
        "::error::",
        "::warning::security code: not measured",
        "::warning::security code line coverage",
        "security lines ",
    ] {
        assert!(said(t), "positive control: a recorded case prints {t}");
    }
}

#[test]
fn the_security_list_names_the_three_areas_and_not_the_test_double() {
    let hit = |p: &str| SECURITY.iter().any(|s| (s.matches)(p));
    assert!(hit("/w/crates/paddock-env/src/private.rs"));
    assert!(hit("crates/paddock-service/src/privileged/install.rs"));
    assert!(hit("crates/paddock-ipc/src/trust.rs"));
    assert!(!hit("crates/paddock-env/src/dirs.rs"));
    assert!(!hit("crates/paddock-service/src/privileged/trust_fake.rs"));
    assert!(hit("crates/paddock-service/src/privileged/trust.rs"));
    assert!(!hit("xpaddock-env/src/private.rs"), "the area starts at a folder boundary");
}

#[test]
fn crate_of_names_the_folder_after_crates_or_the_first_folder() {
    assert_eq!(crate_of("/work/paddock/crates/paddock-proc/src/lib.rs"), "paddock-proc");
    assert_eq!(crate_of("paddock-ipc/src/a.rs"), "paddock-ipc");
    assert_eq!(crate_of("lib.rs"), "(other)");
}

#[test]
fn to_fixed2_rounds_an_exact_tie_up_like_javascript() {
    assert_eq!(to_fixed2(3.125), "3.13");
    assert_eq!(to_fixed2(0.375), "0.38");
    assert_eq!(to_fixed2(60.0), "60.00");
    assert_eq!(to_fixed2(100.0 / 3.0), "33.33");
}

#[test]
fn js_number_reads_what_number_reads() {
    assert_eq!(js_number(" 50 "), 50.0);
    assert_eq!(js_number(""), 0.0);
    assert_eq!(js_number("66.5"), 66.5);
    assert!(js_number("abc").is_nan());
    assert!(js_number("inf").is_nan(), "Rust would read it, JavaScript does not");
    assert!(js_number("nan").is_nan());
}

fn lcov_in(dir: &Path, text: &str) -> std::path::PathBuf {
    let p = dir.join("lcov.info");
    std::fs::write(&p, text).unwrap();
    p
}

#[test]
fn the_command_gates_a_real_file_and_exits_by_the_verdict() {
    let d = tempfile::tempdir().unwrap();
    let ok = lcov_in(d.path(), "SF:/nowhere/x.rs\nDA:1,1\nDA:2,1\nend_of_record\n");
    let r = coverage_gate::command(&CoverageGateArgs::new(Some(ok), None)).unwrap();
    assert_eq!(r.exit, Exit::Ok);
    let bad = lcov_in(d.path(), "SF:/nowhere/x.rs\nDA:1,0\nend_of_record\n");
    let r = coverage_gate::command(&CoverageGateArgs::new(Some(bad), Some("50".into()))).unwrap();
    assert_eq!(r.exit, Exit::Failure, "positive control: the gate can fail");
}

#[test]
fn a_call_without_a_file_is_a_usage_error_and_an_unreadable_file_an_error_line() {
    let e = coverage_gate::command(&CoverageGateArgs::new(None, None)).err().unwrap();
    assert_eq!(e.exit, Exit::Usage);
    let e = coverage_gate::command(&CoverageGateArgs::new(Some("/no/such/lcov.info".into()), None))
        .err()
        .unwrap();
    assert_eq!(e.exit, Exit::Failure);
    assert!(
        e.message.contains("::error::coverage-gate: /no/such/lcov.info cannot be read"),
        "{}",
        e.message
    );
}

#[test]
fn js_show_prints_numbers_like_a_template_string() {
    assert_eq!(js_show(90.0), "90");
    assert_eq!(js_show(66.5), "66.5");
    assert_eq!(js_show(-0.0), "0");
    assert_eq!(js_show(f64::NAN), "NaN");
}

#[test]
fn a_minimum_that_is_not_a_number_is_refused_with_the_next_step_not_judged_as_nan() {
    // ER-33: the script printed `NaN` in an error line; a gate whose floor cannot be read says so and stops.
    let d = tempfile::tempdir().unwrap();
    let ok = lcov_in(d.path(), "SF:/nowhere/x.rs\nDA:1,1\nend_of_record\n");
    for bad in ["abc", "", "  ", "NaN", "0x10", "1e999"] {
        let e = coverage_gate::command(&CoverageGateArgs::new(Some(ok.clone()), Some(bad.into())))
            .err()
            .unwrap_or_else(|| panic!("{bad:?} was accepted"));
        assert_eq!(e.exit, Exit::Usage, "{bad:?}");
        assert!(
            e.message.contains("minimum") && e.message.contains(bad.trim()),
            "{bad:?}: {}",
            e.message
        );
    }
    // Positive control: a plain number still gates.
    assert!(coverage_gate::command(&CoverageGateArgs::new(Some(ok), Some("66.5".into()))).is_ok());
}

/// Each library that is named has the floor of its own; what isn't named is shown without one.
#[test]
fn the_floor_holds_for_each_named_library_and_a_missing_one_is_no_pass() {
    let file = |name: &str, hit: u32, missed: u32| {
        let lines: String = (0..hit + missed).map(|n| format!("DA:{n},{}\n", u32::from(n < hit))).collect();
        format!("SF:/w/kit/{name}/src/a.rs\n{lines}end_of_record\n")
    };
    let lcov = [file("paddock-kit", 9, 1), file("paddock-desktop", 89, 11), file("sample", 1, 9)].concat();
    let ask = |names: &[&str]| {
        let names: Vec<String> = names.iter().map(|n| (*n).into()).collect();
        let (exit, lines) = gate(&lcov, "90", &names);
        let errors: Vec<String> = lines.into_iter().filter(|l| l.starts_with("::")).collect();
        (exit, errors)
    };
    assert_eq!(
        ask(&["paddock-kit"]),
        (Exit::Ok, vec![]),
        "exactly the floor, and the sample has none"
    );
    let (exit, errors) = ask(&["paddock-kit", "paddock-desktop"]);
    assert_eq!((exit, errors.len()), (Exit::Failure, 1), "{errors:?}");
    assert!(errors[0].contains("paddock-desktop: line coverage 89.00%"), "{errors:?}");
    let (exit, errors) = ask(&["paddock-kit", "paddock-kti"]);
    assert_eq!((exit, errors.len()), (Exit::Failure, 1), "{errors:?}");
    assert!(errors[0].contains("paddock-kti: not measured"), "{errors:?}");
}
