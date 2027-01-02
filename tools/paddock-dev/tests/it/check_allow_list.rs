//! The error paths of every check that reads an allow list through the shared reader (`check::allow_list`), against what
//! the JavaScript host said while it had that reader: a broken allow file is one unwaivable check-broken finding and nothing else,
//! and a file the check cannot read is a not-measured error at that file. ER-21 class "the two hosts diverge on an error path" (C125,
//! 865498235; C121 and C124 on train 12): the outcome is owned by the reader, and this test runs for each check that names an allow list,
//! so a new user of the reader is covered without a new test.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::check::{Check, RunOptions, registry, run_checks};
use serde_json::{Value, json};
use std::path::Path;

/// The checks that name an allow list: `(check, its allow file)`.
fn users() -> Vec<(Box<dyn Check>, &'static str)> {
    registry().into_iter().filter_map(|c| c.allow_list().map(|s| (c, s.file))).collect()
}

fn options(root: &Path, id: &str) -> RunOptions {
    RunOptions {
        root: root.to_path_buf(),
        config: paddock_dev::check::config::Config::bare("fixture"),
        scope: None,
        only: Some(vec![id.to_string()]),
        files: None,
        today: "2026-11-15".into(),
        base_ref: Some("origin/main".into()),
        ci: Some(false),
        main_run: false,
    }
}

/// The check's control tree, with its allow file replaced by `allow` (left out when `None`).
fn tree(check: &dyn Check, file: &str, allow: Option<&str>) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let mut files: Vec<(&str, &str)> = check.control().files.into_iter().filter(|(p, _)| *p != file).collect();
    if let Some(text) = allow {
        files.push((file, text));
    }
    for (rel, text) in files {
        let to = d.path().join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    }
    d
}

/// The shared part of a report, the JSON parsers' own wording of a parse error cut off (serde_json and V8 word it differently).
fn shared(v: &Value) -> Value {
    let mut findings = v["findings"].clone();
    for f in findings.as_array_mut().unwrap() {
        let m = f["message"].as_str().unwrap().to_string();
        f["message"] = Value::from(m.split(" is not JSON: ").next().unwrap());
    }
    json!({"findings": findings, "errors": v["errors"], "warnings": v["warnings"], "waived": v["waived"]})
}

/// Both hosts over `root` for check `id`: the Rust report's shared part and the JavaScript one's (None without node).
fn both(case: &str, root: &Path, id: &str) -> (Value, Option<Value>) {
    let r = run_checks(&options(root, id), &registry()).unwrap();
    let got = shared(&r.json());
    let want = crate::recorded::expect(case, &got);
    (got, Some(want))
}

fn file_and_outcome(v: &Value) -> Vec<(String, Option<String>)> {
    v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["file"].as_str().unwrap().to_string(), f["outcome"].as_str().map(str::to_string)))
        .collect()
}

/// The allow-list users the two hosts disagree on, among the checks that have a twin on the other host: `rust` and `js` are each
/// host's `(check, allow file)` pairs and `rust_ids` the ids of the Rust registry. A JavaScript-only check (no Rust twin)
/// keeps its allow list on its own host and is not asked for on the other; a twinned check that names one on one host only, or another
/// file, is a difference.
fn twinned_differences(rust: &[(String, String)], js: &[(String, String)], rust_ids: &[String]) -> Vec<String> {
    let js_twinned: Vec<&(String, String)> = js.iter().filter(|(id, _)| rust_ids.contains(id)).collect();
    let mut out = Vec::new();
    for r in rust {
        if !js_twinned.contains(&r) {
            out.push(format!("{} reads {} on the Rust host only", r.0, r.1));
        }
    }
    for j in &js_twinned {
        if !rust.contains(j) {
            out.push(format!("{} reads {} on the JavaScript host only", j.0, j.1));
        }
    }
    out
}

