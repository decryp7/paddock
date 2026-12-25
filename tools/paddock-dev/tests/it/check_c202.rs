//! C202 (the shared crates do not throw the reason of a failure away): the host over fixture trees, each form red, each way out green, and
//! this working tree. Rust only: no JavaScript twin.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::check::{LIVE_STALL, repo_root};
use paddock_dev::check::c202::{CONVERSIONS, Form, HELPERS, scan};
use paddock_dev::check::tree::Tree;
use paddock_dev::check::{RunOptions, registry, run_checks, run_checks_in};
use std::path::Path;

const HEAD: &str = "#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]\n";

fn options(root: &Path, app: &str) -> RunOptions {
    RunOptions {
        root: root.to_path_buf(),
        config: paddock_dev::check::config::Config::bare(app),
        scope: None,
        only: Some(vec!["C202".into()]),
        files: None,
        today: "2026-12-26".into(),
        base_ref: Some("origin/main".into()),
        ci: Some(false),
        main_run: false,
    }
}

/// The findings of a tree that holds these files, as (file, line, message).
fn found(files: &[(&str, &str)]) -> Vec<(String, usize, String)> {
    let d = tempfile::tempdir().unwrap();
    for (rel, text) in files {
        let to = d.path().join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    }
    let r = run_checks(&options(d.path(), "fixture"), &registry()).unwrap();
    r.findings.into_iter().map(|f| (f.file, f.line, f.message)).collect()
}

fn sites(body: &str) -> Vec<(usize, Form, Option<String>)> {
    scan(&format!("fn f() {{\n{body}\n}}\n"))
        .unwrap()
        .into_iter()
        .map(|s| (s.line, s.form, s.of))
        .collect()
}

#[test]
fn each_form_is_a_site_and_names_whose_result_it_was() {
    for (body, form, of) in [
        ("std::fs::read(p).ok()", Form::Ok, Some("read")),
        ("Checkout::of(tree).ok()", Form::Ok, Some("of")),
        ("child.wait().ok();", Form::Ok, Some("wait")),
        ("a.and_then(Result::ok)", Form::Ok, None),
        ("held.ok()", Form::Ok, None),
        ("e.metadata().map(|m| m.len()).ok()", Form::Ok, Some("metadata")),
        ("line!(\"{}\", look().ok());", Form::Ok, Some("look")),
        ("json!({ \"a\": { \"b\": look().ok() } })", Form::Ok, Some("look")),
        ("let Ok(e) = read_dir(d) else { return };", Form::LetElse, Some("read_dir")),
        ("if let Ok(e) = read_dir(d) {}", Form::IfLet, Some("read_dir")),
        ("if let Some(Ok(e)) = next() {} else {}", Form::IfLet, Some("next")),
        ("if ready && let Ok(e) = read_dir(d) {}", Form::IfLet, Some("read_dir")),
        ("while let Ok(n) = pipe.read(b) {}", Form::IfLet, Some("read")),
        ("if let (Ok(n), Ok(m)) = (n.parse(), look()) {}", Form::IfLet, Some("look")),
        // A cause that was only logged, or changed, is still not in the answer.
        ("look().inspect_err(|e| log(e)).ok()", Form::Ok, Some("inspect_err")),
        ("look().map_err(|_| ()).ok()", Form::Ok, Some("map_err")),
    ] {
        assert_eq!(sites(body), [(2, form, of.map(String::from))], "{body}");
    }
}

#[test]
fn a_conversion_a_borrow_and_the_error_itself_pass() {
    for body in [
        "text.trim().parse::<u32>().ok()",
        "u32::try_from(n).ok()",
        "let Ok(n) = u32::try_from(n) else { return };",
        "if let Ok(n) = text.parse::<u32>() {}",
        "line!(\"{}\", text.parse().ok());",
        "self.gaps.as_ref().ok()",
        "json!({ \"a\": gaps.as_ref().ok() })",
        "if let Ok(n) = &held {}",
        "if let Err(why) = look() {}",
        "let Err(why) = look() else { return };",
        "match look() { Ok(a) => a, Err(why) => say(why) }",
        "answer.ok(3)",
    ] {
        assert_eq!(sites(body), [], "{body}");
    }
}

/// The list is closed: whatever is not on it is refused, and every entry says why it is on it.
#[test]
fn a_call_that_is_not_on_the_list_is_refused() {
    for (name, why) in CONVERSIONS {
        assert_eq!(sites(&format!("x.{name}().ok()")), [], "{name}");
        assert!(why.len() > 20, "{name}");
    }
    assert_eq!(sites("x.parsed().ok()").len(), 1);
}

#[test]
fn a_reason_beside_the_place_excuses_that_place_and_no_other() {
    let of = |body: &str| found(&[("crates/a/src/lib.rs", &format!("{HEAD}{body}"))]);
    assert!(of("fn f() {\n    // conformance: dropped-error — nobody waits any more\n    tell().ok();\n}\n").is_empty());
    assert!(of("fn f() {\n    tell().ok(); // conformance: dropped-error — nobody waits any more\n}\n").is_empty());
    let bare = of("fn f() {\n    // conformance: dropped-error\n    tell().ok();\n}\n");
    assert!(bare.len() == 1 && bare[0].2.contains("gives no reason"), "{bare:?}");
    let next = of("fn f() {\n    // conformance: dropped-error — nobody waits any more\n    tell().ok();\n    look().ok();\n}\n");
    assert_eq!(next.iter().map(|f| f.1).collect::<Vec<_>>(), [5], "{next:?}");
    let left = of("fn f() {\n    // conformance: dropped-error — nobody waits any more\n    tell();\n}\n");
    assert!(left.len() == 1 && left[0].1 == 3 && left[0].2.contains("excuses no"), "{left:?}");
}

