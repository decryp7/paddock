//! `./dev packages publish` and `jobs::crate_coverage` (ADR 0123 §6): every behaviour of `scripts/publish.mjs` has a test here, ported from
//! `scripts/publish.test.mjs` or written new where the script had none, driven through the port traits (no cargo or network).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::ci_server::REAL;
use paddock_dev::packages::io::{Done, Procs, list_crate, publish_crate};
use paddock_dev::packages::net::{Net, NoReply, Reply, create_release, link_packages, registry_versions};
use paddock_dev::packages::rules::*;
use paddock_env::MapVars;
use paddock_secrets::Secret;
use paddock_testkit::TestCommand;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

fn krate(name: &str, deps: &[&str]) -> CrateInfo {
    CrateInfo {
        name: name.into(),
        version: "0.1.0".into(),
        publish: Some(vec!["decryp7".into()]),
        scaffold: false,
        deps: deps.iter().map(|d| d.to_string()).collect(),
        dir: String::new(),
    }
}

// ---- parse_args ----

#[test]
fn dry_run_is_the_default_and_the_flags_set_their_fields() {
    assert_eq!(
        parse_args(&[]).unwrap(),
        Options {
            publish: false,
            offline: false,
            versions: false,
        }
    );
    assert_eq!(
        parse_args(&args(&["--offline"])).unwrap(),
        Options {
            publish: false,
            offline: true,
            versions: false,
        }
    );
}

#[test]
fn an_unknown_flag_fails_and_publish_cannot_skip_the_registry() {
    // The flags of the npm half are gone with it: a caller that still gives one hears so.
    for gone in ["--dry-run", "--skip-build", "--pack"] {
        let said = parse_args(&args(&[gone])).unwrap_err();
        assert!(said.contains(&format!("unknown option {gone}")), "{said}");
    }
    assert!(parse_args(&args(&["--publish", "--offline"])).unwrap_err().contains("dry run"));
    assert!(parse_args(&args(&["--versions", "--offline"])).is_err());
    assert!(parse_args(&args(&["--publish"])).unwrap().publish);
}

// ---- index_path ----

#[test]
fn the_cargo_index_layout_and_an_empty_name() {
    assert_eq!(index_path("a").unwrap(), "1/a");
    assert_eq!(index_path("ab").unwrap(), "2/ab");
    assert_eq!(index_path("abc").unwrap(), "3/a/abc");
    assert_eq!(index_path("Paddock-Jobs").unwrap(), "pa/dd/paddock-jobs");
    assert!(index_path("").unwrap_err().contains("empty"));
}

// ---- workspace_crates, publish_order ----

fn pkg(id: &str, name: &str, deps: Value, metadata: Value) -> Value {
    json!({"id": id, "name": name, "version": "0.1.0", "publish": ["decryp7"], "metadata": metadata, "manifest_path": format!("/w/{name}/Cargo.toml"), "dependencies": deps})
}

#[test]
fn workspace_members_only_sibling_non_dev_deps_and_the_scaffold_marker() {
    let list = workspace_crates(&json!({
        "workspace_members": ["b", "a"],
        "packages": [
            pkg("b", "paddock-b", json!([{"name": "paddock-a", "kind": null}, {"name": "paddock-a", "kind": "build"}, {"name": "serde", "kind": null}]), Value::Null),
            pkg("a", "paddock-a", json!([{"name": "paddock-b", "kind": "dev"}]), json!({"paddock": {"scaffold": true}})),
            pkg("x", "outsider", json!([]), Value::Null),
        ],
    }));
    let got: Vec<_> = list
        .iter()
        .map(|c| (c.name.as_str(), c.deps.clone(), c.scaffold, c.dir.as_str()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("paddock-a", vec![], true, "/w/paddock-a"),
            ("paddock-b", vec!["paddock-a".to_string()], false, "/w/paddock-b")
        ]
    );
}

#[test]
fn a_versioned_dev_dependency_orders_like_a_normal_one_and_a_path_only_one_is_stripped() {
    let full = workspace_crates(&json!({
        "workspace_members": ["a", "t", "c"],
        "packages": [
            pkg("a", "paddock-a", json!([{"name": "paddock-t", "kind": "dev", "req": "^0.1.0"}, {"name": "paddock-c", "kind": "dev", "req": "*"}]), Value::Null),
            pkg("t", "paddock-t", json!([]), Value::Null),
            pkg("c", "paddock-c", json!([]), Value::Null),
        ],
    }));
    assert_eq!(full.iter().find(|c| c.name == "paddock-a").unwrap().deps, vec!["paddock-t"]);
    let order: Vec<_> = publish_order(&full).unwrap().into_iter().map(|c| c.name).collect();
    assert_eq!(order, ["paddock-c", "paddock-t", "paddock-a"]);
}

#[test]
fn the_workspace_hack_is_neither_a_crate_to_publish_nor_a_dependency() {
    let list = workspace_crates(&json!({
        "workspace_members": ["a", "h"],
        "packages": [pkg("a", "paddock-a", json!([{"name": WORKSPACE_HACK, "kind": null}]), Value::Null), pkg("h", WORKSPACE_HACK, json!([]), Value::Null)],
    }));
    assert_eq!(
        list.iter().map(|c| (c.name.as_str(), c.deps.len())).collect::<Vec<_>>(),
        vec![("paddock-a", 0)]
    );
}

