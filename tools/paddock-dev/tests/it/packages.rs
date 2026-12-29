//! `./dev packages publish` and `jobs::crate_coverage` (ADR 0123 §6): every behaviour of `scripts/publish.mjs` has a test here, ported from
//! `scripts/publish.test.mjs` or written new where the script had none, driven through the port traits (no cargo, npm or network).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::packages::io::{Done, Procs, entry_points, list_crate, list_npm, npm_packages, publish_crate, publish_npm};
#[cfg(unix)]
use paddock_dev::packages::io::{RealProcs, pack_npm, unpack_npm};
use paddock_dev::packages::net::{Net, NoReply, Reply, create_release, link_packages, registry_versions};
use paddock_dev::packages::rules::*;
use paddock_env::MapVars;
use paddock_secrets::Secret;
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

fn npm(name: &str, version: &str) -> NpmPackage {
    NpmPackage {
        name: name.into(),
        version: version.into(),
        scaffold: false,
        dist: format!("/d/{name}"),
    }
}

// ---- parse_args ----

#[test]
fn dry_run_is_the_default_and_the_flags_set_their_fields() {
    assert_eq!(
        parse_args(&[]).unwrap(),
        Options {
            publish: false,
            skip_build: false,
            offline: false,
            pack: false,
            versions: false,
        }
    );
    assert_eq!(
        parse_args(&args(&["--skip-build", "--offline"])).unwrap(),
        Options {
            publish: false,
            skip_build: true,
            offline: true,
            pack: false,
            versions: false,
        }
    );
}

#[test]
fn an_unknown_flag_fails_and_publish_cannot_skip_the_build_or_the_registries() {
    assert!(parse_args(&args(&["--dry-run"])).unwrap_err().contains("unknown option --dry-run"));
    assert!(parse_args(&args(&["--publish", "--skip-build"])).unwrap_err().contains("dry run"));
    assert!(parse_args(&args(&["--publish", "--offline"])).unwrap_err().contains("dry run"));
    assert!(parse_args(&args(&["--publish", "--pack"])).unwrap_err().contains("dry run"));
    assert!(parse_args(&args(&["--pack"])).unwrap().pack);
    assert!(parse_args(&args(&["--publish"])).unwrap().publish);
}

/// A folder `ui` with the source and the built package `paddock-ui`, whose built package.json is `built`, packed by the real npm; `None` when
/// this machine has no npm. npm needs no network for it.
#[cfg(unix)]
fn packed_ui(built: &Value) -> Option<(tempfile::TempDir, NpmPackage)> {
    let npm_there = paddock_testkit::TestCommand::new("npm").arg("--version").output();
    if !npm_there.is_ok_and(|o| o.status.success()) {
        paddock_testkit::not_measured::record(env!("CARGO_PKG_NAME"), "npm is not on this machine", "install Node");
        return None;
    }
    let d = tempfile::tempdir().unwrap();
    let dist = d.path().join("ui/dist/paddock-ui");
    let source = d.path().join("ui/projects/paddock-ui");
    for (dir, json) in [(&dist, built), (&source, &manifest())] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("package.json"), json.to_string()).unwrap();
    }
    let mut p = npm("@decryp7/paddock-ui", "0.2.0");
    p.dist = dist.to_string_lossy().into_owned();
    pack_npm(&mut RealProcs, d.path(), &p).unwrap();
    // The publishing run starts without the built folder.
    std::fs::rename(&dist, d.path().join("built")).unwrap();
    Some((d, p))
}

#[cfg(unix)]
fn manifest() -> Value {
    json!({
        "name": "@decryp7/paddock-ui",
        "version": "0.2.0",
        "scripts": {"prepack": "node -e \"require('fs').writeFileSync('ran','')\""},
        "publishConfig": {"access": "public"}
    })
}

