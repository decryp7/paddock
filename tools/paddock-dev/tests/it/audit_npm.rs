//! `dev audit npm` (user decisions 379 and 526): the apps' plain npm audit with the family's exceptions. An exception has no date; it
//! ends by condition (npm's `fixAvailable`), and what the audit could not read is not measured.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_cli::Exit;
use paddock_dev::audit::plain;
use paddock_dev::audit::{Ran, Runner};
use paddock_dev::npm_allow as allow;
use serde_json::Value;
use std::io::Cursor;
use std::path::Path;

struct Npm(Option<String>);
impl Runner for Npm {
    fn run(&self, _dir: &Path, _argv: &[String]) -> Ran {
        match &self.0 {
            Some(out) => Ran {
                code: Some(1),
                stdout: out.clone(),
                stderr: String::new(),
            },
            None => Ran {
                code: None,
                stdout: String::new(),
                stderr: "spawn npm ENOENT".into(),
            },
        }
    }
}

fn root_with(allow: &Value) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("scripts")).unwrap();
    std::fs::write(d.path().join("scripts/npm-audit-allow.json"), allow.to_string()).unwrap();
    d
}

fn mask(text: &str, root: &Path) -> String {
    text.replace(&root.join("scripts/npm-audit-allow.json").display().to_string(), "<ALLOW>")
        .replace(&root.display().to_string(), "<CWD>")
}

fn report_of(fix: &str) -> String {
    format!(
        r#"{{"vulnerabilities":{{"picomatch":{{"name":"picomatch","severity":"high","isDirect":true,{fix}"via":[{{"source":1,"name":"picomatch","severity":"high","title":"T","url":"https://github.com/advisories/GHSA-fc5q-39xc-vjpf","range":"<=4.0.7"}}],"effects":[]}}}},"metadata":{{"dependencies":{{"total":120}}}}}}"#
    )
}

fn allow_one(extra: &str) -> Value {
    serde_json::from_str(&format!(
        r#"{{"allow":[{{"id":"GHSA-fc5q-39xc-vjpf","reason":"build tool only","approvedBy":"user","approved":"2026-11-18"{extra}}}]}}"#
    ))
    .unwrap()
}

fn answer(allow: &Value, report: &str) -> (Exit, String) {
    let d = root_with(allow);
    let r = plain::run(&Npm(None), d.path(), d.path(), Some("-"), &mut Cursor::new(report.as_bytes().to_vec())).unwrap();
    (r.exit, mask(&r.text, d.path()))
}