#[test]
fn only_the_decryp7_registry_or_publish_false_passes() {
    let mut off = krate("off", &[]);
    off.publish = Some(vec![]);
    assert!(crate_problems(&[krate("ok", &[]), off]).is_empty());
    let mut io = krate("io", &[]);
    io.publish = None;
    let mut two = krate("two", &[]);
    two.publish = Some(vec!["decryp7".into(), "crates-io".into()]);
    let problems = crate_problems(&[io, two]);
    assert_eq!(problems.len(), 2);
    assert!(problems[0].starts_with("io: set publish = [\"decryp7\"]"), "{}", problems[0]);
    assert!(problems[0].ends_with("now null"));
}

#[test]
fn dependencies_come_first_ties_by_name_and_a_cycle_fails() {
    let order = publish_order(&[
        krate("updater", &["download"]),
        krate("download", &["jobs"]),
        krate("jobs", &[]),
        krate("health", &[]),
    ])
    .unwrap();
    assert_eq!(
        order.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        ["health", "jobs", "download", "updater"]
    );
    assert!(
        publish_order(&[krate("a", &["b"]), krate("b", &["a"])])
            .unwrap_err()
            .contains("dependency cycle between a, b")
    );
}

// ---- the version of the tag ----

#[test]
fn the_version_of_a_tag_is_the_workspaces_own_line_and_a_missing_one_is_said() {
    let of = |metadata: Value| shared_version(&json!({"metadata": metadata, "packages": [{"version": "9.9.9"}]}));
    assert_eq!(of(json!({"paddock": {"version": "0.3.0"}})).unwrap(), "0.3.0");
    for none in [Value::Null, json!({"paddock": {}}), json!({"paddock": {"version": 3}})] {
        let said = of(none).unwrap_err();
        assert!(
            said.contains("crates/Cargo.toml") && said.contains("[workspace.metadata.paddock]"),
            "{said}"
        );
    }
}

// ---- tag_problems (rule 9) ----

#[test]
fn ci_on_the_tag_of_this_version_passes() {
    assert!(tag_problems(&MapVars::new().with("CI", "true").with("GITHUB_REF", "refs/tags/v0.2.0"), "0.2.0").is_empty());
    assert!(
        tag_problems(
            &MapVars::new().with("GITEA_ACTIONS", "true").with("GITHUB_REF", "refs/tags/v0.2.0"),
            "0.2.0"
        )
        .is_empty()
    );
}

#[test]
fn a_workstation_a_branch_or_another_version_is_refused() {
    assert_eq!(
        tag_problems(&MapVars::new().with("GITHUB_REF", "refs/tags/v0.2.0"), "0.2.0").len(),
        1
    );
    assert_eq!(
        tag_problems(&MapVars::new().with("CI", "true").with("GITHUB_REF", "refs/heads/main"), "0.2.0").len(),
        1
    );
    assert_eq!(
        tag_problems(&MapVars::new().with("CI", "true").with("GITHUB_REF", "refs/tags/v0.1.0"), "0.2.0").len(),
        1
    );
    assert_eq!(tag_problems(&MapVars::new(), "0.2.0").len(), 2);
}

// ---- plan_rows, format_table ----

#[test]
fn decisions_with_registry_answers() {
    let mut menu = krate("menu", &[]);
    menu.scaffold = true;
    let mut off = krate("off", &[]);
    off.publish = Some(vec![]);
    let health = CrateInfo {
        version: "0.2.0".into(),
        ..krate("health", &[])
    };
    let crates = [krate("jobs", &[]), menu, off, health, krate("new", &[])];
    let published: Published = BTreeMap::from([
        ("jobs".to_string(), BTreeSet::from(["0.1.0".to_string()])),
        ("health".to_string(), BTreeSet::from(["0.1.0".to_string()])),
        ("new".to_string(), BTreeSet::new()),
    ]);
    let rows = plan_rows(&crates, Some(&published));
    let got: Vec<_> = rows.iter().map(|r| (r.name.as_str(), r.action, r.reason.as_str())).collect();
    assert_eq!(
        got,
        vec![
            ("jobs", "skip", "already published"),
            ("menu", "skip", "scaffold (held back until its work package lands)"),
            ("off", "skip", "publish = false"),
            ("health", "publish", "registry has 0.1.0"),
            ("new", "publish", "new"),
        ]
    );
}