#[test]
fn every_root_of_a_crate_denies_the_lint_and_no_other_file_has_to() {
    let bad = "fn f() {}\n";
    let got = found(&[
        ("crates/a/src/lib.rs", bad),
        ("crates/a/src/main.rs", bad),
        ("crates/a/src/bin/tool.rs", bad),
        ("crates/a/src/bin/tool/part.rs", bad),
        ("crates/a/src/other.rs", bad),
        ("crates/b/src/lib.rs", &format!("{HEAD}{bad}")),
        // Nothing in it that the lint could look at.
        ("crates/d/src/lib.rs", "//! Empty.\n"),
        // Named and not denied: the lint is off.
        ("crates/c/src/lib.rs", "#![allow(clippy::let_underscore_must_use)]\nfn f() {}\n"),
    ]);
    let mut files: Vec<&str> = got.iter().map(|f| f.0.as_str()).collect();
    files.sort_unstable();
    assert_eq!(
        files,
        [
            "crates/a/src/bin/tool.rs",
            "crates/a/src/lib.rs",
            "crates/a/src/main.rs",
            "crates/c/src/lib.rs"
        ]
    );
}

#[test]
fn tests_and_their_helpers_are_not_read_and_everything_else_is() {
    let bad = "fn f() {\n    look().ok();\n}\n";
    let modules = "#[cfg(any(test, feature = \"test-support\"))]\npub mod testing;\nmod deep;\n#[cfg(feature = \"extra\")]\nmod extra;\n";
    let mut files = vec![
        ("crates/a/src/lib.rs".to_string(), format!("{HEAD}{modules}")),
        ("crates/a/src/deep.rs".into(), "#[cfg(test)]\nmod cases;\nmod real;\n".into()),
        ("crates/a/src/testing.rs".into(), bad.into()),
        ("crates/a/src/testing/part.rs".into(), bad.into()),
        ("crates/a/src/deep/cases.rs".into(), bad.into()),
        ("crates/a/src/tests.rs".into(), bad.into()),
        ("crates/a/tests/it/main.rs".into(), bad.into()),
        ("apps/x/src/lib.rs".into(), bad.into()),
    ];
    files.extend(HELPERS.iter().map(|(h, why)| {
        assert!(!why.is_empty(), "{h}");
        let file = if h.ends_with('/') {
            format!("{h}src/lib.rs")
        } else {
            h.to_string()
        };
        (file, bad.to_string())
    }));
    for read in [
        "crates/a/src/deep/real.rs",
        "crates/a/src/extra.rs",
        "crates/a/src/testing_of_tyres.rs",
    ] {
        files.push((read.into(), bad.into()));
    }
    let files: Vec<(&str, &str)> = files.iter().map(|(f, t)| (f.as_str(), t.as_str())).collect();
    let mut got: Vec<String> = found(&files).into_iter().map(|f| f.0).collect();
    got.sort_unstable();
    assert_eq!(
        got,
        [
            "crates/a/src/deep/real.rs",
            "crates/a/src/extra.rs",
            "crates/a/src/testing_of_tyres.rs"
        ]
    );
}

/// A file that was not looked at is named, never passed over.
#[test]
fn a_file_that_does_not_parse_is_a_finding() {
    let got = found(&[("crates/a/src/lib.rs", HEAD), ("crates/a/src/x.rs", "fn f( {\n")]);
    assert!(
        got.len() == 1 && got[0].0 == "crates/a/src/x.rs" && got[0].2.contains("not looked at"),
        "{got:?}"
    );
}

/// Each helper stands in the tree: a name that is gone would leave its successor unread.
#[test]
fn every_named_helper_is_there() {
    for (h, _) in HELPERS {
        repo_root().join(h).metadata().unwrap_or_else(|e| panic!("{h}: {e}"));
    }
}

/// The shared crates of this working tree hold no finding.
#[test]
fn live_c202_the_real_tree_has_no_finding() {
    let root = repo_root();
    let r = paddock_testkit::guarded("C202 over the live tree", LIVE_STALL, {
        let root = root.clone();
        move |progress| {
            let tree = Tree::open(&root).with_progress(move || progress.tick());
            run_checks_in(&tree, &options(&root, "paddock"), &registry()).unwrap()
        }
    });
    let record = &r.runs.iter().find(|x| x.record.check == "C202").expect("a run record").record;
    assert!(record.control, "the control found its planted places");
    assert!(record.probes > 500, "only {} files were read", record.probes);
    for f in &r.findings {
        println!("C202 {}:{}: {}", f.file, f.line, f.message);
    }
    assert_eq!(r.errors(), 0, "{:?}", r.findings);
}
