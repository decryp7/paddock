//! C204 (a question to git that can end in "no" goes through `git_ask`, roadmap 1817): what it finds and what it leaves alone, its place in
//! the lists, and this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::check::{LIVE_STALL, repo_root};
use paddock_dev::check::c204::scan;
use paddock_dev::check::tree::Tree;
use paddock_dev::check::{RunOptions, registry, run_checks_in};

fn asked(command: &str) -> Vec<usize> {
    scan(&format!("fn f() {{\n    {command};\n}}\n")).unwrap()
}

#[test]
fn c204_finds_each_question_however_it_is_written() {
    for command in [
        r#"git(&["merge-base", "--is-ancestor", a, b])"#,
        r#"git(&["-C", &dir, "-c", "a.b=c", "merge-base", a, b])"#,
        r#"let args = vec!["rev-parse", "--quiet", "--verify", name]"#,
        r#"cmd.args(["rev-parse", "--is-shallow-repository"])"#,
        r#"cmd.arg("symbolic-ref").arg("HEAD")"#,
        r#"cmd.arg("-C").arg(dir).arg("rev-parse").arg("--verify").arg(name)"#,
        r#"cmd.arg("config").arg("--get").arg(key).output()"#,
        r#"run(&[&["config", "--get-all"], from].concat())"#,
        r#"git(&["config", "--local", "--get", key])"#,
        r#"git(&["cat-file", "-e", &format!("{a}^{{commit}}")])"#,
        r#"git(&["check-ignore".to_string(), path])"#,
        r#"assert!(git(&["merge-base", a, b]).is_ok())"#,
        r#"let held = matches!(git(&["merge-base", a, b]), Ok(o) if o.ok)"#,
        r#"let set = matches!(run(vec!["config", "--get", key]), Some(v) if v.is_empty())"#,
        r#"let all = json!({ "asked": [&["merge-base", a, b]] })"#,
        r#"let told = json!({ "held": git(&["merge-base", "--is-ancestor", a, b]).is_ok() })"#,
    ] {
        assert_eq!(asked(command), [2], "{command}");
    }
}

/// Roadmap 1319. That the shared function in `git.rs` itself passes shows the live tree.
#[test]
fn c204_finds_a_second_place_that_starts_gits_merge() {
    for command in [
        r#"self.git("merge-tree", &root, &["merge-tree", "--write-tree", a, b], limits)"#,
        r#"args.extend(["--attr-source", a, "merge-tree"].map(String::from))"#,
        r#"cmd.arg("-C").arg(dir).arg("merge-tree").arg(a).arg(b)"#,
        r#"git(&["--git-dir", copy, "merge-tree", a, b])"#,
    ] {
        assert_eq!(asked(command), [2], "{command}");
    }
}

#[test]
fn c204_leaves_other_commands_other_words_and_tests_alone() {
    for command in [
        r#"git(&["rev-parse", "HEAD"])"#,
        r#"git(&["config", "a.b", "c"])"#,
        r#"cmd.arg("rev-parse").arg("HEAD")"#,
        r#"git(&["cat-file", "-t", id])"#,
        r#"let (label, base) = ("merge-base", known)"#,
        r#"let told = json!({ "base": known["merge-base"], "of": f(x)["merge-base"], "in": t["a"]["merge-base"] })"#,
        r#"const READS: &[&str] = &["ls-tree", "merge-base", "merge-tree"]"#,
    ] {
        assert!(asked(command).is_empty(), "{command}");
    }
    let test = "#[cfg(test)]\nmod tests {\n    fn f() {\n        git(&[\"merge-base\", a, b]);\n    }\n}\n";
    assert!(scan(test).unwrap().is_empty(), "test code");
    assert_eq!(
        scan(&test.replace("cfg(test)", "cfg(any(windows, test))")).unwrap(),
        [4],
        "Windows ships it"
    );
    assert!(scan("fn (").is_err(), "what can't be read is not taken for clean");
}

/// Without its entry in the contract, no job of CI would run it.
#[test]
fn c204_is_registered_and_listed() {
    assert!(registry().iter().any(|c| c.id() == "C204"), "C204 is not in the registry");
    let ci = std::fs::read_to_string(repo_root().join("conformance/paddock.ci.json")).unwrap();
    let v: serde_json::Value = serde_json::from_str(&ci).unwrap();
    assert!(
        v["conformance"]["rust"].to_string().contains("C204"),
        "C204 is not in conformance.rust"
    );
}

#[test]
fn live_c204_every_question_to_git_stands_with_its_owner() {
    let root = repo_root();
    let options = RunOptions {
        root: root.clone(),
        config: paddock_dev::check::config::Config::bare("paddock"),
        scope: None,
        only: Some(vec!["C204".into()]),
        files: None,
        today: "2026-12-27".into(),
        base_ref: Some("origin/main".into()),
        ci: Some(false),
        main_run: false,
    };
    let r = paddock_testkit::guarded("C204 over the live tree", LIVE_STALL, move |progress| {
        let tree = Tree::open(&root).with_progress(move || progress.tick());
        run_checks_in(&tree, &options, &registry()).unwrap()
    });
    assert_eq!((r.errors(), r.warnings()), (0, 0), "{:?}", r.findings);
    let record = &r.runs.iter().find(|x| x.record.check == "C204").expect("a run record").record;
    assert!(record.control, "the control found its planted place");
}