/// On 2026-12-20 48 of 62 crates had other files than at the tag that published their number, and the dry run said "already published".
#[test]
fn a_crate_changed_under_a_published_version_is_named_with_the_tag_that_published_it() {
    struct Git;
    impl Procs for Git {
        fn run_env(&mut self, _: &str, _: &[&str], _: &std::path::Path, _: &[(&str, &str)]) -> Result<Done, String> {
            unreachable!()
        }
        fn capture(&mut self, program: &str, a: &[&str], _: &std::path::Path) -> Result<String, String> {
            assert_eq!(program, "git");
            // `same` never changed; `old` changed after v0.1.0, before v0.2.0, and kept its number; `bumped` changed with its number.
            let (same, old, bumped) = ("same", "old", "bumped");
            let at = |commit: &str| match commit {
                "v0.1.0" => [(same, "1.0.0", "s1"), (old, "1.0.0", "o1"), (bumped, "1.0.0", "b1")],
                "v0.2.0" => [(same, "1.0.0", "s1"), (old, "1.0.0", "o2"), (bumped, "1.0.0", "b1")],
                _ => [(same, "1.0.0", "s1"), (old, "1.0.0", "o2"), (bumped, "1.1.0", "b2")],
            };
            Ok(match a[0] {
                "tag" => "v0.1.0\nv0.2.0\n".into(),
                "ls-tree" => at(a[3])
                    .map(|(n, _, t)| format!("040000 tree {t}\tcrates/{n}\n100644 blob {t}\tcrates/{n}/Cargo.toml\n"))
                    .concat(),
                "grep" => at(a[5])
                    .map(|(n, v, _)| {
                        let f = format!("{}:crates/{n}/Cargo.toml", a[5]);
                        format!("{f}:[package]\n{f}:version = \"{v}\"\n{f}:version = \"9.9.9\"\n")
                    })
                    .concat(),
                other => panic!("git {other}"),
            })
        }
    }
    let row = |name: &str, version: &str, reason: &str| Row {
        name: name.into(),
        version: version.into(),
        action: "skip",
        reason: reason.into(),
    };
    let rows = [
        row("same", "1.0.0", ALREADY_PUBLISHED),
        row("old", "1.0.0", ALREADY_PUBLISHED),
        row("bumped", "1.1.0", "registry has 1.0.0"),
    ];
    let found = paddock_dev::packages::io::unbumped_crates(&mut Git, std::path::Path::new("."), &rows)
        .unwrap()
        .unwrap();
    assert_eq!(found, [(rows[1].clone(), "v0.1.0".to_string())]);
    let text = unbumped_text(Some(&found)).unwrap();
    assert!(
        text.starts_with("1 crates have other files") && text.contains("old 1.0.0 (published with v0.1.0)"),
        "{text}"
    );
    assert_eq!(unbumped_text(Some(&[])), None);
    assert!(unbumped_text(None).unwrap().starts_with("not measured"));
}

