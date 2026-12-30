// Installers only for the app in release preparation, and on a release tag (user decisions 731 and 736): the one value is
// `release_preparation` in docs/ci-rule54.toml, read only through `Register::installers_planned` (ER-22).
use super::tests::repo_root;
use super::*;

fn with_preparation(list: &str) -> Register {
    Register::parse(&format!("policy = \"p\"\nlast = [\"pitcrew\"]\nrelease_preparation = {list}\n")).expect("a register")
}

fn names(apps: BTreeSet<String>) -> Vec<String> {
    apps.into_iter().collect()
}

#[test]
fn an_empty_release_preparation_plans_no_installers_in_the_nightly_or_on_main() {
    let text = std::fs::read_to_string(repo_root().join(REGISTER)).expect("the register");
    assert!(
        text.lines().any(|l| l.starts_with("release_preparation = [")),
        "{REGISTER} declares the list, empty while no app prepares a release (decision 731)"
    );
    let r = with_preparation("[]");
    for git_ref in ["refs/heads/main", "refs/heads/ci/some-branch", ""] {
        assert!(r.installers_planned(git_ref).is_empty(), "{git_ref:?}");
    }
    // A register written before decision 731 plans none either.
    let old = Register::parse("policy = \"p\"\nlast = [\"pitcrew\"]\n").unwrap();
    assert!(old.installers_planned("refs/heads/main").is_empty());
}

#[test]
fn one_app_in_release_preparation_plans_only_its_installers() {
    let r = with_preparation("[\"pitwall\"]");
    assert_eq!(names(r.installers_planned("refs/heads/main")), ["pitwall"]);
    assert_eq!(names(r.installers_planned("refs/heads/ci/x")), ["pitwall"]);
    // App ids are lower-cased like the register's other lists.
    assert_eq!(
        names(with_preparation("[\"Dyno\", \"pitwall\"]").installers_planned("refs/heads/main")),
        ["dyno", "pitwall"]
    );
}

#[test]
fn a_release_tag_plans_its_apps_installers_whatever_the_list_says() {
    let empty = with_preparation("[]");
    assert_eq!(names(empty.installers_planned("refs/tags/pitwall-v1.1.0")), ["pitwall"]);
    assert_eq!(names(empty.installers_planned("refs/tags/shell-demo-v0.2.0")), ["shell-demo"]);
    assert_eq!(names(empty.installers_planned("refs/tags/debrief-v1.2.0-rc.1")), ["debrief"]);
    // Another app preparing its release does not add its installers to this tag's run.
    assert_eq!(
        names(with_preparation("[\"dyno\"]").installers_planned("refs/tags/pitwall-v1.1.0")),
        ["pitwall"]
    );
    // Not an app's release tag: the shared packages' `v*` tags and the moving `<app>-latest` releases plan what any other ref plans.
    for not_release in [
        "refs/tags/v1.0.0",
        "refs/tags/pitwall-latest",
        "refs/tags/-v1.0.0",
        "refs/tags/pitwall-vnext",
    ] {
        assert!(empty.installers_planned(not_release).is_empty(), "{not_release}");
    }
}

#[test]
fn a_release_preparation_that_is_not_a_list_of_app_ids_is_an_error_never_an_empty_list() {
    for (bad, why) in [
        ("\"dyno\"", "not a list of words"),
        ("[\"\"]", "not a word"),
        ("[1]", "not a word"),
        ("[\"dyno pitwall\"]", "not an app id"),
    ] {
        let e = Register::parse(&format!("policy = \"p\"\nlast = [\"a\"]\nrelease_preparation = {bad}\n")).unwrap_err();
        assert!(e.contains("release_preparation") && e.contains(why), "{bad}: {e}");
    }
}

