//! C200 (inline shell in workflows, actions and CI contracts only shrinks): on fixture repositories whose merge base is `main`. The
//! tree at its own base is the baseline, so each case is a base text and a topic text. The sample repository is not Paddock's: its own
//! workflow folder, an action of its own and contracts of its own apps; the check reads the folder from its configuration (the default
//! `.gitea/workflows` here) and the contract name from its one constant.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::check::finding::{BaseFinding, Severity};
use paddock_dev::check::{RunOptions, registry, run_checks};
use std::path::Path;
use std::process::Command;

const WF: &str = ".gitea/workflows/a.yml";
const ACTION: &str = "tools/x/action.yml";
const CONTRACT: &str = "apps/one/paddock.ci.json";

fn workflow(lines: &[&str]) -> String {
    let body: String = lines.iter().map(|l| format!("          {l}\n")).collect();
    format!("jobs:\n  a:\n    steps:\n      - name: s\n        run: |\n{body}")
}

fn contract(fmt: &[&str], prose: &str) -> String {
    let lines: Vec<String> = fmt.iter().map(|l| format!("{l:?}")).collect();
    format!("{{\"$comment\":{prose:?},\"fmt\":[{}]}}", lines.join(","))
}

fn write(root: &Path, files: &[(&str, String)]) {
    for (rel, text) in files {
        let to = root.join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    }
}

#[allow(clippy::disallowed_methods, reason = "a test spawns git; it ends it itself")]
fn git(root: &Path, args: &[&str]) {
    let st = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(st.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&st.stderr));
}

/// A repository whose merge base (`main`) has `base` and whose `topic` commit adds or changes `now`.
fn tree(base: &[(&str, String)], now: &[(&str, String)]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), base);
    git(d.path(), &["init", "-q", "-b", "main"]);
    git(d.path(), &["add", "."]);
    git(d.path(), &["commit", "-q", "-m", "base"]);
    git(d.path(), &["checkout", "-q", "-b", "topic"]);
    write(d.path(), now);
    git(d.path(), &["add", "."]);
    git(d.path(), &["commit", "-q", "--allow-empty", "-m", "topic"]);
    d
}

fn run(root: &Path, base: &str, ci: bool) -> paddock_dev::check::RunResult {
    let o = RunOptions {
        only: Some(vec!["C200".into()]),
        config: paddock_dev::check::config::Config::bare("fixture"),
        root: root.to_path_buf(),
        scope: None,
        files: None,
        today: "2026-12-21".into(),
        base_ref: Some(base.into()),
        ci: Some(ci),
        main_run: false,
    };
    run_checks(&o, &registry()).unwrap()
}

fn messages(r: &paddock_dev::check::RunResult) -> Vec<String> {
    r.findings.iter().map(|f| format!("{}: {}", f.file, f.message)).collect()
}

#[test]
fn a_workflow_action_or_contract_that_grows_shell_is_one_unwaivable_growth_finding_each() {
    let base = [
        (WF, workflow(&["one", "two"])),
        (ACTION, workflow(&["one"])),
        (CONTRACT, contract(&["cargo fmt", "cd a && b"], "prose")),
    ];
    let now = [
        (WF, workflow(&["one", "two", "three"])),
        (ACTION, workflow(&["one", "two"])),
        (CONTRACT, contract(&["cargo fmt", "cd a && b | c"], "prose")),
    ];
    let d = tree(&base, &now);
    let r = run(d.path(), "main", false);
    assert_eq!(r.findings.len(), 3, "{:?}", messages(&r));
    for f in &r.findings {
        assert!(
            f.unwaivable && f.base == Some(BaseFinding::Growth) && f.severity == Severity::Error,
            "{f:?}"
        );
    }
    let m = messages(&r).join("\n");
    assert!(m.contains("a.yml: 3 inline shell unit(s)") && m.contains("(merge base"), "{m}");
    assert!(m.contains("paddock.ci.json: 2 shell operator(s)"), "{m}");
}

#[test]
fn a_new_file_with_shell_counts_from_zero() {
    let d = tree(
        &[(CONTRACT, contract(&["cargo fmt"], "p"))],
        &[("apps/two/paddock.ci.json", contract(&["a | b"], "p"))],
    );
    let r = run(d.path(), "main", false);
    assert_eq!(r.findings.len(), 1, "{:?}", messages(&r));
    assert!(r.findings[0].file == "apps/two/paddock.ci.json");
}