/// With the real git: the stand-in above gives its tags in the order the program expects, whatever the program asks for. `a` came up as
/// 1.0.0 with v0.9.0 and had other files at v0.10.0. By the alphabet v0.10.0 is the older one, and the change would not be seen.
#[test]
fn the_tags_are_compared_from_the_oldest_number_on() {
    let git = |dir: &Path, args: &[&str]| {
        let ran = TestCommand::new("git").args(args).current_dir(dir).output().unwrap();
        assert!(ran.status.success(), "git {args:?}: {ran:?}");
    };
    let root = tempfile::tempdir().unwrap();
    git(root.path(), &["init", "-q", "-b", "main"]);
    let release = |files: &[(&str, &str)], tag: &str| {
        for (name, text) in files {
            let file = root.path().join("crates").join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        git(root.path(), &["add", "-A"]);
        git(root.path(), &["commit", "-q", "-m", tag]);
        git(root.path(), &["tag", tag]);
    };
    // The first release had a workspace without a crate.
    release(&[("Cargo.toml", "[workspace]\n")], "v0.1.0");
    let manifest = "[package]\nname = \"a\"\nversion = \"1.0.0\"\n";
    release(&[("a/Cargo.toml", manifest), ("a/lib.rs", "// one\n")], "v0.9.0");
    release(&[("a/lib.rs", "// two\n")], "v0.10.0");
    let row = Row {
        name: "a".into(),
        version: "1.0.0".into(),
        action: "skip",
        reason: ALREADY_PUBLISHED.into(),
    };
    let ask =
        || paddock_dev::packages::io::unbumped_crates(&mut paddock_dev::packages::io::RealProcs, root.path(), std::slice::from_ref(&row));
    assert_eq!(ask(), Ok(Some(vec![(row.clone(), "v0.9.0".to_string())])));
    // The manifest can no longer be read, as in a clone that never fetched it. Git says so, leaves it out and ends well.
    let id = TestCommand::new("git")
        .args(["rev-parse", "HEAD:crates/a/Cargo.toml"])
        .current_dir(root.path())
        .output()
        .unwrap();
    let id = String::from_utf8(id.stdout).unwrap();
    std::fs::remove_file(root.path().join(".git/objects").join(&id[..2]).join(id[2..].trim())).unwrap();
    let why = ask().unwrap_err();
    assert!(why.contains("grep") && why.contains("unable to read"), "{why}");
}

/// A line that cannot be read is no crate less: the crate would count as one that was never published.
#[test]
fn an_answer_of_git_that_is_not_as_asked_is_an_error() {
    use paddock_dev::packages::rules::crate_trees;
    let trees = "040000 tree t1\tcrates/a\n";
    let good = "v1:crates/Cargo.toml:[workspace]\nv1:crates/a/Cargo.toml:version = \"1.0.0\"\n";
    let found = crate_trees(trees, good).unwrap();
    assert_eq!(found["a"], ("1.0.0".to_string(), "t1".to_string()));
    // Coloured, and with the number of the line in front of it.
    for bad in [
        "\u{1b}[35mv1:crates/a/Cargo.toml\u{1b}[m:version",
        "v1:3:crates/a/Cargo.toml:version",
        "nothing",
    ] {
        assert!(crate_trees(trees, bad).is_err(), "{bad:?}");
    }
    // Git's list has a crate that its search leaves out. A test's manifest further down is none.
    let b = "040000 tree t2\tcrates/b\n100644 blob b2\tcrates/b/Cargo.toml\n";
    let why = crate_trees(&format!("{trees}{b}"), good).unwrap_err();
    assert!(why.contains("crates/b/Cargo.toml"), "{why}");
    let of_a_test = "100644 blob b3\tcrates/a/tests/fixtures/x/Cargo.toml\n";
    assert_eq!(crate_trees(&format!("{trees}{of_a_test}"), good).unwrap().len(), 1);
}

#[test]
fn offline_and_unreachable_registries_decide_publish_with_that_reason() {
    assert_eq!(plan_rows(&[krate("jobs", &[])], None)[0].reason, "registry not asked (--offline)");
    assert_eq!(
        plan_rows(&[krate("jobs", &[])], Some(&Published::new()))[0].reason,
        "registry not reachable"
    );
}

#[test]
fn the_table_is_aligned() {
    let text = format_table(&[Row {
        name: "a".into(),
        version: "1".into(),
        action: "publish",
        reason: "new".into(),
    }]);
    assert_eq!(text, "name  version  action   reason\na     1        publish  new");
}

// ---- index, token, mask ----

#[test]
fn sparse_index_versions() {
    assert_eq!(
        index_versions("{\"name\":\"a\",\"vers\":\"0.1.0\"}\n{\"name\":\"a\",\"vers\":\"0.2.0\"}\n").unwrap(),
        BTreeSet::from(["0.1.0".to_string(), "0.2.0".to_string()])
    );
    assert!(index_versions("").unwrap().is_empty());
}

#[test]
fn the_cargo_token_precedence() {
    let t = |v: &MapVars| cargo_token(v).map(|s| s.expose().to_string());
    assert_eq!(
        t(&MapVars::new()
            .with("CARGO_REGISTRIES_DECRYP7_TOKEN", "Bearer x")
            .with("PACKAGE_AUTH", "y"))
        .as_deref(),
        Some("Bearer x")
    );
    assert_eq!(
        t(&MapVars::new().with("PACKAGE_AUTH", "dXNlcjpwdw==").with("PACKAGE_TOKEN", "t")).as_deref(),
        Some("Basic dXNlcjpwdw==")
    );
    assert_eq!(t(&MapVars::new().with("PACKAGE_TOKEN", "t")).as_deref(), Some("Bearer t"));
    assert_eq!(t(&MapVars::new()), None);
    assert_eq!(t(&MapVars::new().with("PACKAGE_TOKEN", "")), None, "an empty variable is not set");
}

#[test]
fn mask_hides_every_secret() {
    let (s1, s2) = (Secret::new("s1").unwrap(), Secret::new("s2").unwrap());
    assert_eq!(mask("a s1 b s2 s1", &[&s1, &s2]), "a *** b *** ***");
}

// ---- links ----

type Answer = (&'static str, String, Result<Reply, String>);
type Call = (String, Vec<String>, Vec<(String, String)>);

/// A server that has an answer for the calls a test names by method and whole address; any other one is not found, as on the real one.
struct FakeNet {
    calls: Vec<(String, String, Option<String>, Option<String>)>,
    answers: Vec<Answer>,
}

impl FakeNet {
    fn new(answers: impl IntoIterator<Item = Answer>) -> FakeNet {
        FakeNet {
            calls: Vec::new(),
            answers: answers.into_iter().collect(),
        }
    }

    fn answer(&self, method: &str, url: &str) -> Result<Reply, NoReply> {
        match self.answers.iter().find(|(m, u, _)| *m == method && u == url) {
            None => reply(404, ""),
            Some((_, _, Ok(r))) => reply(r.status, &r.body),
            Some((_, _, Err(why))) => Err(why.clone()),
        }
        .map_err(NoReply::None)
    }
}

/// The address of a part of the real server; the stand-in only compares it.
fn at(path: &str) -> String {
    format!("{REAL}/{path}")
}

fn releases() -> String {
    at("api/v1/repos/decryp7/paddock/releases")
}

/// Where a crate is linked to the repository.
fn link(name: &str) -> String {
    at(&format!("api/v1/packages/decryp7/cargo/{name}/-/link/paddock"))
}

/// The crate's file in the registry's index.
fn index(name: &str) -> String {
    at(&format!("api/packages/decryp7/cargo/pa/dd/{name}"))
}

impl Net for FakeNet {
    fn get(&mut self, url: &str, a: Option<&Secret>) -> Result<Reply, NoReply> {
        self.calls.push(("GET".into(), url.into(), a.map(|s| s.expose().to_string()), None));
        self.answer("GET", url)
    }
    fn post(&mut self, url: &str, a: Option<&Secret>, json: Option<&str>) -> Result<Reply, NoReply> {
        self.calls.push((
            "POST".into(),
            url.into(),
            a.map(|s| s.expose().to_string()),
            json.map(str::to_string),
        ));
        self.answer("POST", url)
    }
}

fn reply(status: u16, body: &str) -> Result<Reply, String> {
    Ok(Reply { status, body: body.into() })
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            name: "paddock-jobs".into(),
            version: "0.1.0".into(),
            action: "publish",
            reason: String::new(),
        },
        Row {
            name: "paddock-shell".into(),
            version: "0.2.0".into(),
            action: "publish",
            reason: String::new(),
        },
    ]
}

#[test]
fn the_link_url_names_the_crate_and_the_repository() {
    assert_eq!(
        link_url("paddock-jobs", LINK_REPO),
        "https://dev.decryptology.net/api/v1/packages/decryp7/cargo/paddock-jobs/-/link/paddock"
    );
}