#[test]
fn the_checks_that_name_an_allow_list_are_the_ones_the_js_host_recorded() {
    let rust: Vec<(String, String)> = users().iter().map(|(c, f)| (c.id().to_string(), f.to_string())).collect();
    assert!(!rust.is_empty(), "C131 reads an allow list: {rust:?}");
    // The users the JS host had (recorded before it was retired): a Rust-only check that reads an allow list is a reviewed bless.
    let js: Vec<(String, String)> = serde_json::from_value(crate::recorded::expect("allow-list-users", &json!(rust))).unwrap();
    // The twins are the checks the Rust registry has (the registry is the one accessor of that list, ER-42).
    let rust_ids: Vec<String> = registry().iter().map(|c| c.id().to_string()).collect();
    let diff = twinned_differences(&rust, &js, &rust_ids);
    assert!(diff.is_empty(), "the hosts disagree on the allow lists of twinned checks: {diff:?}");
}

#[test]
fn a_javascript_only_allow_list_is_not_asked_for_on_rust_but_a_twin_missing_one_side_fails() {
    let pair = |id: &str, f: &str| (id.to_string(), f.to_string());
    let rust_ids = vec!["C121".to_string(), "C131".to_string()];
    // C999 stands for a check without a Rust twin: its JavaScript allow list is not required on Rust.
    let rust = vec![pair("C121", "a.json")];
    let js = vec![pair("C121", "a.json"), pair("C999", "c.json")];
    assert!(twinned_differences(&rust, &js, &rust_ids).is_empty());
    // C131 is twinned: an allow list on one host only, either way, or under another file, is a difference.
    let js_only = vec![pair("C121", "a.json"), pair("C131", "b.json")];
    assert_eq!(
        twinned_differences(&rust, &js_only, &rust_ids),
        ["C131 reads b.json on the JavaScript host only"]
    );
    let rust_only = vec![pair("C121", "a.json"), pair("C131", "b.json")];
    assert_eq!(
        twinned_differences(&rust_only, &[pair("C121", "a.json")], &rust_ids),
        ["C131 reads b.json on the Rust host only"]
    );
    let other_file = vec![pair("C121", "z.json")];
    assert_eq!(twinned_differences(&rust, &other_file, &rust_ids).len(), 2);
}

/// "Delete the check": a missing allow file, one that is not JSON, one without its list, or one with a malformed entry is one
/// unwaivable check-broken finding at the allow file and nothing else, on both hosts, for every check that reads one.
#[test]
fn a_broken_allow_file_is_one_check_broken_finding_and_nothing_else_on_both_hosts() {
    for (check, file) in users() {
        for (k, allow) in [
            None,
            Some("nope"),
            Some("{}"),
            Some("{\"allow\": [{\"path\": \"a\"}], \"history\": []}"),
        ]
        .into_iter()
        .enumerate()
        {
            let t = tree(check.as_ref(), file, allow);
            let (rust, js) = both(&format!("allow-broken-{}-{k}", check.id().to_lowercase()), t.path(), check.id());
            assert_eq!(
                file_and_outcome(&rust),
                [(file.to_string(), Some("check-broken".to_string()))],
                "{} with {allow:?}: {rust}",
                check.id()
            );
            if let Some(js) = js {
                assert_eq!(rust, js, "{} with {allow:?}", check.id());
            }
        }
    }
}