#[test]
fn the_same_count_less_shell_and_prose_are_not_growth() {
    let base = [(WF, workflow(&["one", "two"])), (CONTRACT, contract(&["a && b"], "short"))];
    for (what, now) in [
        (
            "unchanged",
            [(WF, workflow(&["one", "two"])), (CONTRACT, contract(&["a && b"], "short"))],
        ),
        ("less", [(WF, workflow(&["one"])), (CONTRACT, contract(&["a"], "short"))]),
        // the prose holds every operator; none of it is shell
        (
            "prose only",
            [
                (WF, workflow(&["# a comment", "one", "two"])),
                (CONTRACT, contract(&["a && b"], "x && y | z; if $(w)")),
            ],
        ),
    ] {
        let d = tree(&base, &now);
        let r = run(d.path(), "main", false);
        assert!(r.findings.is_empty(), "{what}: {:?}", messages(&r));
    }
}

#[test]
fn a_contract_that_does_not_parse_is_broken_and_a_missing_base_is_not_measured_in_ci() {
    let d = tree(&[(CONTRACT, contract(&["a"], "p"))], &[(CONTRACT, "{ not json".to_string())]);
    let r = run(d.path(), "main", false);
    assert_eq!(r.findings.len(), 1, "{:?}", messages(&r));
    assert_eq!(r.findings[0].outcome.map(|o| o.name()), Some("check-broken"));

    let ok = tree(&[(WF, workflow(&["one"]))], &[(WF, workflow(&["one"]))]);
    let ci = run(ok.path(), "no-such-branch", true);
    assert_eq!(ci.findings.len(), 1, "{:?}", messages(&ci));
    assert_eq!(ci.findings[0].outcome.map(|o| o.name()), Some("not-measured"));
    let local = run(ok.path(), "no-such-branch", false);
    assert!(
        local.findings.iter().all(|f| f.severity != Severity::Error),
        "outside CI it only warns"
    );
}

#[test]
fn a_line_that_gains_an_operator_is_growth_with_the_same_line_count_and_folding_does_not_shrink() {
    let d = tree(&[(WF, workflow(&["a", "b"]))], &[(WF, workflow(&["a", "b && c"]))]);
    let r = run(d.path(), "main", false);
    assert_eq!(r.findings.len(), 1, "{:?}", messages(&r));
    assert!(messages(&r)[0].contains("3 inline shell unit(s)"), "{:?}", messages(&r));
    // ten lines folded into one with `;` are still ten units: no growth, and no credit either
    let ten: Vec<String> = (0..10).map(|i| format!("c{i}")).collect();
    let refs: Vec<&str> = ten.iter().map(String::as_str).collect();
    let d = tree(&[(WF, workflow(&refs))], &[(WF, workflow(&[&ten.join("; ")]))]);
    assert!(run(d.path(), "main", false).findings.is_empty());
    let d = tree(
        &[(WF, workflow(&refs))],
        &[(WF, workflow(&[&format!("{}; extra", ten.join("; "))]))],
    );
    assert_eq!(run(d.path(), "main", false).findings.len(), 1, "one more command is one more unit");
}

#[test]
fn a_template_and_a_listed_script_are_counted_and_an_unreadable_base_file_is_not_measured_alone() {
    let list = r#"{"allow":[{"path":"conformance/ci/x.sh"}]}"#.to_string();
    let base = [
        ("conformance/tooling-files.json", list.clone()),
        ("conformance/ci/x.sh", "set -e\necho a\n".to_string()),
        (".gitea/templates/t.yml", workflow(&["one"])),
        (CONTRACT, "{ not json".to_string()),
        (WF, workflow(&["one"])),
    ];
    let now = [
        ("conformance/tooling-files.json", list),
        ("conformance/ci/x.sh", "set -e\necho a\necho b\n".to_string()),
        (".gitea/templates/t.yml", workflow(&["one", "two"])),
        (CONTRACT, contract(&["a | b"], "p")),
        (WF, workflow(&["one", "two"])),
    ];
    let d = tree(&base, &now);
    let r = run(d.path(), "main", true);
    let m = messages(&r).join("\n");
    // the script, the template and the workflow grew; the contract's base cannot be read as JSON: not measured for that file only
    assert_eq!(r.findings.len(), 4, "{m}");
    assert!(
        m.contains("x.sh: 3 script line unit(s)")
            && m.contains("t.yml: 2 inline shell unit(s)")
            && m.contains("a.yml: 2 inline shell unit(s)"),
        "{m}"
    );
    let nm: Vec<_> = r
        .findings
        .iter()
        .filter(|f| f.outcome.map(|o| o.name()) == Some("not-measured"))
        .collect();
    assert!(nm.len() == 1 && nm[0].file == CONTRACT, "{m}");
}