#[test]
fn the_publish_credential_is_used_basic_auth_first_then_a_package_token_then_the_job_token() {
    let a = |v: MapVars| link_auth(&v).map(|s| s.expose().to_string());
    assert_eq!(
        a(MapVars::new().with("PACKAGE_AUTH", "dXNlcjpwdw==").with("GITEA_TOKEN", "g")).as_deref(),
        Some("Basic dXNlcjpwdw==")
    );
    assert_eq!(
        a(MapVars::new().with("PACKAGE_TOKEN", "p").with("GITEA_TOKEN", "g")).as_deref(),
        Some("token p")
    );
    assert_eq!(a(MapVars::new().with("GITEA_TOKEN", "g")).as_deref(), Some("token g"));
    assert_eq!(a(MapVars::new()), None);
}

#[test]
fn created_and_already_linked_answers_are_fine_and_every_package_gets_one_post() {
    let mut net = FakeNet::new([
        ("POST", link("paddock-jobs"), reply(201, "")),
        (
            "POST",
            link("paddock-shell"),
            reply(400, "{\"message\":\"package is already linked to a repository\"}"),
        ),
    ]);
    let (mut log, mut warn) = (Vec::new(), Vec::new());
    let res = link_packages(
        &mut net,
        &rows(),
        &MapVars::new().with("PACKAGE_AUTH", "c2VjcmV0"),
        &mut |l| log.push(l.to_string()),
        &mut |l| warn.push(l.to_string()),
    );
    assert_eq!(
        res.iter().map(|r| (r.ok, r.message.as_str())).collect::<Vec<_>>(),
        [(true, "linked"), (true, "already linked")]
    );
    assert_eq!(
        net.calls.iter().map(|c| (c.0.as_str(), c.2.as_deref())).collect::<Vec<_>>(),
        [("POST", Some("Basic c2VjcmV0")), ("POST", Some("Basic c2VjcmV0"))]
    );
    assert!(warn.is_empty());
    let mut ok204 = FakeNet::new([("POST", link("paddock-jobs"), reply(204, ""))]);
    assert!(
        link_packages(
            &mut ok204,
            &rows()[..1],
            &MapVars::new().with("GITEA_TOKEN", "t"),
            &mut |_| {},
            &mut |_| {}
        )[0]
        .ok
    );
}

#[test]
fn a_failed_link_warns_and_never_fails_and_the_warning_never_shows_the_credential() {
    let mut net = FakeNet::new([
        ("POST", link("paddock-jobs"), reply(403, "denied for c2VjcmV0")),
        ("POST", link("paddock-shell"), Err("connect ECONNREFUSED".into())),
    ]);
    let mut warn = Vec::new();
    let res = link_packages(
        &mut net,
        &rows(),
        &MapVars::new().with("PACKAGE_AUTH", "c2VjcmV0"),
        &mut |_| {},
        &mut |l| warn.push(l.to_string()),
    );
    assert_eq!(res.iter().map(|r| r.ok).collect::<Vec<_>>(), [false, false]);
    assert_eq!(warn.len(), 2);
    assert!(
        warn[0].contains("paddock-jobs was published but not linked to paddock (HTTP 403 denied for ***)"),
        "{}",
        warn[0]
    );
    assert!(warn[1].contains("ECONNREFUSED"));
    assert!(!warn.join("\n").contains("c2VjcmV0"));
}

#[test]
fn without_any_credential_each_link_is_a_warning_and_nothing_is_sent() {
    let mut net = FakeNet::new([]);
    let mut warn = Vec::new();
    let res = link_packages(&mut net, &rows(), &MapVars::new(), &mut |_| {}, &mut |l| warn.push(l.to_string()));
    assert_eq!(res.iter().map(|r| r.ok).collect::<Vec<_>>(), [false, false]);
    assert!(net.calls.is_empty());
    assert!(warn[0].contains("no PACKAGE_AUTH"));
}

// ---- registry reads, the release ----

#[test]
fn registry_reads_give_versions_404_is_new_and_an_unreachable_one_warns_or_fails_a_publish() {
    let crates = [krate("paddock-jobs", &[]), krate("paddock-new", &[]), krate("paddock-down", &[])];
    let net = || {
        FakeNet::new([
            ("GET", index("paddock-jobs"), reply(200, "{\"vers\":\"0.1.0\"}\n")),
            ("GET", index("paddock-down"), reply(503, "")),
        ])
    };
    let mut warns = Vec::new();
    let got = registry_versions(&mut net(), &crates, false, &mut |l| warns.push(l.to_string())).unwrap();
    assert_eq!(got["paddock-jobs"], BTreeSet::from(["0.1.0".to_string()]));
    assert!(got["paddock-new"].is_empty());
    assert!(!got.contains_key("paddock-down"));
    assert_eq!(
        warns,
        ["warning: cannot ask the registry about paddock-down (HTTP 503); assuming it is not published"]
    );
    let e = registry_versions(&mut net(), &crates, true, &mut |_| {}).unwrap_err();
    assert_eq!(e, "cannot ask the registry about paddock-down: HTTP 503");
}