/// User decision 526: an exception has no date and ends by condition, read from npm's own `fixAvailable`. Each case hides the signal of
/// the one before it (positive controls, ER-33).
#[test]
fn an_exception_stands_while_no_fix_exists_and_ends_when_one_is_in_range() {
    let allow = allow_one("");
    let (exit, text) = answer(&allow, &report_of(r#""fixAvailable":false,"#));
    assert_eq!(exit, Exit::Ok, "{text}");
    assert!(text.contains("allowed while no fix is available in range"), "{text}");
    // a fix that needs a major bump is outside the allowed range: the exception stands
    let major = r#""fixAvailable":{"name":"picomatch","version":"5.0.0","isSemVerMajor":true},"#;
    assert_eq!(answer(&allow, &report_of(major)).0, Exit::Ok);
    // a fix inside the range ends it
    for fix in [r#""fixAvailable":true,"#, r#""fixAvailable":{"name":"picomatch","version":"4.0.8","isSemVerMajor":false},"#] {
        let (exit, text) = answer(&allow, &report_of(fix));
        assert_eq!(exit, Exit::Failure, "{fix}: {text}");
        assert!(text.contains("the exception for GHSA-fc5q-39xc-vjpf has ended"), "{text}");
    }
}

#[test]
fn an_exception_whose_fix_the_report_does_not_say_is_not_measured_never_a_pass() {
    let (exit, text) = answer(&allow_one(""), &report_of(""));
    assert_eq!(exit, Exit::NotMeasured, "{text}");
    assert!(text.contains("NOT MEASURED") && text.contains("fixAvailable"), "{text}");
}

#[test]
fn an_allow_entry_with_a_review_by_is_refused_with_exit_2() {
    let (exit, text) = answer(&allow_one(r#","reviewBy":"2027-01-01""#), &report_of(r#""fixAvailable":false,"#));
    assert_eq!(exit, Exit::Usage, "{text}");
    assert!(text.contains("decision 526"), "{text}");
}

#[test]
fn npm_that_cannot_start_is_not_measured_with_an_error_line() {
    let d = root_with(&serde_json::json!({"allow": []}));
    let r = plain::run(&Npm(None), d.path(), d.path(), None, &mut Cursor::new(Vec::new())).unwrap();
    assert_eq!(r.exit, Exit::NotMeasured);
    assert!(
        r.text.starts_with("::error::npm-audit: npm could not run: spawn npm ENOENT."),
        "{}",
        r.text
    );
}

#[test]
fn npm_that_answers_is_judged_even_when_it_exits_1_for_a_finding() {
    let d = root_with(&serde_json::json!({"allow": []}));
    let report = r#"{"vulnerabilities":{"a":{"severity":"high","via":[{"source":3,"name":"a","severity":"high","title":"T","url":"https://github.com/advisories/GHSA-aaaa-bbbb-cccc"}]}}}"#;
    let r = plain::run(
        &Npm(Some(report.into())),
        d.path(),
        d.path(),
        None,
                &mut Cursor::new(Vec::new()),
    )
    .unwrap();
    assert_eq!(r.exit, Exit::Failure);
    assert!(
        r.text.contains("::error::npm-audit: GHSA-aaaa-bbbb-cccc high in a: T "),
        "{}",
        r.text
    );
}

#[test]
fn a_report_file_that_cannot_be_read_is_not_measured() {
    let d = root_with(&serde_json::json!({"allow": []}));
    let r = plain::run(
        &Npm(None),
        d.path(),
        d.path(),
        Some("/no/such/report.json"),
                &mut Cursor::new(Vec::new()),
    )
    .unwrap();
    assert_eq!(r.exit, Exit::NotMeasured);
    assert!(
        r.text
            .starts_with("::error::npm-audit: the report /no/such/report.json cannot be read"),
        "{}",
        r.text
    );
}

/// ER-46: the list only shrinks (C195 measures it against the merge base; a test cannot resolve a base against the real remote, ER-14).
/// What counts as growth is `allow::growth_key`: the id and the approval day, never the reason.
fn entry(id: &str, approved: &str) -> String {
    format!(r#"{{"id":"{id}","reason":"build tool only","approvedBy":"user","approved":"{approved}"}}"#)
}

fn list(es: &[String]) -> String {
    format!(r#"{{"allow":[{}]}}"#, es.join(","))
}

fn keys(text: &str) -> std::collections::BTreeSet<String> {
    allow::parse_allow(text).unwrap().iter().map(allow::growth_key).collect()
}

#[test]
fn the_growth_key_sees_a_new_id_and_a_changed_approval_day() {
    let a = entry("GHSA-aaaa-bbbb-cccc", "2026-11-18");
    let base = keys(&list(std::slice::from_ref(&a)));
    let added = |es: &[String]| keys(&list(es)).difference(&base).count();
    assert_eq!(added(std::slice::from_ref(&a)), 0, "the same list is no growth");
    assert_eq!(
        added(&[a.clone(), entry("GHSA-zzzz-zzzz-zzzz", "2026-11-18")]),
        1,
        "a new id"
    );
    assert_eq!(
        added(&[entry("GHSA-aaaa-bbbb-cccc", "2026-11-19")]),
        1,
        "a changed approval day"
    );
    assert_eq!(added(&[]), 0, "removing an entry is shrinking");
    let reworded = a.replace("build tool only", "other words");
    assert_eq!(added(&[reworded]), 0, "the reason is not the signal");
}