/// What is wrong with a list of apps in release preparation beside these workflows: a list nobody reads promises installers that nothing
/// builds.
fn unbuilt(apps: &BTreeSet<String>, workflows: &[String]) -> Option<String> {
    let asks = workflows.iter().any(|w| {
        w.lines()
            .map(str::trim_start)
            .any(|l| !l.starts_with('#') && l.contains("./dev ci installers-plan"))
    });
    (!apps.is_empty() && !asks).then(|| {
        format!(
            "{REGISTER}: `release_preparation` names {}, but no workflow builds installers (roadmap 1706). Next: empty the list, or add the \
             workflow that asks `./dev ci installers-plan`",
            apps.iter().cloned().collect::<Vec<_>>().join(", ")
        )
    })
}

#[test]
fn a_list_of_apps_in_release_preparation_needs_a_workflow_that_builds_installers() {
    let main = "refs/heads/main";
    let (none, one) = (
        with_preparation("[]").installers_planned(main),
        with_preparation("[\"dyno\"]").installers_planned(main),
    );
    let asks = "      - run: echo \"apps=$(./dev ci installers-plan --ref \"$GITHUB_REF\")\" >> \"$GITHUB_OUTPUT\"\n".to_string();
    let says = "      # ./dev ci installers-plan comes back\n      - run: cargo test\n".to_string();
    assert_eq!(unbuilt(&none, std::slice::from_ref(&says)), None);
    assert_eq!(unbuilt(&one, &[says.clone(), asks]), None);
    let red = unbuilt(&one, &[says]).expect("a comment asks nothing");
    assert!(
        red.contains("names dyno, but no workflow builds installers (roadmap 1706)"),
        "{red}"
    );

    let root = repo_root();
    let files = crate::git::Git::new(&root)
        .text(&["ls-files", "-z", ".gitea/workflows"])
        .expect("git ls-files");
    let live: Vec<String> = files
        .split('\0')
        .filter(|f| !f.is_empty())
        .map(|f| std::fs::read_to_string(root.join(f)).unwrap_or_else(|e| panic!("{f}: {e}")))
        .collect();
    assert!(live.len() > 5, "the workflows were looked at: {}", live.len());
    let text = std::fs::read_to_string(root.join(REGISTER)).expect("this checkout's register");
    let register = Register::parse(&text).expect("a register");
    assert_eq!(unbuilt(&register.installers_planned(main), &live), None);
}

/// Every reader of the value goes through [`Register::installers_planned`]: the field is private to the register's module, where only
/// that function reads it, and no other tracked file names the key: a workflow asks `./dev ci installers-plan`, never the TOML.
#[test]
fn every_reader_of_release_preparation_goes_through_the_one_function() {
    let root = repo_root();
    let git = crate::git::Git::new(&root);
    let files = git.text(&["ls-files", "-z"]).expect("git ls-files");
    const OWNERS: [&str; 3] = [
        "docs/ci-rule54.toml",
        "tools/paddock-dev/src/ci_runs/rule54.rs",
        "tools/paddock-dev/src/ci_runs/rule54/tests_installers.rs",
    ];
    let mut named = Vec::new();
    for f in files.split('\0').filter(|f| !f.is_empty()) {
        // Prose may name the value; it reads nothing.
        if OWNERS.contains(&f) || f.ends_with(".md") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(root.join(f)) else {
            continue;
        };
        if text.contains("release_preparation") {
            named.push(f.to_string());
        }
    }
    assert!(
        named.is_empty(),
        "these files read `release_preparation` past Register::installers_planned: {named:?}"
    );
    // Inside the module: the field is read in one place, the function.
    let own = std::fs::read_to_string(root.join("tools/paddock-dev/src/ci_runs/rule54.rs")).unwrap();
    assert_eq!(
        own.matches(".release_preparation").count(),
        1,
        "one read of the field, in installers_planned"
    );
    assert!(
        !own.contains("pub release_preparation"),
        "the field stays private to the register's module"
    );
}

// ---- the installers the counting ci.yml run owes (user decision 784 (e)) ----