/// The check before a `v*` tag and at it (`--versions`, tag.yml and publish.yml): one crate, published as 0.1.0 with v0.1.0.
#[test]
fn the_version_check_of_a_tag_stops_on_a_changed_crate_and_when_the_registry_gives_no_answer() {
    struct OneCrate(&'static str);
    impl Procs for OneCrate {
        fn run_env(&mut self, p: &str, _: &[&str], _: &Path, _: &[(&str, &str)]) -> Result<Done, String> {
            Err(format!("{p} runs after the check"))
        }
        fn capture(&mut self, _: &str, a: &[&str], _: &Path) -> Result<String, String> {
            let head = a.contains(&"HEAD");
            Ok(match a[0] {
                "metadata" => json!({"workspace_members": ["a"], "packages": [{"id": "a", "name": "paddock-jobs", "version": "0.1.0",
                    "publish": ["decryp7"], "dependencies": [], "manifest_path": "/r/crates/paddock-jobs/Cargo.toml"}]})
                .to_string(),
                "tag" => "v0.0.9\nv0.1.0\n".into(),
                // The oldest real tag has a crates/ folder without a crate, and git grep without a match is an error.
                "ls-tree" if a.contains(&"v0.0.9") => "100644 blob cccc\tcrates/README.md\n".into(),
                "grep" if a.contains(&"v0.0.9") && a.contains(&"crates/Cargo.toml") => "v0.0.9:crates/Cargo.toml:[workspace]\n".into(),
                "grep" if a.contains(&"v0.0.9") => return Err("git grep failed (exit status: 1)".into()),
                "ls-tree" => format!(
                    "040000 tree {}\tcrates/paddock-jobs\n100644 blob dddd\tcrates/paddock-jobs/Cargo.toml\n",
                    if head { self.0 } else { "aaaa" }
                ),
                _ => format!(
                    "{0}:crates/paddock-jobs/Cargo.toml:[package]\n{0}:crates/paddock-jobs/Cargo.toml:version = \"0.1.0\"\n",
                    if head { "HEAD" } else { "v0.1.0" }
                ),
            })
        }
    }
    let check = |tree: &'static str, status: u16| {
        let opts = parse_args(&args(&["--versions"])).unwrap();
        let mut net = FakeNet::new([("GET", index("paddock-jobs"), reply(status, "{\"vers\":\"0.1.0\"}\n"))]);
        let root = tempfile::tempdir().unwrap();
        paddock_dev::packages::run(&opts, root.path(), &MapVars::new(), &mut OneCrate(tree), &mut net, &mut |_| {})
    };
    let e = check("aaaa", 503).unwrap_err();
    assert!(e.contains("cannot ask the registry about paddock-jobs: HTTP 503"), "{e}");
    let e = check("bbbb", 200).unwrap_err();
    assert!(e.contains("paddock-jobs 0.1.0 (published with v0.1.0)"), "{e}");
    assert!(e.contains("If a tag started this run, it can't be used again"), "{e}");
    assert_eq!(check("aaaa", 200), Ok(()));
}

/// Whole runs in a repository without `ui/`: `paddock-shell` stands behind `paddock-jobs`, which it needs; both were never published.
#[test]
fn a_release_of_the_crates_needs_no_ui_folder_and_only_the_tag_of_the_shared_version_starts_it() {
    struct TwoCrates(Vec<String>);
    impl Procs for TwoCrates {
        fn capture(&mut self, program: &str, a: &[&str], _: &Path) -> Result<String, String> {
            let krate = |name: &str, deps: Value| {
                json!({"id": name, "name": name, "version": "0.1.0", "publish": ["decryp7"], "dependencies": deps,
                    "manifest_path": format!("/r/crates/{name}/Cargo.toml")})
            };
            match (program, a[0]) {
                ("cargo", "metadata") => Ok(json!({"workspace_members": ["paddock-jobs", "paddock-shell"],
                    "packages": [krate("paddock-shell", json!([{"name": "paddock-jobs", "kind": null}])), krate("paddock-jobs", json!([]))],
                    "metadata": {"paddock": {"version": "0.4.0"}}})
                .to_string()),
                ("cargo", "package") => Ok("Cargo.toml\n".into()),
                _ => Err(format!("{program} {} is not expected", a.join(" "))),
            }
        }
        fn run_env(&mut self, _: &str, a: &[&str], _: &Path, _: &[(&str, &str)]) -> Result<Done, String> {
            self.0.push(a[3].to_string());
            Ok(Done {
                code: 0,
                text: String::new(),
            })
        }
    }
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join(".gitea/workflows")).unwrap();
    std::fs::write(
        root.path().join(".gitea/workflows/ci.yml"),
        "on: [push]\njobs:\n  crates:\n    runs-on: ubuntu-latest\n    steps:\n      - working-directory: crates\n        run: |\n          cargo clippy --workspace --all-features\n          cargo nextest run --workspace --all-features\n",
    )
    .unwrap();
    let run = |flags: &[&str], git_ref: &str| {
        let vars = MapVars::new()
            .with("CI", "true")
            .with("GITHUB_REF", git_ref)
            .with("PACKAGE_AUTH", "c2VjcmV0");
        let mut net = FakeNet::new([
            ("POST", link("paddock-jobs"), reply(201, "{}")),
            ("POST", link("paddock-shell"), reply(201, "{}")),
            ("POST", releases(), reply(201, "{}")),
        ]);
        let (mut procs, mut out) = (TwoCrates(Vec::new()), Vec::new());
        let opts = parse_args(&args(flags)).unwrap();
        let ended = paddock_dev::packages::run(&opts, root.path(), &vars, &mut procs, &mut net, &mut |l| out.push(l.to_string()));
        let sent = net.calls.iter().filter(|c| c.0 == "POST").count();
        (ended, procs.0, sent, out.join("\n"))
    };
    let (ended, uploaded, sent, text) = run(&["--offline"], "refs/heads/main");
    assert_eq!((ended, uploaded.len(), sent), (Ok(()), 0, 0), "a dry run uploads nothing");
    assert!(text.contains("dry run: a tag v0.4.0 would publish 2 of 2"), "{text}");
    for wrong in ["refs/tags/v0.3.0", "refs/heads/main"] {
        let (ended, uploaded, sent, _) = run(&["--publish"], wrong);
        let said = ended.unwrap_err();
        assert!(said.contains("--publish needs the tag v0.4.0"), "{said}");
        assert_eq!((uploaded.len(), sent), (0, 0), "{wrong}");
    }
    let (ended, uploaded, sent, text) = run(&["--publish"], "refs/tags/v0.4.0");
    assert_eq!(ended, Ok(()), "{text}");
    assert_eq!(uploaded, ["paddock-jobs", "paddock-shell"], "a crate goes up after what it needs");
    assert_eq!(sent, 3, "a link for each crate, and the release");
    assert!(text.contains("created release v0.4.0"), "{text}");
}

