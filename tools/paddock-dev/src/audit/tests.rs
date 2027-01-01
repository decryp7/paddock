//! The audit's tests: a finding the change adds fails, one main has warns, a tool that did not look is not measured, and each
//! check shows it can see its signal (ER-33): the same fake tool with its advisory removed finds nothing.

use super::*;
use serde_json::Value;
use std::cell::Cell;
use std::sync::Mutex;

/// A `cargo deny --format json` run, trimmed from a real one (cargo-deny 0.20.2) for `time 0.1.43`.
fn deny_json(advisory: Option<&str>) -> String {
    let mut s = String::from(r#"{"fields":{"level":"WARN","message":"unable to find a config path"},"type":"log"}"#);
    s.push('\n');
    let errors = if let Some(id) = advisory {
        s.push_str(&format!(
            r#"{{"fields":{{"advisory":{{"id":"{id}","package":"time"}},"code":"vulnerability","graphs":[{{"Krate":{{"name":"time","version":"0.1.43"}},"parents":[{{"Krate":{{"name":"app","version":"0.1.0"}}}}]}}],"message":"Potential segfault in the time crate","severity":"error"}},"type":"diagnostic"}}"#
        ));
        s.push('\n');
        1
    } else {
        0
    };
    s.push_str(&format!(
        r#"{{"fields":{{"advisories":{{"errors":{errors},"helps":0,"notes":0,"warnings":0}}}},"type":"summary"}}"#
    ));
    s
}

/// An `npm audit --json` answer, trimmed from a real one (npm 11) for picomatch below `@angular-devkit/core` below `@angular/cli`.
fn npm_json(severity: &str) -> String {
    format!(
        r#"{{"auditReportVersion":2,"vulnerabilities":{{
        "picomatch":{{"name":"picomatch","severity":"{severity}","isDirect":false,"via":[{{"source":1,"name":"picomatch","dependency":"picomatch","title":"picomatch vulnerable to ReDoS","url":"https://github.com/advisories/GHSA-fc5q-39xc-vjpf","severity":"{severity}","range":"<=4.0.7"}}],"effects":["@angular-devkit/core"],"fixAvailable":false}},
        "@angular-devkit/core":{{"name":"@angular-devkit/core","severity":"{severity}","isDirect":false,"via":["picomatch"],"effects":["@angular/cli"]}},
        "@angular/cli":{{"name":"@angular/cli","severity":"{severity}","isDirect":true,"via":["@angular-devkit/core"],"effects":[]}}
        }},"metadata":{{}}}}"#
    )
}

fn finding(id: &str, package: &str) -> Finding {
    Finding {
        source: "cargo crates/Cargo.lock".into(),
        id: id.into(),
        package: package.into(),
        version: "1.0.0".into(),
        path: format!("app 0.1.0 > {package} 1.0.0"),
        title: "a title".into(),
        fix: Fix::NotInRange,
        entry: Entry::None,
    }
}

#[test]
fn cargo_deny_json_becomes_a_finding_with_its_dependency_path() {
    let m = parse_deny("cargo crates/Cargo.lock", &deny_json(Some("RUSTSEC-2020-0071")));
    let Measure::Found(f) = m else { panic!("measured") };
    assert_eq!(f.len(), 1);
    assert_eq!(
        (f[0].id.as_str(), f[0].package.as_str(), f[0].version.as_str()),
        ("RUSTSEC-2020-0071", "time", "0.1.43")
    );
    assert_eq!(f[0].path, "app 0.1.0 > time 0.1.43");
}

#[test]
fn positive_control_the_same_deny_output_without_the_advisory_finds_nothing() {
    assert_eq!(parse_deny("s", &deny_json(None)), Measure::Found(vec![]));
    assert_ne!(parse_deny("s", &deny_json(Some("RUSTSEC-2020-0071"))), Measure::Found(vec![]));
}

#[test]
fn cargo_deny_that_printed_no_summary_is_not_measured() {
    // What an offline run prints: an error log and no summary.
    let text = r#"{"fields":{"level":"ERROR","message":"failed to fetch the advisory database: network is unreachable"},"type":"log"}"#;
    let Measure::NotMeasured(why) = parse_deny("s", text) else {
        panic!("looked")
    };
    assert!(why.why.contains("network is unreachable"), "{why}");
    assert!(
        matches!(parse_deny("s", ""), Measure::NotMeasured(_)),
        "no output at all is not a pass"
    );
}

#[test]
fn cargo_deny_that_counts_errors_but_prints_none_is_not_measured() {
    let text = r#"{"fields":{"advisories":{"errors":2,"helps":0,"notes":0,"warnings":0}},"type":"summary"}"#;
    assert!(matches!(parse_deny("s", text), Measure::NotMeasured(_)));
}

