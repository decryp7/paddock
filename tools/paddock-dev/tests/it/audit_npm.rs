//! `dev audit npm` against the script it replaced (user decision 379): `tests/golden/npm-audit/cases.json` holds what
//! `scripts/npm-audit.mjs` printed and exited with on each case, recorded from the script (report on stdin, the allow list beside it,
//! `--today`), with the allow file's and the folder's paths masked. The port must print the same lines and exit alike (the script wrote
//! its `::error::` lines to stderr and the rest to stdout; the port writes one stream, so the streams are compared joined).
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

fn cases() -> Vec<Value> {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/npm-audit/cases.json");
    let v: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    assert!(v.len() > 20, "a loop over a few cases proves little");
    v
}

fn mask(text: &str, root: &Path) -> String {
    text.replace(&root.join("scripts/npm-audit-allow.json").display().to_string(), "<ALLOW>")
        .replace(&root.display().to_string(), "<CWD>")
}

fn answer(root: &Path, report: &str, today: &str) -> (i32, String) {
    let r = plain::run(
        &Npm(None),
        root,
        root,
        Some("-"),
        today,
        &mut Cursor::new(report.as_bytes().to_vec()),
    )
    .unwrap();
    (r.exit.code(), mask(&r.text, root))
}

#[test]
fn every_recorded_case_prints_what_the_script_printed() {
    for c in cases() {
        let name = c["name"].as_str().unwrap();
        let d = root_with(&c["allow"]);
        let (code, text) = answer(d.path(), c["report"].as_str().unwrap(), c["today"].as_str().unwrap());
        let want = format!("{}{}", c["stdout"].as_str().unwrap(), c["stderr"].as_str().unwrap());
        assert_eq!(text.trim_end(), want.trim_end(), "{name}");
        assert_eq!(i64::from(code), c["exit"].as_i64().unwrap(), "{name}");
    }
}

#[test]
fn the_recorded_cases_cover_every_exit_code_the_script_has() {
    let exits: std::collections::BTreeSet<i64> = cases().iter().map(|c| c["exit"].as_i64().unwrap()).collect();
    assert_eq!(
        exits.into_iter().collect::<Vec<_>>(),
        vec![0, 1, 2, 6],
        "a golden without a code proves nothing about it"
    );
}

#[test]
fn npm_that_cannot_start_is_not_measured_with_an_error_line() {
    let d = root_with(&serde_json::json!({"allow": []}));
    let r = plain::run(&Npm(None), d.path(), d.path(), None, "2026-11-20", &mut Cursor::new(Vec::new())).unwrap();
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
        "2026-11-20",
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
        "2026-11-20",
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
/// What counts as growth is `allow::growth_key`: the id and both days, never the reason.
fn entry(id: &str, approved: &str, review_by: &str) -> String {
    format!(r#"{{"id":"{id}","reason":"build tool only","approvedBy":"user","approved":"{approved}","reviewBy":"{review_by}"}}"#)
}

fn list(es: &[String]) -> String {
    format!(r#"{{"allow":[{}]}}"#, es.join(","))
}

fn keys(text: &str) -> std::collections::BTreeSet<String> {
    allow::parse_allow(text).unwrap().iter().map(allow::growth_key).collect()
}

#[test]
fn the_growth_key_sees_a_new_id_a_later_review_day_and_a_changed_approval_day() {
    let a = entry("GHSA-aaaa-bbbb-cccc", "2026-11-18", "2026-12-18");
    let base = keys(&list(std::slice::from_ref(&a)));
    let added = |es: &[String]| keys(&list(es)).difference(&base).count();
    assert_eq!(added(std::slice::from_ref(&a)), 0, "the same list is no growth");
    assert_eq!(
        added(&[a.clone(), entry("GHSA-zzzz-zzzz-zzzz", "2026-11-18", "2026-12-18")]),
        1,
        "a new id"
    );
    assert_eq!(
        added(&[entry("GHSA-aaaa-bbbb-cccc", "2026-11-18", "2027-01-10")]),
        1,
        "a later review day"
    );
    assert_eq!(
        added(&[entry("GHSA-aaaa-bbbb-cccc", "2026-11-19", "2026-12-18")]),
        1,
        "a changed approval day"
    );
    assert_eq!(added(&[]), 0, "removing an entry is shrinking");
    let reworded = a.replace("build tool only", "other words");
    assert_eq!(added(&[reworded]), 0, "the reason is not the signal");
}