#[test]
fn an_existing_release_is_left_alone_and_a_new_one_lists_what_was_published() {
    let vars = MapVars::new().with("GITEA_TOKEN", "g");
    let mut exists = FakeNet::new([("GET", format!("{}/tags/v0.2.0", releases()), reply(200, "{}"))]);
    let mut log = Vec::new();
    create_release(&mut exists, "0.2.0", &rows(), &vars, &mut |l| log.push(l.to_string())).unwrap();
    assert_eq!(log, ["release v0.2.0 already exists"]);
    assert_eq!(exists.calls.len(), 1);
    let mut fresh = FakeNet::new([("POST", releases(), reply(201, "{}"))]);
    create_release(&mut fresh, "0.2.0", &rows(), &vars, &mut |l| log.push(l.to_string())).unwrap();
    let post = fresh.calls.iter().find(|c| c.0 == "POST").unwrap();
    assert_eq!(post.2.as_deref(), Some("token g"));
    let body: Value = serde_json::from_str(post.3.as_deref().unwrap()).unwrap();
    assert_eq!(body["tag_name"], "v0.2.0");
    assert!(
        body["body"]
            .as_str()
            .unwrap()
            .contains("- crate `paddock-jobs` 0.1.0\n- crate `paddock-shell` 0.2.0")
    );
    let mut denied = FakeNet::new([("POST", releases(), reply(403, ""))]);
    assert!(
        create_release(&mut denied, "0.2.0", &[], &vars, &mut |_| {})
            .unwrap_err()
            .contains("create release failed: 403")
    );
}

// ---- processes ----

#[derive(Default)]
struct FakeProcs {
    seen: Vec<Call>,
    text: String,
    code: i32,
}

impl Procs for FakeProcs {
    fn capture(&mut self, p: &str, a: &[&str], _: &Path) -> Result<String, String> {
        self.seen.push((p.into(), a.iter().map(|s| s.to_string()).collect(), vec![]));
        Ok(self.text.clone())
    }
    fn run_env(&mut self, p: &str, a: &[&str], _: &Path, env: &[(&str, &str)]) -> Result<Done, String> {
        self.seen.push((
            p.into(),
            a.iter().map(|s| s.to_string()).collect(),
            env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        ));
        Ok(Done {
            code: self.code,
            text: self.text.clone(),
        })
    }
}

#[test]
fn a_crate_is_published_with_hakari_and_the_token_in_the_child_environment_only_and_masked_in_the_output() {
    let token = Secret::new("Bearer tok-123").unwrap();
    let mut procs = FakeProcs {
        text: "uploading with Bearer tok-123\n".into(),
        ..FakeProcs::default()
    };
    let mut out = Vec::new();
    publish_crate(
        &mut procs,
        &krate("paddock-jobs", &[]),
        &token,
        paddock_testkit::path::abs(["c"]).as_path(),
        &mut |l| out.push(l.to_string()),
    )
    .unwrap();
    assert_eq!(procs.seen[0].0, "cargo");
    assert_eq!(
        procs.seen[0].1,
        [
            "hakari",
            "publish",
            "-p",
            "paddock-jobs",
            "--",
            "--no-verify",
            "--registry",
            "decryp7"
        ],
        "cargo's verify build would run build scripts with the credential; the gates job of publish.yml verifies without one"
    );
    assert_eq!(
        procs.seen[0].2,
        [("CARGO_REGISTRIES_DECRYP7_TOKEN".to_string(), "Bearer tok-123".to_string())]
    );
    assert!(!out.join("\n").contains("tok-123"));
    assert_eq!(out.last().unwrap(), "published crate paddock-jobs 0.1.0");
    let mut failing = FakeProcs {
        code: 101,
        ..FakeProcs::default()
    };
    assert_eq!(
        publish_crate(
            &mut failing,
            &krate("paddock-jobs", &[]),
            &token,
            paddock_testkit::path::abs(["c"]).as_path(),
            &mut |_| {}
        )
        .unwrap_err(),
        "cargo publish paddock-jobs failed (exit 101)"
    );
}

#[test]
fn a_listing_says_what_a_crate_would_hold() {
    let mut procs = FakeProcs {
        text: "Cargo.toml\nsrc/lib.rs\n\n".into(),
        ..FakeProcs::default()
    };
    let mut out = Vec::new();
    list_crate(
        &mut procs,
        &krate("paddock-updater", &["paddock-download"]),
        paddock_testkit::path::abs(["c"]).as_path(),
        &mut |l| out.push(l.to_string()),
    )
    .unwrap();
    assert_eq!(
        out,
        [
            "\ncrate paddock-updater 0.1.0 (2 files; after paddock-download)",
            "  Cargo.toml",
            "  src/lib.rs"
        ]
    );
    assert_eq!(
        procs.seen[0].1,
        [
            "package",
            "-p",
            "paddock-updater",
            "--list",
            "--allow-dirty",
            "--registry",
            "decryp7"
        ]
    );
}