/// A file the check reads but cannot is a not-measured error at that file, on both hosts; the other sites are still reported and
/// the run is not called incomplete on top (root reads a 000 file: then nothing is checked).
#[test]
#[cfg(unix)]
fn an_unreadable_file_is_not_measured_at_that_file_on_both_hosts() {
    use std::os::unix::fs::PermissionsExt;
    for (check, file) in users() {
        let control = check.control();
        let t = tree(
            check.as_ref(),
            file,
            control.files.iter().find(|(p, _)| *p == file).map(|(_, text)| *text),
        );
        let (target, _) = control.expect[0];
        let locked = t.path().join(target);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&locked).is_ok() {
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
            // CI's Linux container runs as root, which reads a 000 file: the case cannot be made there. A note, not a
            // `skip`: `skip` would fail the Linux CI leg (run 8208), which is for a comparison that cannot run at all.
            eprintln!("not measured: running as root, which reads a 000 file");
            return;
        }
        let (rust, js) = both(&format!("allow-unreadable-{}", check.id().to_lowercase()), t.path(), check.id());
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
        let got = file_and_outcome(&rust);
        assert!(
            got.contains(&(target.to_string(), Some("not-measured".to_string()))),
            "{}: the unreadable file is not measured: {rust}",
            check.id()
        );
        assert!(
            got.iter().all(|(f, _)| !f.is_empty()),
            "{}: one finding at the file, not a run-level 'did not complete' on top: {rust}",
            check.id()
        );
        if let Some(js) = js {
            assert_eq!(rust, js, "{}", check.id());
        }
    }
}

/// Each list that a check reads for itself (approvals, exceptions, settings), with one byte that is no UTF-8 in it: the check does not pass.
/// The readers of git's version of such a file refuse it, so a pass here would let a list land that then stops everybody.
#[test]
fn a_list_that_is_no_utf8_passes_no_check() {
    use paddock_dev::check::{c53_liveness, c131, c155, c173, c178, c186, c201, c202, config::Config, waivers};
    let all = registry();
    let lists = [
        ("C155", c155::APPROVALS),
        ("C131", c131::ALLOW),
        ("C173", c173::ALLOW),
        ("C186", c186::ALLOW),
        ("C195", paddock_dev::npm_allow::ALLOW_FILE),
        ("C53", c53_liveness::LIVENESS_BASELINE),
        ("C202", c202::CONFIG),
        ("C201", c201::CONFIG),
        ("C178", c178::LAYERS),
        ("C58", "docs/known-copies.toml"),
        ("C31", "docs/rules.md"),
        ("C189", "apps/a/paddock.ci.json"),
        ("C178", waivers::FILE),
    ];
    let mut wrong = Vec::new();
    for (id, list) in lists {
        for spoilt in [false, true] {
            let d = tempfile::tempdir().unwrap();
            let write = |rel: &str, bytes: &[u8]| {
                let to = d.path().join(rel);
                std::fs::create_dir_all(to.parent().unwrap()).unwrap();
                std::fs::write(to, bytes).unwrap();
            };
            let control = all.iter().find(|c| c.id() == id).unwrap().control();
            control.files.iter().for_each(|(rel, text)| write(rel, text.as_bytes()));
            let own = control.files.iter().find(|(rel, _)| *rel == list).map_or("", |(_, text)| text);
            // C195's control is a broken list; this one is right.
            let own = if id == "C195" { "{\"allow\": []}" } else { own };
            let odd: Vec<u8> = match own.strip_prefix('{') {
                Some(rest) => [b"{\"note\": \"caf\xe9\",", rest.as_bytes()].concat(),
                None => [own.as_bytes(), b"\n# caf\xe9\n"].concat(),
            };
            if spoilt {
                write(list, &odd);
            } else if !own.is_empty() {
                write(list, own.as_bytes());
            }
            let o = RunOptions {
                root: d.path().to_path_buf(),
                config: Config::bare("paddock"),
                scope: None,
                only: Some(vec![id.into()]),
                files: None,
                today: "2026-12-29".into(),
                base_ref: None,
                ci: Some(false),
                main_run: false,
            };
            let r = run_checks(&o, &all).unwrap();
            // The approvals of C155 are named at the file, with their own next step.
            let named = |f: &paddock_dev::check::finding::Finding| f.file == list || (id != "C155" && f.message.contains(list));
            let refused = r.findings.iter().any(|f| f.unwaivable && named(f));
            if refused != spoilt {
                wrong.push((id, list, spoilt, r.findings));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