/// Decision 268 (ER-33): a JSON line cargo deny printed that cannot be read may be an advisory; the run is not measured and names it.
#[test]
fn a_cargo_deny_line_that_cannot_be_read_is_not_measured_and_named() {
    let text = deny_json(Some("RUSTSEC-2020-0071")).replacen(r#""type":"diagnostic"}"#, r#""type":"diagnostic""#, 1);
    let Measure::NotMeasured(why) = parse_deny("s", &text) else {
        panic!("an unreadable advisory line was skipped")
    };
    assert!(why.why.contains("RUSTSEC-2020-0071"), "{why}");
}

/// What cargo-deny 0.20.2 printed for crates/ on 28 December 2026 with RUSTSEC-2026-0724 in `ignore` (roadmap 1847), trimmed; and for an entry that
/// matches nothing, with `unused-ignored-advisory = "deny"`.
const IGNORED: &str = r#"{"fields":{"code":"advisory-ignored","labels":[{"column":11,"line":12,"message":"advisory ignored here","span":"RUSTSEC-2026-0724"},{"column":41,"line":12,"message":"ignore reason","span":"until Tauri is removed"}],"message":"advisory ignored","severity":"note"},"type":"diagnostic"}"#;
const ZBUS: &str = r#"{"fields":{"advisory":{"id":"RUSTSEC-2026-0724","package":"zbus"},"code":"vulnerability","graphs":[{"Krate":{"name":"zbus","version":"5.19.0"},"parents":[{"Krate":{"name":"app","version":"0.1.0"}}]}],"message":"A message can cut a program off","severity":"note"},"type":"diagnostic"}"#;
const UNNEEDED: &str = r#"{"fields":{"code":"advisory-not-detected","labels":[{"column":11,"line":12,"message":"no crate matched advisory criteria","span":"RUSTSEC-2026-0724"},{"column":41,"line":12,"message":"ignore reason","span":"until Tauri is removed"}],"message":"advisory was not encountered","severity":"error"},"type":"diagnostic"}"#;

fn deny_lines(diagnostics: &[&str], errors: u32) -> Measure {
    let notes = diagnostics.iter().filter(|d| d.contains(r#""severity":"note""#)).count();
    deny_counted(diagnostics, errors, notes)
}

fn deny_counted(diagnostics: &[&str], errors: u32, notes: usize) -> Measure {
    let summary = format!(r#"{{"fields":{{"advisories":{{"errors":{errors},"helps":0,"notes":{notes},"warnings":0}}}},"type":"summary"}}"#);
    parse_deny("cargo crates/Cargo.lock", &format!("{}\n{summary}", diagnostics.join("\n")))
}

fn zbus_as(severity: &str, id: &str) -> String {
    ZBUS.replace(r#""severity":"note""#, &format!(r#""severity":"{severity}""#))
        .replace("RUSTSEC-2026-0724", id)
}

#[test]
fn a_finding_deny_toml_accepts_passes_and_is_named_with_its_reason() {
    let head = deny_lines(&[IGNORED, ZBUS], 0);
    let nightly = Verdict::nightly("cargo crates/Cargo.lock", &head);
    let landing = Verdict::compare("cargo crates/Cargo.lock", &head, &mut || panic!("nothing to compare"));
    for (v, mode) in [(nightly, Mode::Nightly), (landing, Mode::Compare)] {
        // As `judge_all` collects it, one lockfile after the other.
        let mut all = Verdict::default();
        all.merge(v);
        let v = all;
        assert!(v.clean(), "{v:?}");
        let text = lines(&v, mode, true);
        assert_eq!(text.len(), 1, "{text:?}");
        for part in [
            "::warning::RUSTSEC-2026-0724 hits zbus 5.19.0",
            "accepted",
            "crates/deny.toml",
            "until Tauri is removed",
        ] {
            assert!(text[0].contains(part), "{part} missing from {}", text[0]);
        }
        let r = super::report(&v, mode, true, 1);
        assert!(r.text.contains("1 allowed by an exception"), "{}", r.text);
        assert_eq!(r.data["allowed"][0]["id"], "RUSTSEC-2026-0724");
    }
}

#[test]
fn an_accepted_finding_hides_no_other_advisory_of_the_same_crate_or_another() {
    let same_crate = zbus_as("error", "RUSTSEC-2027-0001");
    let other_crate = same_crate.replace("zbus", "time");
    let v = Verdict::nightly("s", &deny_lines(&[IGNORED, ZBUS, &same_crate, &other_crate], 2));
    let new: Vec<_> = v.new.iter().map(|f| (f.id.as_str(), f.package.as_str())).collect();
    assert_eq!(new, [("RUSTSEC-2027-0001", "zbus"), ("RUSTSEC-2027-0001", "time")]);
    assert_eq!((v.accepted.len(), exit_of(&v, true)), (1, Exit::Findings.code()));
}

/// A change that takes the entry away and leaves the hole is red, although main's lockfile has the same hole: main accepted it, by the entry.
#[test]
fn an_accepted_finding_of_main_does_not_excuse_a_change_that_removes_the_entry() {
    let open = zbus_as("error", "RUSTSEC-2026-0724");
    let v = Verdict::compare("s", &deny_lines(&[&open], 1), &mut || deny_lines(&[IGNORED, ZBUS], 0));
    assert_eq!((v.new.len(), v.existing.len()), (1, 0));
}

#[test]
fn an_entry_that_is_no_longer_needed_is_a_finding_that_says_to_remove_it() {
    let v = Verdict::nightly("s", &deny_lines(&[UNNEEDED], 1));
    assert_eq!(exit_of(&v, true), Exit::Findings.code());
    let text = lines(&v, Mode::Nightly, true);
    assert_eq!(text.len(), 1, "{text:?}");
    for part in ["::error::", "RUSTSEC-2026-0724", "crates/deny.toml", "Next step: remove the entry"] {
        assert!(text[0].contains(part), "{part} missing from {}", text[0]);
    }
    assert!(!text[0].contains("add RUSTSEC"), "{}", text[0]);
    // The change that repairs the last use has to take the entry out too: main still needs it.
    let landing = Verdict::compare("s", &deny_lines(&[UNNEEDED], 1), &mut || deny_lines(&[IGNORED, ZBUS], 0));
    assert_eq!(landing.new.len(), 1);
}

#[test]
fn an_entry_whose_finding_was_not_printed_is_not_measured() {
    let nameless = IGNORED.replace(r#""span":"RUSTSEC-2026-0724""#, r#""span":null"#);
    let renamed = IGNORED.replace("advisory-ignored", "another-code");
    let other_note = zbus_as("note", "RUSTSEC-2027-0002");
    for said in [
        vec![IGNORED],
        vec![nameless.as_str(), ZBUS],
        // A later cargo-deny that calls the entry otherwise.
        vec![renamed.as_str(), ZBUS],
        // One note has an entry, the other has none.
        vec![IGNORED, ZBUS, other_note.as_str()],
    ] {
        assert!(matches!(deny_lines(&said, 0), Measure::NotMeasured(_)), "{said:?}");
    }
    // It counts notes and prints none, as at its default log level.
    assert!(matches!(deny_counted(&[], 0, 2), Measure::NotMeasured(_)));
    assert_eq!(deny_counted(&[], 0, 0), Measure::Found(vec![]));
    // Positive control: with every entry and its finding printed, the same reader measures.
    let second = IGNORED
        .replace("RUSTSEC-2026-0724", "RUSTSEC-2027-0002")
        .replace("until Tauri", "another reason");
    let Measure::Found(both) = deny_lines(&[IGNORED, &second, ZBUS, &other_note], 0) else {
        panic!("measured")
    };
    let reasons: Vec<_> = both.iter().map(|f| (f.id.as_str(), &f.entry)).collect();
    assert_eq!(
        reasons,
        [
            ("RUSTSEC-2026-0724", &Entry::Accepts("until Tauri is removed".into())),
            ("RUSTSEC-2027-0002", &Entry::Accepts("another reason is removed".into())),
        ]
    );
}

/// cargo-deny prints an accepted finding only at the log level `info`.
#[test]
fn the_audit_asks_cargo_deny_for_what_it_accepts() {
    struct Argv(Mutex<Vec<String>>);
    impl Runner for Argv {
        fn run(&self, _: &Path, argv: &[String], _: &[(String, String)]) -> Ran {
            *self.0.lock().unwrap() = argv.to_vec();
            deny_ran(None)
        }
    }
    let r = Argv(Mutex::new(vec![]));
    audit_target(&r, &head(), &cargo_target("crates"), &npm(), &advisories());
    let argv = r.0.lock().unwrap().join(" ");
    assert!(argv.contains("--log-level info") && argv.ends_with("check advisories"), "{argv}");
}

#[test]
fn a_warning_severity_advisory_is_not_a_finding() {
    let text = deny_json(Some("RUSTSEC-2020-0071"))
        .replace(r#""severity":"error""#, r#""severity":"warning""#)
        .replace(r#""errors":1"#, r#""errors":0"#);
    assert_eq!(parse_deny("s", &text), Measure::Found(vec![]));
}

#[test]
fn npm_audit_json_becomes_a_finding_with_the_path_from_the_direct_dependency() {
    let Measure::Found(f) = parse_npm("npm package-lock.json", &npm_json("high"), "high") else {
        panic!("measured")
    };
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].id, "GHSA-fc5q-39xc-vjpf");
    assert_eq!(f[0].package, "picomatch");
    assert_eq!(f[0].path, "@angular/cli > @angular-devkit/core > picomatch");
}

#[test]
fn npm_findings_below_the_level_do_not_count() {
    assert_eq!(parse_npm("n", &npm_json("moderate"), "high"), Measure::Found(vec![]));
    assert!(matches!(parse_npm("n", &npm_json("moderate"), "moderate"), Measure::Found(f) if f.len() == 1));
}

#[test]
fn npm_that_answered_with_an_error_or_no_json_is_not_measured() {
    let offline = r#"{"error":{"code":"ENOTFOUND","summary":"request to https://registry.npmjs.org failed"}}"#;
    let Measure::NotMeasured(why) = parse_npm("n", offline, "high") else {
        panic!("looked")
    };
    assert!(why.why.contains("registry.npmjs.org"), "{why}");
    assert!(matches!(parse_npm("n", "npm error network", "high"), Measure::NotMeasured(_)));
    assert!(matches!(parse_npm("n", "{}", "high"), Measure::NotMeasured(_)));
}

fn npm() -> Npm {
    Npm {
        level: "high".into(),
        omit_dev: true,
    }
}

fn found(v: Vec<Finding>) -> Measure {
    Measure::Found(v)
}

#[test]
fn an_advisory_the_change_introduces_is_new() {
    let head = found(vec![finding("RUSTSEC-2026-0001", "left")]);
    let v = Verdict::compare("cargo crates/Cargo.lock", &head, &mut || found(vec![]));
    assert_eq!(v.new.len(), 1);
    assert!(v.existing.is_empty() && !v.clean());
}

#[test]
fn an_advisory_main_has_too_is_a_warning_naming_main() {
    let head = found(vec![finding("RUSTSEC-2026-0543", "chrono")]);
    let v = Verdict::compare("cargo crates/Cargo.lock", &head, &mut || {
        found(vec![finding("RUSTSEC-2026-0543", "chrono")])
    });
    assert!(v.new.is_empty() && v.clean());
    let text = lines(&v, Mode::Compare, true);
    assert_eq!(text.len(), 1);
    assert!(
        text[0].starts_with("::warning::") && text[0].contains("RUSTSEC-2026-0543") && text[0].contains("already present on main"),
        "{}",
        text[0]
    );
}

#[test]
fn a_cargo_update_to_another_vulnerable_version_is_new_but_an_npm_range_is_not_a_version() {
    // The lettre case (decision 569): main has the advisory on 0.11.22; the change moves to 0.11.23, which has it too.
    let mut on_base = finding("RUSTSEC-2026-0665", "lettre");
    on_base.version = "0.11.22".into();
    let mut head_f = finding("RUSTSEC-2026-0665", "lettre");
    head_f.version = "0.11.23".into();
    let v = Verdict::compare("cargo crates/Cargo.lock", &found(vec![head_f.clone()]), &mut || {
        found(vec![on_base.clone()])
    });
    assert_eq!(v.new.len(), 1, "another version of a cargo dependency is red at once");
    // Positive control: the same version on both sides is main's own, a warning.
    let v = Verdict::compare("cargo crates/Cargo.lock", &found(vec![on_base.clone()]), &mut || {
        found(vec![on_base.clone()])
    });
    assert!(v.new.is_empty() && v.existing.len() == 1);
    // An npm finding's version is the affected range: another range text is still the same decision.
    let (mut n_base, mut n_head) = (finding("GHSA-x", "left-pad"), finding("GHSA-x", "left-pad"));
    n_base.source = "npm package-lock.json".into();
    n_head.source = "npm package-lock.json".into();
    n_base.version = "<1.0.0".into();
    n_head.version = "<1.0.1".into();
    let v = Verdict::compare("npm package-lock.json", &found(vec![n_head]), &mut || found(vec![n_base.clone()]));
    assert!(v.new.is_empty() && v.existing.len() == 1);
}

#[test]
fn the_same_advisory_on_another_dependency_is_new() {
    let on_base = finding("RUSTSEC-2026-0543", "chrono");
    let head = found(vec![
        finding("RUSTSEC-2026-0543", "chrono"),
        finding("RUSTSEC-2026-0543", "chrono-tz"),
    ]);
    let v = Verdict::compare("s", &head, &mut || found(vec![on_base.clone()]));
    assert_eq!(v.existing.iter().map(|f| f.package.as_str()).collect::<Vec<_>>(), ["chrono"]);
    assert_eq!(v.new.iter().map(|f| f.package.as_str()).collect::<Vec<_>>(), ["chrono-tz"]);
}

#[test]
fn a_lockfile_in_another_workspace_does_not_borrow_main_s_decision() {
    let mut other = finding("RUSTSEC-2026-0543", "chrono");
    other.source = "cargo apps/dyno/Cargo.lock".into();
    let head = found(vec![finding("RUSTSEC-2026-0543", "chrono")]);
    let v = Verdict::compare("cargo crates/Cargo.lock", &head, &mut || found(vec![other.clone()]));
    assert_eq!(v.new.len(), 1);
}

#[test]
fn a_clean_change_never_audits_the_merge_base() {
    let v = Verdict::compare("s", &found(vec![]), &mut || {
        panic!("the merge base is audited only when the change has findings")
    });
    assert!(v.clean() && v.existing.is_empty());
}

#[test]
fn a_tool_that_did_not_look_is_not_measured_on_the_change_or_on_the_base() {
    let v = Verdict::compare("s", &Measure::NotMeasured("offline".into()), &mut || {
        panic!("no base without a head")
    });
    assert!(!v.clean());
    let head = found(vec![finding("RUSTSEC-2026-0543", "chrono")]);
    let v = Verdict::compare("s", &head, &mut || Measure::NotMeasured("no history".into()));
    assert!(v.new.is_empty() && v.existing.is_empty(), "no guess about the finding");
    assert_eq!(v.not_measured.len(), 1);
    assert!(v.not_measured[0].1.why.contains("no history") && v.not_measured[0].1.why.contains("cannot be compared"));
}

#[test]
fn nightly_makes_every_finding_new_and_names_the_advisory_path_and_decision() {
    let v = Verdict::nightly("cargo crates/Cargo.lock", &found(vec![finding("RUSTSEC-2026-0543", "chrono")]));
    let text = lines(&v, Mode::Nightly, true);
    assert_eq!(text.len(), 1);
    for part in [
        "::error::",
        "RUSTSEC-2026-0543",
        "app 0.1.0 > chrono 1.0.0",
        "reason and no date",
        "crates/deny.toml",
        "cargo update -p chrono",
    ] {
        assert!(text[0].contains(part), "{part} missing from {}", text[0]);
    }
    let npm = Finding {
        source: "npm package-lock.json".into(),
        ..finding("GHSA-fc5q-39xc-vjpf", "picomatch")
    };
    let t = lines(&Verdict::nightly("n", &found(vec![npm])), Mode::Nightly, true);
    assert!(
        t[0].contains("scripts/npm-audit-allow.json") && t[0].contains("no date"),
        "{}",
        t[0]
    );
}

#[test]
fn report_only_turns_every_error_into_a_warning_that_says_it_would_fail() {
    let mut v = Verdict::nightly("s", &found(vec![finding("RUSTSEC-2026-0543", "chrono")]));
    v.merge(Verdict::nightly("t", &Measure::NotMeasured("offline".into())));
    let text = lines(&v, Mode::Nightly, false);
    assert_eq!(text.len(), 2);
    assert!(
        text.iter().all(|l| l.starts_with("::warning::report-only, would fail: ")),
        "{text:?}"
    );
    assert!(lines(&v, Mode::Nightly, true).iter().all(|l| l.starts_with("::error::")));
}

fn exit_of(v: &Verdict, enforce: bool) -> i32 {
    super::report(v, Mode::Compare, enforce, 1).exit.code()
}

#[test]
fn exit_codes_new_findings_fail_not_measured_is_its_own_code_and_report_only_passes() {
    let new = Verdict::nightly("s", &found(vec![finding("A", "x")]));
    let missing = Verdict::nightly("s", &Measure::NotMeasured("offline".into()));
    let existing = Verdict {
        existing: vec![finding("A", "x")],
        ..Verdict::default()
    };
    assert_eq!(exit_of(&new, true), Exit::Findings.code());
    assert_eq!(exit_of(&missing, true), Exit::NotMeasured.code());
    assert_eq!(exit_of(&existing, true), Exit::Ok.code());
    assert_eq!(exit_of(&Verdict::default(), true), Exit::Ok.code());
    assert_eq!(exit_of(&new, false), Exit::Ok.code(), "report-only");
    assert_eq!(exit_of(&missing, false), Exit::Ok.code(), "report-only");
}

/// The checkout, as the fakes name it.
fn head() -> std::path::PathBuf {
    paddock_testkit::path::abs(["head"])
}

/// An advisory list that nobody reads: the runners here answer from a table.
fn advisories() -> Result<Advisories, Unmeasured> {
    let folder = tempfile::tempdir().unwrap();
    Ok(Advisories {
        env: vec![],
        list: list::List {
            copy: folder.path().join("1.git"),
            address: list::SOURCE.into(),
            entries: 1,
            newest: jiff::Timestamp::UNIX_EPOCH,
            tries: 1,
            _folder: folder,
        },
    })
}

/// A run that ends before its audit asks for no list.
fn no_fetch() -> Result<Advisories, Unmeasured> {
    panic!("the advisory list was asked for")
}

/// The three error answers of npm 11.19.1, tried by hand on 28 December 2026: no connection, an answer of a busy server, no lockfile.
/// The 403 and the answer without JSON are made up.
#[test]
fn an_npm_registry_that_was_not_reached_is_told_from_an_error_of_our_own() {
    let empty = r#""error": {"summary": "", "detail": ""}"#;
    let refused = r#""message": "request to http://127.0.0.1:9/x failed, reason: connect ECONNREFUSED 127.0.0.1:9""#;
    for (answer, not_reached, says) in [
        (format!("{{{refused}, {empty}}}"), true, "connect ECONNREFUSED"),
        (
            format!(r#"{{"message": "503 Service Unavailable - POST http://x", "statusCode": 503, {empty}}}"#),
            true,
            "503 Service Unavailable",
        ),
        (
            format!(r#"{{"message": "403 Forbidden - POST http://x", "statusCode": 403, {empty}}}"#),
            false,
            "403 Forbidden",
        ),
        (
            r#"{"error": {"code": "ENOLOCK", "summary": "This command requires an existing lockfile.", "detail": "Try"}}"#.into(),
            false,
            "requires an existing lockfile",
        ),
        ("npm error network".into(), false, "no JSON"),
    ] {
        let Measure::NotMeasured(why) = parse_npm("n", &answer, "high") else {
            panic!("{answer}")
        };
        assert_eq!(why.not_reached, not_reached, "{answer}");
        assert!(why.why.contains(says), "{why}");
    }
}

/// The line that lets a landing repeat the job stands there only when a server that was not reached is all that went wrong.
#[test]
fn the_audit_says_not_reached_only_when_nothing_else_is_wrong() {
    let away = || Verdict::nightly("cargo a", &Measure::NotMeasured(Unmeasured::not_reached("no answer")));
    let and = |other: Verdict| {
        let mut v = away();
        v.merge(other);
        v
    };
    let says = |v: &Verdict, enforce| lines(v, Mode::Compare, enforce).iter().any(|l| l.contains(NOT_REACHED));
    assert!(says(&away(), true));
    assert!(says(&and(away()), true));
    assert!(
        !says(&away(), false),
        "report-only: the job is green, so there is nothing to repeat"
    );
    assert!(!says(&Verdict::default(), true));
    let found = Verdict::nightly("s", &Measure::Found(vec![npm_finding()]));
    assert!(!says(&and(found), true), "a finding stays red");
    assert!(!says(&and(Verdict::nightly("s", &Measure::NotMeasured("too old".into()))), true));
    // Through the merge base, too.
    let base = Verdict::compare("s", &Measure::Found(vec![npm_finding()]), &mut || {
        Measure::NotMeasured(Unmeasured::not_reached("no answer"))
    });
    assert!(says(&base, true));
}

/// What the registry's server answers is text from outside. With a line break in it, it could begin a line that looks like one of ours.
#[test]
fn text_from_outside_never_begins_a_line_of_its_own() {
    let forged = format!("::error::{NOT_REACHED}, and found nothing else.");
    let answer = json!({"message": format!("403 Forbidden\r\n{forged}"), "statusCode": 403, "error": {"summary": "", "detail": ""}});
    let mut v = Verdict::nightly("npm package-lock.json", &parse_npm("n", &answer.to_string(), "high"));
    let mut finding = npm_finding();
    finding.title = format!("title\n{forged}");
    v.merge(Verdict::nightly("n", &Measure::Found(vec![finding])));
    let out = lines(&v, Mode::Compare, true);
    assert_eq!(out.len(), 2, "{out:?}");
    for l in out {
        assert!(
            l.contains(&forged) && !l.starts_with(&forged) && !l.contains(char::is_control),
            "{l:?}"
        );
    }
}

/// A runner answering from a table, matching on the folder it runs in.
struct Fake {
    answers: Vec<(&'static str, Ran)>,
    ran_in: Mutex<Vec<String>>,
}

impl Runner for Fake {
    fn run(&self, dir: &Path, argv: &[String], _: &[(String, String)]) -> Ran {
        self.ran_in.lock().unwrap().push(format!("{} @ {}", argv[0], dir.display()));
        let d = dir.display().to_string();
        self.answers
            .iter()
            .find(|(k, _)| d.contains(k))
            .map(|(_, r)| r.clone())
            .unwrap_or(Ran {
                code: None,
                stdout: String::new(),
                stderr: "not found".into(),
            })
    }
}

struct FakeBase {
    prepared: Cell<u32>,
    released: Cell<u32>,
    result: Result<PathBuf, String>,
}

impl Base for FakeBase {
    fn prepare(&self) -> Result<PathBuf, String> {
        self.prepared.set(self.prepared.get() + 1);
        self.result.clone()
    }
    fn release(&self) {
        self.released.set(self.released.get() + 1);
    }
}

fn deny_ran(advisory: Option<&str>) -> Ran {
    Ran {
        code: Some(i32::from(advisory.is_some())),
        stdout: String::new(),
        stderr: deny_json(advisory),
    }
}

fn cargo_target(dir: &str) -> Target {
    Target {
        kind: Kind::Cargo,
        dir: dir.into(),
        file: format!("{dir}/Cargo.lock"),
    }
}

/// A merge base folder holding the lockfiles the base has (the extraction's shape), under a folder the test removes.
fn base_with(files: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for f in files {
        let p = dir.path().join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "").unwrap();
    }
    dir
}

#[test]
fn judge_all_audits_the_tree_and_then_the_merge_base_once_and_cleans_up() {
    let dir = base_with(&["crates/Cargo.lock", "apps/dyno/Cargo.lock"]);
    let key: &'static str = Box::leak(dir.path().display().to_string().into_boxed_str());
    let runner = Fake {
        answers: vec![
            ("head", deny_ran(Some("RUSTSEC-2026-0543"))),
            (key, deny_ran(Some("RUSTSEC-2026-0543"))),
        ],
        ran_in: Mutex::new(vec![]),
    };
    let base = FakeBase {
        prepared: Cell::new(0),
        released: Cell::new(0),
        result: Ok(dir.path().to_path_buf()),
    };
    let targets = [cargo_target("crates"), cargo_target("apps/dyno")];
    let v = judge_all(&runner, &head(), &targets, &npm(), &advisories(), Some(&base));
    assert_eq!(v.existing.len(), 2, "both workspaces have it on main too");
    assert!(v.clean());
    assert_eq!((base.prepared.get(), base.released.get()), (1, 1), "extracted once, removed once");
}

/// The merge base cannot be looked at (a name with a zero byte, for root too): its findings are not known, so none is called new.
#[test]
fn a_merge_base_that_cannot_be_looked_at_is_not_measured() {
    let runner = Fake {
        answers: vec![("head", deny_ran(Some("RUSTSEC-2026-0543")))],
        ran_in: Mutex::new(vec![]),
    };
    let base = FakeBase {
        prepared: Cell::new(0),
        released: Cell::new(0),
        result: Ok("a\0b".into()),
    };
    let v = judge_all(
        &runner,
        Path::new("head"),
        &[cargo_target("crates")],
        &npm(),
        &advisories(),
        Some(&base),
    );
    assert!(v.new.is_empty(), "{:?}", v.new);
    assert!(
        format!("{:?}", v.not_measured).contains("whether the merge base has"),
        "{:?}",
        v.not_measured
    );
}

#[test]
fn a_lockfile_the_change_adds_has_no_base_so_its_findings_are_new_not_unmeasured() {
    // The base folder holds crates/ only: apps/dyno/Cargo.lock is added by this change.
    let dir = base_with(&["crates/Cargo.lock"]);
    let key: &'static str = Box::leak(dir.path().display().to_string().into_boxed_str());
    let runner = Fake {
        answers: vec![
            ("head", deny_ran(Some("RUSTSEC-2026-0543"))),
            (key, deny_ran(Some("RUSTSEC-2026-0543"))),
        ],
        ran_in: Mutex::new(vec![]),
    };
    let base = FakeBase {
        prepared: Cell::new(0),
        released: Cell::new(0),
        result: Ok(dir.path().to_path_buf()),
    };
    let targets = [cargo_target("crates"), cargo_target("apps/dyno")];
    let v = judge_all(&runner, &head(), &targets, &npm(), &advisories(), Some(&base));
    assert!(v.not_measured.is_empty(), "{:?}", v.not_measured);
    assert_eq!(
        (v.new.len(), v.existing.len()),
        (1, 1),
        "the added lockfile's finding is new; the old one is main's"
    );
    assert!(v.new[0].source.contains("apps/dyno"));
    assert_eq!(
        runner.ran_in.lock().unwrap().iter().filter(|r| r.contains(key)).count(),
        1,
        "the base's missing workspace is not audited"
    );
}

#[test]
fn judge_all_does_not_extract_the_merge_base_when_nothing_is_found() {
    let runner = Fake {
        answers: vec![("head", deny_ran(None))],
        ran_in: Mutex::new(vec![]),
    };
    let base = FakeBase {
        prepared: Cell::new(0),
        released: Cell::new(0),
        result: Err("unused".into()),
    };
    let v = judge_all(&runner, &head(), &[cargo_target("crates")], &npm(), &advisories(), Some(&base));
    assert!(v.clean());
    assert_eq!((base.prepared.get(), base.released.get()), (0, 0));
}

#[test]
fn judge_all_without_a_merge_base_is_not_measured_and_a_missing_tool_is_not_a_pass() {
    let runner = Fake {
        answers: vec![("head", deny_ran(Some("RUSTSEC-2026-0543")))],
        ran_in: Mutex::new(vec![]),
    };
    let base = FakeBase {
        prepared: Cell::new(0),
        released: Cell::new(0),
        result: Err("origin/main is not fetched".into()),
    };
    let v = judge_all(&runner, &head(), &[cargo_target("crates")], &npm(), &advisories(), Some(&base));
    assert!(!v.clean() && v.not_measured[0].1.why.contains("origin/main is not fetched"));
    // cargo-deny not installed: the runner could not start it.
    let none = Fake {
        answers: vec![],
        ran_in: Mutex::new(vec![]),
    };
    let v = judge_all(&none, &head(), &[cargo_target("crates")], &npm(), &advisories(), None);
    assert!(!v.clean() && v.new.is_empty());
}

#[test]
fn judge_all_in_a_nightly_run_fails_on_a_new_advisory_and_passes_without_it() {
    let with = Fake {
        answers: vec![("head", deny_ran(Some("RUSTSEC-2026-0543")))],
        ran_in: Mutex::new(vec![]),
    };
    let without = Fake {
        answers: vec![("head", deny_ran(None))],
        ran_in: Mutex::new(vec![]),
    };
    let t = [cargo_target("crates")];
    assert_eq!(judge_all(&with, &head(), &t, &npm(), &advisories(), None).new.len(), 1);
    assert!(judge_all(&without, &head(), &t, &npm(), &advisories(), None).clean());
}

#[test]
fn the_plan_audits_a_lockfile_only_with_its_manifest_and_deny_toml_and_skips_golden_test_data() {
    let tracked: Vec<String> = [
        "crates/Cargo.lock",
        "crates/Cargo.toml",
        "crates/deny.toml",
        "apps/pacenotes/deny.toml",
        "apps/pacenotes/Cargo.toml",
        "crates/paddock-ipc/fuzz/Cargo.lock",
        "crates/paddock-ipc/fuzz/Cargo.toml",
        "package-lock.json",
        "package.json",
        "tools/paddock-dev/tests/golden/fixture/Cargo.lock",
        "tools/paddock-dev/tests/golden/fixture/Cargo.toml",
        "tools/paddock-dev/tests/golden/fixture/deny.toml",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();
    let sources: Vec<String> = plan(&tracked).iter().map(Target::source).collect();
    assert_eq!(sources, ["cargo crates/Cargo.lock", "npm package-lock.json"]);
}

#[test]
fn npm_audit_leaves_dev_dependencies_out_by_default_and_audits_them_when_asked() {
    struct Args(Mutex<Vec<String>>);
    impl Runner for Args {
        fn run(&self, _: &Path, argv: &[String], _: &[(String, String)]) -> Ran {
            *self.0.lock().unwrap() = argv.to_vec();
            Ran {
                code: Some(0),
                stdout: npm_json("moderate"),
                stderr: String::new(),
            }
        }
    }
    let t = Target {
        kind: Kind::Npm,
        dir: "".into(),
        file: "package-lock.json".into(),
    };
    let r = Args(Mutex::new(vec![]));
    audit_target(&r, &head(), &t, &npm(), &advisories());
    assert!(r.0.lock().unwrap().contains(&"--omit=dev".to_string()));
    audit_target(
        &r,
        &head(),
        &t,
        &Npm {
            level: "high".into(),
            omit_dev: false,
        },
        &advisories(),
    );
    assert!(!r.0.lock().unwrap().contains(&"--omit=dev".to_string()));
}

fn npm_finding() -> Finding {
    Finding {
        source: "npm package-lock.json".into(),
        ..finding("GHSA-fc5q-39xc-vjpf", "picomatch")
    }
}

fn exception() -> Exception {
    Exception {
        id: "GHSA-fc5q-39xc-vjpf".into(),
        reason: "build-time glob".into(),
        approved_by: "user".into(),
        approved: "2026-11-18".into(),
    }
}

fn fixable(mut f: Finding, fix: Fix) -> Finding {
    f.fix = fix;
    f
}

#[test]
fn an_approved_exception_warns_while_no_fix_exists_and_does_not_fail() {
    let mut v = Verdict::nightly("npm package-lock.json", &found(vec![npm_finding()]));
    v.apply_exceptions(&[exception()]);
    assert!(v.clean() && v.new.is_empty() && v.allowed.len() == 1);
    let text = lines(&v, Mode::Nightly, true);
    assert_eq!(text.len(), 1);
    assert!(
        text[0].starts_with("::warning::") && text[0].contains("while no fix is available") && text[0].contains("approved by user"),
        "{}",
        text[0]
    );
}

/// User decision 526, positive control: the exception has no date; it ends the moment npm shows a fix inside the allowed range, however
/// old it is, and hiding that signal (a major bump only) turns it back to allowed.
#[test]
fn an_exception_ends_when_a_fix_is_available_in_range_and_not_otherwise() {
    let mut v = Verdict::nightly("npm package-lock.json", &found(vec![fixable(npm_finding(), Fix::InRange)]));
    v.apply_exceptions(&[exception()]);
    assert!(!v.clean() && v.allowed.is_empty() && v.new.len() == 1 && v.ended.len() == 1);
    let text = lines(&v, Mode::Nightly, true);
    assert!(
        text.iter()
            .any(|l| l.starts_with("::error::") && l.contains("has ended") && l.contains("inside the allowed range")),
        "{text:?}"
    );
    // The signal hidden: the fix needs a major bump (outside the range), so the exception stands.
    let mut hidden = Verdict::nightly("npm package-lock.json", &found(vec![fixable(npm_finding(), Fix::NotInRange)]));
    hidden.apply_exceptions(&[exception()]);
    assert!(hidden.clean() && hidden.ended.is_empty());
}

/// An unreadable `fixAvailable` is not measured, never a pass (ER-33).
#[test]
fn an_unreadable_fix_condition_is_not_measured_and_never_a_pass() {
    let mut v = Verdict::nightly("npm package-lock.json", &found(vec![fixable(npm_finding(), Fix::Unknown)]));
    v.apply_exceptions(&[exception()]);
    assert!(!v.clean() && v.allowed.is_empty() && v.not_measured.len() == 1, "{v:?}");
    assert!(v.not_measured[0].1.why.contains("fixAvailable"));
}

#[test]
fn an_ended_exception_for_a_finding_main_has_too_is_an_error_and_fails_an_enforced_run() {
    let f = || found(vec![fixable(npm_finding(), Fix::InRange)]);
    let mut v = Verdict::compare("n", &f(), &mut || f());
    v.apply_exceptions(&[exception()]);
    assert!(v.new.is_empty() && v.existing.len() == 1 && v.ended.len() == 1);
    let text = lines(&v, Mode::Compare, true);
    assert!(
        text.iter().any(|l| l.starts_with("::error::") && l.contains("has ended")),
        "{text:?}"
    );
    assert!(!v.clean());
    assert_eq!(exit_of(&v, true), Exit::Findings.code());
    assert_eq!(exit_of(&v, false), Exit::Ok.code(), "report-only");
    assert!(
        lines(&v, Mode::Compare, false)
            .iter()
            .any(|l| l.starts_with("::warning::report-only, would fail: the exception"))
    );
}

/// The nightly's second condition: an exception no lockfile uses any more has ended (the advisory no longer applies); hiding the
/// signal (a lockfile that still reports it) keeps it; an unmeasured lockfile claims nothing.
#[test]
fn an_exception_no_lockfile_uses_any_more_ends_in_the_nightly_only_when_everything_was_measured() {
    let mut gone = Verdict::nightly("npm package-lock.json", &found(vec![]));
    gone.apply_exceptions(&[exception()]);
    gone.end_unused(&[exception()]);
    assert!(!gone.clean() && gone.ended.len() == 1 && gone.ended[0].1.contains("no longer applies"));
    let mut used = Verdict::nightly("npm package-lock.json", &found(vec![npm_finding()]));
    used.apply_exceptions(&[exception()]);
    used.end_unused(&[exception()]);
    assert!(used.clean(), "the advisory is still reported: {used:?}");
    let mut blind = Verdict::nightly("npm package-lock.json", &Measure::NotMeasured("offline".into()));
    blind.apply_exceptions(&[exception()]);
    blind.end_unused(&[exception()]);
    assert!(
        blind.ended.is_empty() && !blind.not_measured.is_empty(),
        "not measured claims nothing, and never passes"
    );
}

#[test]
fn an_exception_covers_only_its_advisory_and_only_npm_findings() {
    let mut other = npm_finding();
    other.id = "GHSA-aaaa-bbbb-cccc".into();
    let cargo = Finding {
        id: "GHSA-fc5q-39xc-vjpf".into(),
        ..finding("x", "y")
    };
    let mut v = Verdict::nightly("s", &found(vec![other, cargo]));
    v.apply_exceptions(&[exception()]);
    assert_eq!(v.new.len(), 2);
    assert!(v.allowed.is_empty());
}

#[test]
fn an_exception_also_covers_a_finding_main_has() {
    let mut v = Verdict::compare("n", &found(vec![npm_finding()]), &mut || found(vec![npm_finding()]));
    v.apply_exceptions(&[exception()]);
    assert!(v.existing.is_empty() && v.allowed.len() == 1);
}

/// The cases the readers answer (scripts/npm-audit-fixtures.json, the report and list cases recorded from the script `dev audit npm` replaced).
fn fixtures() -> Value {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/npm-audit-fixtures.json");
    serde_json::from_str(&std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{} cannot be read: {e}", file.display()))).unwrap()
}

fn text_of(case: &Value) -> String {
    match case.get("raw").and_then(Value::as_str) {
        Some(raw) => raw.to_string(),
        None => case.get("report").or_else(|| case.get("doc")).unwrap().to_string(),
    }
}

fn cases(kind: &str) -> Vec<Value> {
    let all = fixtures();
    let list = all.get(kind).and_then(Value::as_array).cloned().unwrap();
    assert!(
        !list.is_empty(),
        "the shared {kind} fixtures are not empty: a loop over none proves nothing"
    );
    list
}

#[test]
fn every_shared_report_fixture_is_is_read_as_recorded() {
    for c in cases("reports") {
        let name = c["name"].as_str().unwrap();
        let m = parse_npm("n", &text_of(&c), "high");
        match (c.get("notMeasured").and_then(Value::as_str), m) {
            (Some(why), Measure::NotMeasured(got)) => assert!(got.why.contains(why), "{name}: wanted {why:?}, got {got:?}"),
            (Some(why), Measure::Found(f)) => panic!("{name}: wanted not measured ({why}), found {f:?}"),
            (None, Measure::Found(f)) => {
                let want: Vec<String> = c["ids"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_str().unwrap().to_string())
                    .collect();
                assert_eq!(f.iter().map(|x| x.id.clone()).collect::<Vec<_>>(), want, "{name}");
            }
            (None, Measure::NotMeasured(got)) => panic!("{name}: should have been measured: {got}"),
        }
    }
}

#[test]
fn every_shared_allow_fixture_is_is_read_as_recorded() {
    for c in cases("allow") {
        let name = c["name"].as_str().unwrap();
        let got = parse_allow(&text_of(&c));
        match (c.get("error").and_then(Value::as_str), got) {
            (Some(why), Err(e)) => assert!(e.contains(why), "{name}: wanted {why:?}, got {e:?}"),
            (Some(why), Ok(v)) => panic!("{name}: wanted a refusal ({why}), accepted {} entries", v.len()),
            (None, Ok(v)) => {
                let want: Vec<String> = c["ids"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_str().unwrap().to_string())
                    .collect();
                assert_eq!(v.into_iter().map(|e| e.id).collect::<Vec<_>>(), want, "{name}");
            }
            (None, Err(e)) => panic!("{name}: should have been accepted: {e}"),
        }
    }
}

/// User decision 526: the allow list refuses a `reviewBy`, so a date cannot creep back; the entry without one is accepted.
#[test]
fn an_allow_entry_has_no_date_and_one_with_a_review_by_is_refused() {
    let entry = |extra: &str| {
        format!(r#"{{"allow":[{{"id":"GHSA-fc5q-39xc-vjpf","reason":"r","approvedBy":"user","approved":"2026-11-18"{extra}}}]}}"#)
    };
    assert_eq!(parse_allow(&entry("")).unwrap().len(), 1);
    let e = parse_allow(&entry(r#","reviewBy":"2027-01-01""#)).unwrap_err();
    assert!(e.contains("reviewBy") && e.contains("decision 526"), "{e}");
}

#[test]
fn the_families_real_list_is_read_by_the_accessor_whatever_it_holds() {
    // No entry is required (removing the last exception is the aim): the list on disk is a list the accessor accepts.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text = std::fs::read_to_string(root.join(ALLOW_FILE)).unwrap();
    let ids: Vec<String> = parse_allow(&text).unwrap().into_iter().map(|e| e.id).collect();
    assert_eq!(allow::load(&root).unwrap().into_iter().map(|e| e.id).collect::<Vec<_>>(), ids);
}

#[test]
fn report_only_a_run_that_cannot_start_is_a_warning_and_exit_0_and_enforced_it_is_an_error() {
    let e = || CliError::failure("No lockfile with an audit found under /x.").with_hint("Run it in the repository root.");
    let r = super::cannot_start(e(), false).unwrap();
    assert_eq!(r.exit.code(), Exit::Ok.code());
    assert!(
        r.text
            .starts_with("::warning::report-only, would fail: audit did not run: No lockfile"),
        "{}",
        r.text
    );
    assert!(r.text.contains("Next step: Run it in the repository root."), "{}", r.text);
    assert!(super::cannot_start(e(), true).is_err(), "enforced it stays an error");
}

#[test]
fn report_only_a_broken_allow_file_and_an_unlistable_repository_do_not_turn_the_job_red() {
    // A broken list, read through the real loader.
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("scripts")).unwrap();
    std::fs::write(dir.path().join(ALLOW_FILE), r#"{"allow":[{"id":"nope"}]}"#).unwrap();
    let broken = allow::load(dir.path()).unwrap_err();
    assert!(broken.contains("is broken"), "{broken}");
    let r = super::cannot_start(CliError::failure(broken), false).unwrap();
    assert_eq!(r.exit.code(), Exit::Ok.code());
    // A root where `git ls-files` fails, through the real `run`: report-only warns, enforced fails.
    let none = Fake {
        answers: vec![],
        ran_in: Mutex::new(vec![]),
    };
    let gone = dir.path().join("no-such-folder");
    let r = run(&none, &gone, &npm(), false, &no_fetch, None, None).unwrap();
    assert_eq!(r.exit.code(), Exit::Ok.code());
    assert!(
        r.text.starts_with("::warning::report-only, would fail: audit did not run"),
        "{}",
        r.text
    );
    assert!(run(&none, &gone, &npm(), true, &no_fetch, None, None).is_err());
}

#[test]
fn the_json_report_lists_the_allowed_and_the_ended() {
    let mut v = Verdict::nightly("npm package-lock.json", &found(vec![npm_finding()]));
    v.apply_exceptions(&[exception()]);
    let data = super::report(&v, Mode::Nightly, true, 1).data;
    assert_eq!(data["allowed"][0]["id"], "GHSA-fc5q-39xc-vjpf");
    assert_eq!(data["ended"], json!([]));
    let mut late = Verdict::nightly("npm package-lock.json", &found(vec![fixable(npm_finding(), Fix::InRange)]));
    late.apply_exceptions(&[exception()]);
    let data = super::report(&late, Mode::Nightly, true, 1).data;
    assert_eq!(data["ended"][0]["id"], "GHSA-fc5q-39xc-vjpf");
    assert_eq!(data["allowed"], json!([]));
}

#[test]
fn an_npm_severity_npm_does_not_define_is_not_measured_and_a_missing_one_too() {
    let unknown = npm_json("catastrophic");
    assert!(matches!(parse_npm("n", &unknown, "high"), Measure::NotMeasured(w) if w.why.contains("severity")));
    let none = npm_json("high")
        .replace(r#""severity":"high","isDirect":false"#, r#""isDirect":false"#)
        .replace(r#","severity":"high","range""#, r#","range""#);
    assert!(
        matches!(parse_npm("n", &none, "high"), Measure::NotMeasured(w) if w.why.contains("severity")),
        "{none}"
    );
}

/// User decision 336, caller class "audit" (`audit compare`'s base): the base folder is the remote's tip even when `main` and
/// `origin/main` are stale. Red before the resolver: it held the stale commit's files and lacked `moved-by-main.toml`.
#[test]
fn the_base_folder_is_the_remotes_tip_not_a_stale_main() {
    let s = crate::base_ref::fixture::stale();
    for base in ["origin/main", "main"] {
        let b = GitBase {
            root: s.clone.clone(),
            base: base.to_string(),
        };
        let work = b.prepare().unwrap();
        assert!(paddock_testkit::path::is_file(work.join("moved-by-main.toml")), "base {base}");
        b.release();
    }
}

/// A tool whose text came only in part did not look: a part may lack a finding.
#[test]
fn an_audit_that_was_heard_only_in_part_is_not_measured() {
    use paddock_proc::{Outcome, Output};
    let ran = |code| Output::fake(Outcome::fake_exit(code), "{}", "a word");
    assert_eq!(ran_of(&ran(1)).code, Some(1));
    for cut in [ran(0).cut_stdout(), ran(0).cut_stderr(), ran(1).held()] {
        let got = ran_of(&cut);
        assert!(
            got.code.is_none() && got.stdout.is_empty() && got.stderr.contains("a word"),
            "{}",
            got.stderr
        );
    }
}

/// A tree as tag.yml unpacks it: a repository without any tracked file.
fn unpacked(files: &[&str]) -> tempfile::TempDir {
    let dir = base_with(files);
    let mut git = crate::git_env::git();
    git.arg("-C").arg(dir.path()).args(["init", "-q"]);
    assert!(run_bounded(git, Limits::hang_guarded()).unwrap().success());
    std::fs::create_dir(dir.path().join("scripts")).unwrap();
    std::fs::write(dir.path().join("scripts/npm-audit-allow.json"), r#"{"allow":[]}"#).unwrap();
    dir
}

const TWO_APPS: [&str; 7] = [
    "apps/dyno/Cargo.lock",
    "apps/dyno/Cargo.toml",
    "apps/dyno/deny.toml",
    "apps/dyno-two/Cargo.lock",
    "apps/dyno-two/Cargo.toml",
    "apps/dyno-two/deny.toml",
    "apps/bare/Cargo.lock",
];

/// Before a tag is made only its app is asked for, in a tree that git tracks nothing of (roadmap 2027).
#[test]
fn only_the_folder_that_is_named_is_asked_for() {
    let dir = unpacked(&TWO_APPS);
    let asked = |only: Option<&str>| {
        let fake = Fake {
            answers: vec![("dyno-two", deny_ran(Some("RUSTSEC-2020-0071"))), ("apps", deny_ran(None))],
            ran_in: Mutex::new(vec![]),
        };
        let r = run(&fake, dir.path(), &npm(), true, &advisories, None, only);
        (r, fake.ran_in.into_inner().unwrap().len())
    };
    let exit = |only: &str| {
        let (r, ran) = asked(Some(only));
        (r.unwrap().exit.code(), ran)
    };
    assert_eq!(exit("apps/dyno"), (Exit::Ok.code(), 1), "the other app's hole stops nobody");
    assert_eq!(exit("apps/dyno-two"), (Exit::Findings.code(), 1));
    assert_eq!(exit("apps"), (Exit::Findings.code(), 2), "every app below it");
    for folder in ["apps/gone", "apps/bare"] {
        let (r, ran) = asked(Some(folder));
        let Err(e) = r else { panic!("{folder} was audited") };
        assert!(e.message.contains(folder), "{}", e.message);
        assert_eq!(ran, 0);
    }
    assert!(asked(None).0.is_err(), "the nightly asks for tracked files, and here are none");
}

/// An exception that no lockfile of this folder needs may be needed by another.
#[test]
fn one_folder_ends_no_exception() {
    let dir = unpacked(&TWO_APPS);
    let allow =
        json!({"allow": [{"id": exception().id, "reason": "only a build uses it", "approvedBy": "user", "approved": "2026-12-01"}]});
    std::fs::write(dir.path().join(ALLOW_FILE), allow.to_string()).unwrap();
    let fake = Fake {
        answers: vec![("apps", deny_ran(None))],
        ran_in: Mutex::new(vec![]),
    };
    let r = run(&fake, dir.path(), &npm(), true, &advisories, None, Some("apps/dyno")).unwrap();
    assert_eq!((r.exit.code(), &r.data["ended"]), (Exit::Ok.code(), &json!([])), "{}", r.text);
}

#[test]
fn a_folder_is_named_inside_the_repository() {
    assert_eq!(folder_inside("apps/dyno/"), Ok("apps/dyno".to_string()));
    for wrong in [
        "",
        "/",
        "/apps",
        "..",
        "apps/../crates",
        "./apps",
        "apps//dyno",
        "C:/x",
        "apps\\dyno",
    ] {
        assert!(folder_inside(wrong).is_err(), "{wrong:?}");
    }
}