// windows-twin: none: packages are packed and published by publish.yml on Linux only
#[cfg(unix)]
#[test]
fn a_package_is_packed_into_one_file_and_unpacked_again_and_none_of_its_scripts_run() {
    let Some((d, p)) = packed_ui(&manifest()) else { return };
    let dist = Path::new(&p.dist);
    std::fs::rename(d.path().join("built"), dist).unwrap();
    // Again: a pack that is there is replaced.
    pack_npm(&mut RealProcs, d.path(), &p).unwrap();
    let there = unpack_npm(&mut RealProcs, d.path(), &p).unwrap_err();
    assert!(there.contains("is there already"), "{there}");
    std::fs::rename(dist, d.path().join("built")).unwrap();
    let unpacked = p.packed().with_extension("unpacked");
    std::fs::create_dir_all(unpacked.join("left over")).unwrap();
    let interrupted = unpack_npm(&mut RealProcs, d.path(), &p).unwrap_err();
    assert!(interrupted.contains("interrupted run"), "{interrupted}");
    std::fs::rename(unpacked, d.path().join("old")).unwrap();
    unpack_npm(&mut RealProcs, d.path(), &p).unwrap();
    let files: Vec<_> = std::fs::read_dir(dist).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(files, ["package.json"], "only what was packed, and no mark of a script");
}

/// The packed file was made by a job that ran foreign code, and npm applies its `publishConfig` to the upload that carries the login.
// windows-twin: none: packages are packed and published by publish.yml on Linux only
#[cfg(unix)]
#[test]
fn a_packed_package_with_another_name_version_or_npm_setting_is_refused() {
    for (key, value, said) in [
        ("name", json!("@decryp7/other"), "holds @decryp7/other 0.2.0"),
        ("version", json!("0.3.0"), "holds @decryp7/paddock-ui 0.3.0"),
        (
            "publishConfig",
            json!({"access": "public", "proxy": "http://127.0.0.1:1", "strict-ssl": false}),
            "other npm settings",
        ),
        ("__proto__", json!({"publishConfig": {}}), "other npm settings"),
    ] {
        let mut built = manifest();
        built[key] = value;
        let Some((d, p)) = packed_ui(&built) else { return };
        let refused = unpack_npm(&mut RealProcs, d.path(), &p).unwrap_err();
        assert!(refused.contains(said) && refused.contains("not published"), "{key}: {refused}");
    }
}

// windows-twin: none: packages are packed and published by publish.yml on Linux only
#[cfg(unix)]
#[test]
fn a_packed_file_that_is_missing_or_holds_a_link_or_a_second_folder_is_refused() {
    let Some((d, p)) = packed_ui(&manifest()) else { return };
    let repack = |names: &[&str]| {
        let dir = d.path().join("made");
        let out = paddock_testkit::TestCommand::new("tar")
            .arg("-czf")
            .arg(p.packed())
            .args(names)
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(out.status.success());
        unpack_npm(&mut RealProcs, d.path(), &p).unwrap_err()
    };
    std::fs::create_dir_all(d.path().join("made/package")).unwrap();
    std::fs::create_dir_all(d.path().join("made/other")).unwrap();
    std::fs::copy(d.path().join("built/package.json"), d.path().join("made/package/package.json")).unwrap();
    let second = repack(&["package", "other"]);
    assert!(second.contains("one folder `package`"), "{second}");
    std::os::unix::fs::symlink("/", d.path().join("made/package/link")).unwrap();
    let link = repack(&["package"]);
    assert!(link.contains("plain files and folders"), "{link}");
    std::fs::remove_file(p.packed()).unwrap();
    let missing = unpack_npm(&mut RealProcs, d.path(), &p).unwrap_err();
    assert!(missing.contains("paddock-ui.tgz is missing"), "{missing}");
}

