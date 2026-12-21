// Installers only for the app in release preparation, and on a release tag (user decisions 731 and 736): the one value is
// `release_preparation` in docs/ci-rule54.toml, read only through `Register::installers_planned` (ER-22).
use super::tests::{register, repo_root};
use super::*;

fn with_preparation(list: &str) -> Register {
    Register::parse(&format!("policy = \"p\"\nlast = [\"pitcrew\"]\nrelease_preparation = {list}\n")).expect("a register")
}

fn names(apps: BTreeSet<String>) -> Vec<String> {
    apps.into_iter().collect()
}

#[test]
fn an_empty_release_preparation_plans_no_installers_in_the_nightly_or_on_main() {
    for git_ref in ["refs/heads/main", "refs/heads/ci/some-branch", ""] {
        assert!(with_preparation("[]").installers_planned(git_ref).is_empty(), "{git_ref:?}");
    }
    // A register written before decision 731 plans none either.
    let old = Register::parse("policy = \"p\"\nlast = [\"pitcrew\"]\n").unwrap();
    assert!(old.installers_planned("refs/heads/main").is_empty());
}

#[test]
fn the_repositorys_release_preparation_is_the_two_demos_the_nightly_builds_and_a_landing_does_not() {
    let text = std::fs::read_to_string(repo_root().join(REGISTER)).expect("the register");
    assert!(
        text.lines()
            .any(|l| l.trim() == "release_preparation = [\"shell-demo\", \"workbench-demo\"]"),
        "{REGISTER} lists the demos (build decision 797): the nightly builds their bundles"
    );
    let r = register();
    for git_ref in ["refs/heads/main", "refs/heads/ci/some-branch"] {
        assert_eq!(
            names(r.installers_planned(git_ref)),
            ["shell-demo", "workbench-demo"],
            "{git_ref:?}"
        );
    }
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
    // The workflows that build installers outside a tag ask the one command.
    for wf in ["nightly.yml", "debrief.yml"] {
        let text = std::fs::read_to_string(root.join(".gitea/workflows").join(wf)).unwrap();
        assert!(
            text.contains("./dev ci installers-plan --ref \"$GITHUB_REF\""),
            "{wf} asks ./dev ci installers-plan"
        );
    }
}

// ---- the installers the counting ci.yml run owes (user decision 784 (e)) ----

fn phased(apps: &str, preparation: &str) -> Register {
    Register::parse(&format!(
        "policy = \"p\"\nlast = [\"pitcrew\"]\nphase = \"foundation\"\nphase_apps = {apps}\nphase_decision = 431\nphase_decided = \"2026-12-16\"\nrelease_preparation = {preparation}\n"
    ))
    .expect("a register")
}

fn set(apps: &[&str]) -> BTreeSet<String> {
    apps.iter().map(|a| a.to_string()).collect()
}

/// The wish: with a phase, its apps and the apps in release preparation, among the apps that declare installers; with none, every such
/// app. An app that declares none is never wanted, whatever the register says (nothing could build it).
#[test]
fn the_register_wants_the_phase_apps_and_the_apps_in_release_preparation_among_those_that_declare_installers() {
    let capable = set(&["shell-demo", "workbench-demo", "pitwall"]);
    assert_eq!(
        phased("[\"shell-demo\", \"workbench-demo\"]", "[]").bundles_wanted(&capable),
        set(&["shell-demo", "workbench-demo"])
    );
    assert_eq!(
        phased("[\"shell-demo\"]", "[\"pitwall\"]").bundles_wanted(&capable),
        set(&["shell-demo", "pitwall"])
    );
    assert_eq!(
        phased("[\"debrief\"]", "[]").bundles_wanted(&capable),
        set(&[]),
        "an app with no bundle block is not wanted"
    );
    assert_eq!(
        with_preparation("[]").bundles_wanted(&capable),
        capable,
        "no phase: every app that declares installers"
    );
    // The real register: the demos are the phase and the wish names them (the positive control for the two tests above).
    let real = register().bundles_wanted(&set(&["shell-demo", "workbench-demo", "pitwall"]));
    assert!(
        real.contains("shell-demo") && real.contains("workbench-demo") && !real.contains("pitwall"),
        "{real:?}"
    );
}

/// A landing no longer asks for a machine-local rule 54 record of an app the counting run builds: `release_in_phase` leaves it out, so
/// `landing-held` reads the run's bundles record for it and never both (no state where neither judges: the removal and the new reading are
/// this one change).
#[test]
fn an_app_whose_installers_the_counting_run_builds_is_left_out_of_rule_54s_release_set() {
    let (shell, mut demo) = super::tests::target("shell-demo", false);
    demo.bundled = true;
    let (pitwall, product) = super::tests::target("pitwall", false);
    let release = BTreeMap::from([(shell, demo), (pitwall, product)]);
    let kept = phased("[\"shell-demo\", \"pitwall\"]", "[]").release_in_phase(release.clone());
    assert_eq!(
        kept.keys().cloned().collect::<Vec<_>>(),
        ["pitwall"],
        "the bundled app is the counting run's"
    );
    // Without a phase the bundled app is still not rule 54's.
    let kept = with_preparation("[]").release_in_phase(release);
    assert_eq!(kept.keys().cloned().collect::<Vec<_>>(), ["pitwall"]);
}

/// The real demos: their contracts declare installers, so the phase's release set (what a train, a landing and a member's gate ask of rule 54)
/// holds neither of them any more. Positive control: the release workflows are read, and the demos are in them.
#[test]
fn the_real_demos_declare_installers_so_rule_54_asks_nothing_of_them() {
    let release = release_workflows(&super::tests::checkout()).expect("the repository's release workflows");
    assert!(
        release["shell-demo"].bundled && release["workbench-demo"].bundled,
        "their contracts carry a bundle block"
    );
    let kept = register().release_in_phase(release);
    assert!(
        !kept.contains_key("shell-demo") && !kept.contains_key("workbench-demo"),
        "{:?}",
        kept.keys().collect::<Vec<_>>()
    );
}