// ---- the real repository ----

fn repo() -> std::path::PathBuf {
    super::check::repo_root()
}

#[test]
fn graph_the_real_workspace_has_a_publish_order_and_only_the_family_registry() {
    let (metadata, list) = paddock_dev::packages::workspace(&mut paddock_dev::packages::io::RealProcs, &repo()).unwrap();
    let version = shared_version(&metadata).unwrap();
    assert_eq!(version.split('.').count(), 3, "the version of the next v* tag: {version}");
    assert!(crate_problems(&list).is_empty());
    let order: Vec<&str> = list.iter().map(|c| c.name.as_str()).collect();
    let pos = |n: &str| order.iter().position(|x| *x == n).unwrap();
    assert!(
        pos("paddock-testkit") < pos("paddock-proc"),
        "the kit is published before the crates whose tests use it"
    );
    assert!(order.contains(&"paddock-jobs"));
}

#[test]
fn graph_the_real_ci_model_gates_a_clippy_and_a_nextest_line_for_every_workspace_member() {
    let root = repo();
    let (_, list) = paddock_dev::packages::workspace(&mut paddock_dev::packages::io::RealProcs, &root).unwrap();
    let names: Vec<String> = list.iter().map(|c| c.name.clone()).collect();
    let lines = paddock_dev::packages::coverage_lines(&root).unwrap();
    let c = paddock_ci_config::jobs::crate_coverage(&lines, &names);
    assert!(c.gaps.is_empty(), "{:?}", c.gaps);
}

#[test]
fn the_curl_config_of_a_request_carries_the_credential_only_in_its_header_line() {
    let a = Secret::new("Basic c2VjcmV0").unwrap();
    let cfg = paddock_dev::packages::net::CurlNet::config("POST", "https://x/y", Some(&a), Some("{\"a\":1}"));
    assert!(cfg.contains("header = \"Authorization: Basic c2VjcmV0\"\n"));
    assert!(cfg.contains("request = \"POST\"\n") && cfg.contains("data-binary = \"{\\\"a\\\":1}\"\n"));
    assert!(!paddock_dev::packages::net::CurlNet::config("GET", "https://x/y", None, None).contains("Authorization"));
}

/// The phase that builds each crate from its package unpacks our own crates into cargo's home: on a person's machine that is a folder of the
/// run, with the downloads that are there already, and it is gone when cargo failed too (three folders stayed in a real home on 2026-12-20).
// windows-twin: none: the phase runs on Linux in CI and on a developer's Mac
#[cfg(unix)]
#[test]
fn a_local_run_of_the_packaged_phase_writes_nothing_to_the_home_and_leaves_no_folder() {
    let root = super::check::repo_root();
    let contract: Value = serde_json::from_str(&std::fs::read_to_string(root.join("crates/paddock.ci.json")).unwrap()).unwrap();
    let phase = contract["packaged"][0].as_str().unwrap();
    for (in_ci, exit) in [(false, "0"), (false, "101"), (true, "0")] {
        // A local run builds in the folder `./dev` names for this worktree, on the data disk, never in the system's temp folder.
        let d = tempfile::tempdir().unwrap();
        let at = |p: &str| d.path().join(p);
        for f in ["home/.cargo/registry/cache", "home/.cargo/registry/index", "temp", "bin"] {
            std::fs::create_dir_all(at(f)).unwrap();
        }
        std::fs::write(at("home/.cargo/registry/cache/here.crate"), "").unwrap();
        // The stand-in writes where cargo unpacks, and says whether it saw what was downloaded before.
        let cargo =
            "#!/bin/sh\nc=${CARGO_HOME:-$HOME/.cargo}\nmkdir -p \"$c/registry/src/ours\"\nls \"$c/registry/cache\"\nexit $STAND_IN_EXIT\n";
        paddock_testkit::exe::write_program(at("bin/cargo"), cargo).unwrap();
        let dev = "#!/bin/sh\n[ \"$*\" = 'worktree build-dir crates' ] && echo \"$HOME/../temp/of-the-worktree\"\n";
        paddock_testkit::exe::write_program(at("bin/dev"), dev).unwrap();
        let mut c = paddock_testkit::TestCommand::new("bash");
        c.args(["-c", phase])
            .current_dir(&root)
            .path_first(&at("bin"))
            .env("HOME", at("home"))
            .env("PADDOCK_DEV", at("bin/dev"))
            .env("STAND_IN_EXIT", exit)
            .env_remove("CARGO_HOME")
            .env_remove("RUNNER_TEMP")
            .env_remove("GITHUB_ACTIONS");
        if in_ci {
            c.env("GITHUB_ACTIONS", "true").env("RUNNER_TEMP", at("temp/of-the-worktree"));
        }
        let out = c.output().unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert_eq!(out.status.success(), exit == "0", "{text}");
        assert!(text.contains("here.crate"), "the downloads are there: {text}");
        // Control: in CI the container's own home is used, so the stand-in's write is seen there.
        assert_eq!(at("home/.cargo/registry/src").try_exists().unwrap(), in_ci, "{text}");
        assert_eq!(
            std::fs::read_dir(at("temp/of-the-worktree")).unwrap().count(),
            0,
            "the run's folder is gone"
        );
    }
}