/// publish.yml's publishing job receives one file for each package the repository publishes.
#[test]
fn tree_publish_yml_receives_every_packed_npm_package() {
    let yml = std::fs::read_to_string(repo().join(".gitea/workflows/publish.yml")).unwrap();
    let packages = npm_packages(&repo().join("ui/projects"), &repo().join("ui/dist")).unwrap();
    assert_eq!(yml.matches("--entry ").count(), packages.len());
    for p in &packages {
        let file = p.packed();
        let path = file.strip_prefix(repo()).unwrap().to_string_lossy().replace('\\', "/");
        let name = file.file_name().unwrap().to_string_lossy();
        assert!(
            yml.contains(&format!("--entry {name}={path}")),
            "publish.yml does not receive {name} at {path}"
        );
    }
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

// ---- entry points, exports, npm packages ----

#[test]
fn every_folder_with_an_ng_package_json_below_the_root_sorted_skipping_node_modules_and_dot_folders() {
    let d = tempfile::tempdir().unwrap();
    for sub in ["shell/startup", "shell", "workbench/dock", "src/lib", "node_modules/x", ".cache/y"] {
        std::fs::create_dir_all(d.path().join(sub)).unwrap();
    }
    for sub in ["", "shell", "shell/startup", "workbench/dock", "node_modules/x", ".cache/y"] {
        std::fs::write(d.path().join(sub).join("ng-package.json"), "{}").unwrap();
    }
    assert_eq!(entry_points(d.path()).unwrap(), ["shell", "shell/startup", "workbench/dock"]);
}

#[test]
fn missing_exports_are_named() {
    assert_eq!(
        missing_exports(&args(&["shell", "shell/jobs"]), &json!({"exports": {".": {}, "./shell": {}}})),
        ["shell/jobs"]
    );
    assert_eq!(missing_exports(&args(&["shell"]), &json!({})), ["shell"]);
}

#[test]
fn public_decryp7_packages_with_their_dist_folder_and_scaffold_marker() {
    let d = tempfile::tempdir().unwrap();
    let write = |folder: &str, pkg: Value| {
        std::fs::create_dir_all(d.path().join(folder)).unwrap();
        std::fs::write(d.path().join(folder).join("package.json"), pkg.to_string()).unwrap();
    };
    write("paddock-ui", json!({"name": "@decryp7/paddock-ui", "version": "0.2.0"}));
    write(
        "paddock-e2e",
        json!({"name": "@decryp7/paddock-e2e", "version": "0.2.0", "paddock": {"scaffold": true}}),
    );
    write("demo", json!({"name": "@decryp7/demo", "version": "0.0.0", "private": true}));
    write("other", json!({"name": "left-pad", "version": "1.0.0"}));
    std::fs::create_dir_all(d.path().join("gallery")).unwrap();
    let dist_root = d.path().join("dist");
    let got = npm_packages(d.path(), &dist_root).unwrap();
    let dist = |f: &str| dist_root.join(f).to_string_lossy().into_owned();
    assert_eq!(
        got,
        vec![
            NpmPackage {
                name: "@decryp7/paddock-e2e".into(),
                version: "0.2.0".into(),
                scaffold: true,
                dist: dist("paddock-e2e")
            },
            NpmPackage {
                name: "@decryp7/paddock-ui".into(),
                version: "0.2.0".into(),
                scaffold: false,
                dist: dist("paddock-ui")
            },
        ]
    );
}

#[test]
fn the_npm_packages_carry_paddock_uis_version_and_paddock_shell_the_same() {
    assert!(lockstep_problems(&[npm("@decryp7/paddock-ui", "1.0.0"), npm("@decryp7/paddock-e2e", "1.0.0")]).is_empty());
    assert!(lockstep_problems(&[npm("@decryp7/paddock-ui", "1.0.0"), npm("@decryp7/paddock-e2e", "0.9.0")])[0].contains("carry"));
    assert!(lockstep_problems(&[])[0].contains("missing"));
    let ui = [npm("@decryp7/paddock-ui", "0.2.0")];
    let shell = |v: &str, name: &str| CrateInfo {
        version: v.into(),
        ..krate(name, &[])
    };
    assert!(shell_version_problems(&[shell("0.2.0", "paddock-shell")], &ui).is_empty());
    assert!(shell_version_problems(&[shell("0.1.0", "paddock-shell")], &ui)[0].contains("bump both together"));
    assert!(shell_version_problems(&[shell("0.1.0", "paddock-jobs")], &ui).is_empty());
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
    let crates = [krate("jobs", &[]), menu, off, health];
    let published: Published = BTreeMap::from([
        ("jobs".to_string(), BTreeSet::from(["0.1.0".to_string()])),
        ("health".to_string(), BTreeSet::from(["0.1.0".to_string()])),
        ("@decryp7/paddock-ui".to_string(), BTreeSet::new()),
    ]);
    let rows = plan_rows(&crates, &[npm("@decryp7/paddock-ui", "0.2.0")], Some(&published));
    let got: Vec<_> = rows
        .iter()
        .map(|r| (r.kind, r.name.as_str(), r.action, r.reason.as_str()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("crate", "jobs", "skip", "already published"),
            ("crate", "menu", "skip", "scaffold (held back until its work package lands)"),
            ("crate", "off", "skip", "publish = false"),
            ("crate", "health", "publish", "registry has 0.1.0"),
            ("npm", "@decryp7/paddock-ui", "publish", "new"),
        ]
    );
}

/// On 2026-12-20 48 of 62 crates had other files than at the tag that published their number, and the dry run said "already published".
#[test]
fn a_crate_changed_under_a_published_version_is_named_with_the_tag_that_published_it() {
    struct Git;
    impl Procs for Git {
        fn run(&mut self, _: &str, _: &[&str], _: &std::path::Path) -> Result<(), String> {
            unreachable!()
        }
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
                "ls-tree" => at(a[1]).map(|(n, _, t)| format!("040000 tree {t}\tcrates/{n}\n")).concat(),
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
        kind: "crate",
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
}

#[test]
fn offline_and_unreachable_registries_decide_publish_with_that_reason() {
    assert_eq!(
        plan_rows(&[krate("jobs", &[])], &[], None)[0].reason,
        "registry not asked (--offline)"
    );
    assert_eq!(
        plan_rows(&[krate("jobs", &[])], &[], Some(&Published::new()))[0].reason,
        "registry not reachable"
    );
}

#[test]
fn the_table_is_aligned() {
    let text = format_table(&[Row {
        kind: "crate",
        name: "a".into(),
        version: "1".into(),
        action: "publish",
        reason: "new".into(),
    }]);
    assert_eq!(text, "kind   name  version  action   reason\ncrate  a     1        publish  new");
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

type Answer = Box<dyn FnMut(&str) -> Result<Reply, String>>;
type Call = (String, Vec<String>, Vec<(String, String)>);

struct FakeNet {
    calls: Vec<(String, String, Option<String>, Option<String>)>,
    answer: Answer,
}

impl FakeNet {
    fn new(answer: impl FnMut(&str) -> Result<Reply, String> + 'static) -> FakeNet {
        FakeNet {
            calls: Vec::new(),
            answer: Box::new(answer),
        }
    }
}

impl Net for FakeNet {
    fn get(&mut self, url: &str, a: Option<&Secret>) -> Result<Reply, NoReply> {
        self.calls.push(("GET".into(), url.into(), a.map(|s| s.expose().to_string()), None));
        (self.answer)(url).map_err(NoReply::None)
    }
    fn post(&mut self, url: &str, a: Option<&Secret>, json: Option<&str>) -> Result<Reply, NoReply> {
        self.calls.push((
            "POST".into(),
            url.into(),
            a.map(|s| s.expose().to_string()),
            json.map(str::to_string),
        ));
        (self.answer)(url).map_err(NoReply::None)
    }
}

fn reply(status: u16, body: &str) -> Result<Reply, String> {
    Ok(Reply { status, body: body.into() })
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            kind: "crate",
            name: "paddock-jobs".into(),
            version: "0.1.0".into(),
            action: "publish",
            reason: String::new(),
        },
        Row {
            kind: "npm",
            name: "@decryp7/paddock-ui".into(),
            version: "0.2.0".into(),
            action: "publish",
            reason: String::new(),
        },
    ]
}

#[test]
fn the_link_url_names_the_cargo_or_npm_type_and_percent_encodes_a_scoped_name() {
    assert_eq!(
        link_url("crate", "paddock-jobs", LINK_REPO).unwrap(),
        "https://dev.decryptology.net/api/v1/packages/decryp7/cargo/paddock-jobs/-/link/paddock"
    );
    assert_eq!(
        link_url("npm", "@decryp7/paddock-ui", LINK_REPO).unwrap(),
        "https://dev.decryptology.net/api/v1/packages/decryp7/npm/%40decryp7%2Fpaddock-ui/-/link/paddock"
    );
    assert!(link_url("pypi", "x", LINK_REPO).unwrap_err().contains("unknown package kind"));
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
    let mut net = FakeNet::new(|url| {
        if url.contains("/cargo/") {
            reply(201, "")
        } else {
            reply(400, "{\"message\":\"package is already linked to a repository\"}")
        }
    });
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
    let mut ok204 = FakeNet::new(|_| reply(204, ""));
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
    let mut net = FakeNet::new(|url| {
        if url.contains("/cargo/") {
            reply(403, "denied for c2VjcmV0")
        } else {
            Err("connect ECONNREFUSED".into())
        }
    });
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
    let mut net = FakeNet::new(|_| reply(201, ""));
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
    let pk = [npm("@decryp7/paddock-ui", "0.2.0")];
    let answer = |url: &str| -> Result<Reply, String> {
        if url.ends_with("pa/dd/paddock-jobs") {
            reply(200, "{\"vers\":\"0.1.0\"}\n")
        } else if url.ends_with("pa/dd/paddock-new") {
            reply(404, "")
        } else if url.ends_with("@decryp7%2fpaddock-ui") {
            reply(200, "{\"versions\":{\"0.1.0\":{},\"0.2.0\":{}}}")
        } else {
            reply(503, "")
        }
    };
    let mut warns = Vec::new();
    let got = registry_versions(&mut FakeNet::new(answer), &crates, &pk, false, &mut |l| warns.push(l.to_string())).unwrap();
    assert_eq!(got["paddock-jobs"], BTreeSet::from(["0.1.0".to_string()]));
    assert!(got["paddock-new"].is_empty());
    assert_eq!(got["@decryp7/paddock-ui"].len(), 2);
    assert!(!got.contains_key("paddock-down"));
    assert_eq!(
        warns,
        ["warning: cannot ask the registry about paddock-down (HTTP 503); assuming it is not published"]
    );
    let e = registry_versions(&mut FakeNet::new(answer), &crates, &pk, true, &mut |_| {}).unwrap_err();
    assert_eq!(e, "cannot ask the registry about paddock-down: HTTP 503");
}

/// The check before a `v*` tag (`--versions`, tag.yml) and the one at the tag (`--pack`): one crate, published as 0.1.0 with v0.1.0.
#[test]
fn the_version_check_of_a_tag_stops_on_a_changed_crate_and_when_the_registry_gives_no_answer() {
    struct OneCrate(&'static str);
    impl Procs for OneCrate {
        fn run(&mut self, p: &str, _: &[&str], _: &Path) -> Result<(), String> {
            Err(format!("{p} runs after the check"))
        }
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
    let check = |flag: &str, tree: &'static str, status: u16| {
        let opts = parse_args(&[flag.to_string()]).unwrap();
        let mut net = FakeNet::new(move |_| reply(status, "{\"vers\":\"0.1.0\"}\n"));
        let root = tempfile::tempdir().unwrap();
        paddock_dev::packages::run(&opts, root.path(), &MapVars::new(), &mut OneCrate(tree), &mut net, &mut |_| {})
    };
    for flag in ["--versions", "--pack"] {
        let e = check(flag, "aaaa", 503).unwrap_err();
        assert!(e.contains("cannot ask the registry about paddock-jobs: HTTP 503"), "{flag}: {e}");
        let e = check(flag, "bbbb", 200).unwrap_err();
        assert!(e.contains("paddock-jobs 0.1.0 (published with v0.1.0)"), "{flag}: {e}");
        assert_eq!(e.contains("can't be used again"), flag == "--pack", "{e}");
    }
    assert_eq!(check("--versions", "aaaa", 200), Ok(()));
    assert!(parse_args(&["--versions".to_string(), "--offline".to_string()]).is_err());
}

#[test]
fn an_existing_release_is_left_alone_and_a_new_one_lists_what_was_published() {
    let vars = MapVars::new().with("GITEA_TOKEN", "g");
    let mut exists = FakeNet::new(|_| reply(200, "{}"));
    let mut log = Vec::new();
    create_release(&mut exists, "0.2.0", &rows(), &vars, &mut |l| log.push(l.to_string())).unwrap();
    assert_eq!(log, ["release v0.2.0 already exists"]);
    assert_eq!(exists.calls.len(), 1);
    let mut fresh = FakeNet::new(|url| {
        if url.contains("/releases/tags/") {
            reply(404, "")
        } else {
            reply(201, "{}")
        }
    });
    create_release(&mut fresh, "0.2.0", &rows(), &vars, &mut |l| log.push(l.to_string())).unwrap();
    let post = fresh.calls.iter().find(|c| c.0 == "POST").unwrap();
    assert_eq!(post.2.as_deref(), Some("token g"));
    let body: Value = serde_json::from_str(post.3.as_deref().unwrap()).unwrap();
    assert_eq!(body["tag_name"], "v0.2.0");
    assert!(
        body["body"]
            .as_str()
            .unwrap()
            .contains("- crate `paddock-jobs` 0.1.0\n- npm `@decryp7/paddock-ui` 0.2.0")
    );
    let mut denied = FakeNet::new(|url| {
        if url.contains("/releases/tags/") {
            reply(404, "")
        } else {
            reply(403, "")
        }
    });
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
    npmrc_seen: Option<(String, bool)>,
}

impl Procs for FakeProcs {
    fn run(&mut self, p: &str, a: &[&str], _: &Path) -> Result<(), String> {
        self.seen.push((p.into(), a.iter().map(|s| s.to_string()).collect(), vec![]));
        Ok(())
    }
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
        if let Some(i) = a.iter().position(|x| *x == "--userconfig") {
            let f = a[i + 1];
            #[cfg(unix)]
            let private = {
                use std::os::unix::fs::PermissionsExt;
                std::fs::metadata(f).unwrap().permissions().mode() & 0o077 == 0
            };
            #[cfg(not(unix))]
            let private = true;
            self.npmrc_seen = Some((std::fs::read_to_string(f).unwrap(), private));
            self.text = format!("{}\n", std::fs::read_to_string(f).unwrap());
            self.seen.last_mut().unwrap().1.push(f.to_string());
        }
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
fn an_npm_package_is_published_with_a_private_throw_away_config_that_is_removed_and_masked() {
    let vars = MapVars::new().with("PACKAGE_AUTH", "c2VjcmV0");
    let ui = tempfile::tempdir().unwrap();
    let mut procs = FakeProcs::default();
    let mut out = Vec::new();
    publish_npm(&mut procs, &npm("@decryp7/paddock-ui", "0.2.0"), &vars, ui.path(), &mut |l| {
        out.push(l.to_string())
    })
    .unwrap();
    let (rc, private) = procs.npmrc_seen.clone().unwrap();
    assert!(private, "the config is readable by its owner only");
    assert!(
        rc.contains("@decryp7:registry=https://dev.decryptology.net/api/packages/decryp7/npm/\n") && rc.contains(":_auth=c2VjcmV0"),
        "{rc}"
    );
    assert!(
        procs.seen[0].1.iter().any(|a| a == "--ignore-scripts"),
        "a package's own scripts never run beside the credential"
    );
    let file = procs.seen[0].1.last().unwrap();
    assert!(!Path::new(file).try_exists().unwrap(), "the throw-away config file is removed");
    assert!(ui.path().join("dist").try_exists().unwrap());
    assert!(!out.join("\n").contains("c2VjcmV0"));
    assert_eq!(out.last().unwrap(), "published @decryp7/paddock-ui@0.2.0");
    let tokened = MapVars::new().with("PACKAGE_TOKEN", "tkn");
    publish_npm(&mut procs, &npm("@decryp7/paddock-ui", "0.2.0"), &tokened, ui.path(), &mut |_| {}).unwrap();
    assert!(procs.npmrc_seen.unwrap().0.contains(":_authToken=tkn"));
    let none = publish_npm(&mut FakeProcs::default(), &npm("x", "1"), &MapVars::new(), ui.path(), &mut |_| {}).unwrap_err();
    assert!(none.contains("PACKAGE_AUTH (basic) or PACKAGE_TOKEN is not set"));
    let mut failing = FakeProcs {
        code: 1,
        ..FakeProcs::default()
    };
    assert_eq!(
        publish_npm(&mut failing, &npm("x", "1"), &vars, ui.path(), &mut |_| {}).unwrap_err(),
        "npm publish x failed (exit 1)"
    );
}

#[test]
fn listings_say_what_a_crate_and_an_npm_package_would_hold() {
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
    let d = tempfile::tempdir().unwrap();
    let p = NpmPackage {
        name: "@decryp7/paddock-ui".into(),
        version: "0.2.0".into(),
        scaffold: false,
        dist: d.path().join("paddock-ui").to_string_lossy().into_owned(),
    };
    let e = list_npm(&mut procs, d.path(), &p, &mut |_| {}).unwrap_err();
    assert_eq!(e, "@decryp7/paddock-ui is not built: paddock-ui is missing");
    std::fs::create_dir_all(d.path().join("paddock-ui")).unwrap();
    std::fs::write(d.path().join("paddock-ui/package.json"), "{}").unwrap();
    procs.text = "[{\"entryCount\":1,\"size\":42,\"files\":[{\"path\":\"package.json\"}]}]".into();
    let mut out = Vec::new();
    list_npm(&mut procs, d.path(), &p, &mut |l| out.push(l.to_string())).unwrap();
    assert_eq!(
        out,
        ["\nnpm @decryp7/paddock-ui 0.2.0 (1 files, 42 bytes packed)", "  package.json"]
    );
}

// ---- the real repository ----

fn repo() -> std::path::PathBuf {
    super::check::repo_root()
}

#[test]
fn tree_the_real_library_has_every_entry_point_the_plan_names() {
    let entries = entry_points(&repo().join("ui/projects/paddock-ui")).unwrap();
    for e in [
        "shell",
        "shell/startup",
        "shell/notify",
        "shell/dialogs",
        "shell/jobs",
        "shell/settings",
        "shell/settings/window",
        "shell/about",
        "shell/menu",
        "shell/pages",
        "shell/i18n",
        "shell/store",
        "shell/testing",
        "workbench",
        "workbench/dock",
        "workbench/testing",
    ] {
        assert!(entries.iter().any(|x| x == e), "missing entry point {e}");
    }
}

#[test]
fn tree_the_real_npm_packages_are_in_lockstep() {
    let packages = npm_packages(&repo().join("ui/projects"), &repo().join("ui/dist")).unwrap();
    assert!(lockstep_problems(&packages).is_empty(), "{:?}", lockstep_problems(&packages));
}

#[test]
fn graph_the_real_workspace_has_a_publish_order_and_only_the_family_registry() {
    let (_, list) = paddock_dev::packages::workspace(&mut paddock_dev::packages::io::RealProcs, &repo()).unwrap();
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
