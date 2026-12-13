//! C13 (the Rust lint preset), ported from the JavaScript host (decision 371): the Rust check against the JavaScript check's answers, on
//! fixture trees (the cases of the retired `c13-rust-lints.test.mjs`) with a Paddock checkout of their own, and on every app of this tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::check::{has_node, repo_root};
use crate::ported::{hold, hold_with, js_answer_with, js_module_present, rust_answer_with, tree_of};

fn preset(f: &str) -> String {
    // A Windows checkout may hold CRLF (run 10167, job 68205: the line the test cuts out by its "\n" stayed); the check accepts both, so the
    // fixtures are made from the LF text.
    std::fs::read_to_string(repo_root().join("lint").join(f))
        .unwrap()
        .replace("\r\n", "\n")
}

/// A Paddock checkout of its own: the manifest that marks it, the two presets of this tree and `register` as `docs/gates.toml`.
fn paddock(register: &str) -> tempfile::TempDir {
    tree_of(&[
        ("templates/repo/manifest.json", "{}\n"),
        ("lint/workspace-lints.toml", &preset("workspace-lints.toml")),
        ("lint/clippy.toml", &preset("clippy.toml")),
        ("docs/gates.toml", register),
    ])
}

fn good_root() -> String {
    format!(
        "[workspace]\nmembers = [\"crates/*\"]\nexclude = [\"fuzz\"]\n\n{}\n[profile.dev]\ndebug = 1\n",
        preset("workspace-lints.toml")
    )
}

const MEMBER: &str = "[package]\nname = \"a-core\"\n\n[lints]\nworkspace = true\n";

fn good_clippy() -> String {
    preset("clippy.toml").replace(
        "use the app's process helper (paddock-proc)",
        "use pitcrew_service::process::command",
    )
}

/// The good tree's files with `over` replacing or adding; `None` removes a path.
fn files(over: &[(&str, Option<String>)]) -> Vec<(String, String)> {
    let mut f: Vec<(String, String)> = vec![
        ("Cargo.toml".into(), good_root()),
        ("clippy.toml".into(), good_clippy()),
        ("crates/a-core/Cargo.toml".into(), MEMBER.into()),
        ("fuzz/Cargo.toml".into(), "[package]\nname = \"fuzz\"\n".into()),
    ];
    for (p, t) in over {
        f.retain(|(q, _)| q != p);
        if let Some(t) = t {
            f.push((p.to_string(), t.clone()));
        }
    }
    f
}

fn tree(files: &[(String, String)]) -> tempfile::TempDir {
    let refs: Vec<(&str, &str)> = files.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    tree_of(&refs)
}

fn some(s: &str) -> Option<String> {
    Some(s.to_string())
}

#[test]
fn c13_good_the_preset_itself_reworded_reasons_extra_lints_stricter_levels_and_an_excluded_crate() {
    let p = paddock("");
    hold_with("c13-good", "C13", tree(&files(&[])).path(), p.path());
    let stricter = good_root().replace("unsafe_code = \"deny\"", "unsafe_code = \"forbid\"") + "\n[workspace.lints.clippy.extra]\n";
    let stricter = stricter.replace(
        "expect_used = \"warn\"",
        "expect_used = { level = \"deny\", priority = 1 }\ndbg_macro = \"warn\"",
    );
    let d = tree(&files(&[
        ("Cargo.toml", Some(stricter)),
        ("clippy.toml", Some(good_clippy() + "\n# own\n")),
    ]));
    hold_with("c13-stricter", "C13", d.path(), p.path());
}

#[test]
fn c13_bad_a_missing_lint_a_weaker_level_a_member_that_does_not_opt_in_and_dropped_paths() {
    let p = paddock("");
    let root = good_root()
        .replace("unwrap_used = \"warn\"\n", "")
        .replace("unsafe_code = \"deny\"", "unsafe_code = \"warn\"");
    let d = tree(&files(&[
        ("Cargo.toml", Some(root)),
        ("crates/b/Cargo.toml", some("[package]\nname = \"b\"\n")),
        ("crates/c/Cargo.toml", some("[package]\nname = \"c\"\nlints.workspace = true\n")),
        (
            "crates/d/Cargo.toml",
            some("[package]\nname = \"d\"\n\n[lints]\nworkspace = false\n"),
        ),
        ("crates/e/Cargo.toml", some("[workspace]\n[package]\nname = \"e\"\n")),
        (
            "crates/g/Cargo.toml",
            some("[package] # the crate\nname = \"g\"\n\n[lints] # opt in\nworkspace = true # yes\n"),
        ),
        (
            "clippy.toml",
            some("disallowed-methods = [\n    { path = \"std::process::Command::new\", reason = \"x\" },\n]\n"),
        ),
    ]));
    hold_with("c13-bad", "C13", d.path(), p.path());
    let unknown = good_root().replace("unsafe_code = \"deny\"", "unsafe_code = \"loud\"");
    hold_with(
        "c13-unknown-level",
        "C13",
        tree(&files(&[("Cargo.toml", Some(unknown))])).path(),
        p.path(),
    );
}

#[test]
fn c13_bad_an_app_that_drops_a_keychain_method_or_type_or_the_env_clear_ban() {
    let p = paddock("");
    let no_types = preset("clippy.toml");
    let no_types = no_types.split("\ndisallowed-types").next().unwrap().to_string();
    hold_with(
        "c13-no-types",
        "C13",
        tree(&files(&[("clippy.toml", Some(no_types))])).path(),
        p.path(),
    );
    let no_method: String = good_clippy()
        .lines()
        .filter(|l| !l.contains("security_framework::passwords::get_generic_password"))
        .collect::<Vec<_>>()
        .join("\n");
    hold_with(
        "c13-no-method",
        "C13",
        tree(&files(&[("clippy.toml", Some(no_method))])).path(),
        p.path(),
    );
    let no_clear: String = good_clippy()
        .lines()
        .filter(|l| !l.contains("std::process::Command::env_clear"))
        .collect::<Vec<_>>()
        .join("\n");
    hold_with(
        "c13-no-env-clear",
        "C13",
        tree(&files(&[("clippy.toml", Some(no_clear))])).path(),
        p.path(),
    );
    let hidden = good_clippy();
    hold_with(
        "c13-dot-clippy",
        "C13",
        tree(&files(&[("clippy.toml", None), (".clippy.toml", Some(hidden))])).path(),
        p.path(),
    );
}

#[test]
fn c13_bad_no_clippy_toml_no_workspace_manifest_and_no_lints_table() {
    let p = paddock("");
    hold_with("c13-no-clippy", "C13", tree(&files(&[("clippy.toml", None)])).path(), p.path());
    hold_with("c13-no-manifest", "C13", tree_of(&[("a.txt", "x")]).path(), p.path());
    let bare = tree(&files(&[("Cargo.toml", some("[workspace]\nmembers = []\n"))]));
    hold_with("c13-bare", "C13", bare.path(), p.path());
}

#[test]
fn c13_warns_without_a_paddock_checkout() {
    hold("c13-no-paddock", "C13", tree(&files(&[])).path());
}

#[test]
fn c13_the_workspace_is_the_one_the_contract_declares() {
    let p = paddock("");
    let ci = |cargo: Option<&str>| match cargo {
        None => "{}".to_string(),
        Some(c) => format!("{{\"cargo\":\"{c}\"}}"),
    };
    // An app without Rust: no finding, not "no workspace Cargo.toml".
    hold_with(
        "c13-no-rust",
        "C13",
        tree_of(&[("paddock.ci.json", &ci(None)), ("README.md", "x")]).path(),
        p.path(),
    );
    // An app whose workspace is src-tauri is read there, and a member that does not opt in names the file below it.
    let mut nested: Vec<(String, String)> = files(&[]).into_iter().map(|(p, t)| (format!("src-tauri/{p}"), t)).collect();
    nested.push(("paddock.ci.json".into(), ci(Some("src-tauri"))));
    hold_with("c13-src-tauri", "C13", tree(&nested).path(), p.path());
    nested.push(("src-tauri/crates/b/Cargo.toml".into(), "[package]\nname = \"b\"\n".into()));
    hold_with("c13-src-tauri-bad", "C13", tree(&nested).path(), p.path());
    // A declared Cargo workspace whose manifest is not there is still a finding.
    hold_with(
        "c13-declared-missing",
        "C13",
        tree_of(&[("paddock.ci.json", &ci(Some("src-tauri"))), ("README.md", "x")]).path(),
        p.path(),
    );
    // The spellings of the folder: "./x/", "." and a contract that is not JSON (the old reading: the root).
    let mut dotted: Vec<(String, String)> = files(&[]).into_iter().map(|(p, t)| (format!("x/{p}"), t)).collect();
    dotted.push(("paddock.ci.json".into(), ci(Some("./x/"))));
    hold_with("c13-dot-slash", "C13", tree(&dotted).path(), p.path());
    let mut broken = files(&[]);
    broken.push(("paddock.ci.json".into(), "{ not json".into()));
    hold_with("c13-broken-contract", "C13", tree(&broken).path(), p.path());
    let mut empty = files(&[]);
    empty.push(("paddock.ci.json".into(), ci(Some(""))));
    hold_with("c13-empty-cargo", "C13", tree(&empty).path(), p.path());
}

#[test]
fn c13_the_ratchet_exempts_the_members_and_clippy_paths_the_register_lists() {
    let register = "[[ratchet]]\nid = \"C13\"\napp = \"fixture\"\nnot_yet = [\"xtask\", \"examples/x\"]\nowner = \"o\"\ntarget = \"fixture-v9.0.0\"\napproved = \"user\"\n";
    let mut base = files(&[]);
    base.push(("paddock.ci.json".into(), "{\"cargo\":\".\"}".into()));
    base.push(("xtask/Cargo.toml".into(), "[package]\nname = \"xtask\"\n".into()));
    base.push(("examples/x/Cargo.toml".into(), "[package]\nname = \"x\"\n".into()));
    hold_with("c13-ratchet-exempt", "C13", tree(&base).path(), paddock(register).path());
    // Without the list the same two members fail, and a member added later is not exempt.
    hold_with("c13-ratchet-none", "C13", tree(&base).path(), paddock("").path());
    base.push(("newcrate/Cargo.toml".into(), "[package]\nname = \"newcrate\"\n".into()));
    hold_with("c13-ratchet-new", "C13", tree(&base).path(), paddock(register).path());
    // Another app's entry and another check's entry exempt nothing.
    let other = register.replace("app = \"fixture\"", "app = \"other\"");
    hold_with("c13-ratchet-other-app", "C13", tree(&base).path(), paddock(&other).path());
    let other_check = register.replace("id = \"C13\"", "id = \"C99\"");
    hold_with("c13-ratchet-other-check", "C13", tree(&base).path(), paddock(&other_check).path());

    let clippy: String = preset("clippy.toml")
        .lines()
        .filter(|l| !l.contains("std::env::temp_dir") && !l.contains("reqwest::Client::new"))
        .collect::<Vec<_>>()
        .join("\n");
    let app = files(&[("clippy.toml", Some(clippy))]);
    let reg =
        |list: &str| format!("[[ratchet]]\nid = \"C13\"\napp = \"fixture\"\nnot_yet = []\nclippy_not_yet = [{list}]\nowner = \"o\"\n");
    hold_with("c13-clippy-none", "C13", tree(&app).path(), paddock(&reg("")).path());
    hold_with(
        "c13-clippy-exempt",
        "C13",
        tree(&app).path(),
        paddock(&reg("\"std::env::temp_dir\", \"reqwest::Client::new\"")).path(),
    );
    hold_with(
        "c13-clippy-partial",
        "C13",
        tree(&app).path(),
        paddock(&reg("\"std::env::temp_dir\"")).path(),
    );
}

#[test]
fn c13_a_contract_that_is_not_an_object_or_a_preset_that_cannot_be_read_is_reported_not_crashed() {
    // Rust-only: the JavaScript check threw on these (a `null` contract, a Paddock checkout without lint/workspace-lints.toml).
    let p = paddock("");
    let mut null = files(&[]);
    null.push(("paddock.ci.json".into(), "null".into()));
    let d = tree(&null);
    let said = rust_answer_with("C13", d.path(), "fixture", p.path());
    assert!(said["findings"].as_array().unwrap().is_empty(), "{said}");
    let bare = tree_of(&[("templates/repo/manifest.json", "{}\n")]);
    let d = tree(&files(&[]));
    let said = rust_answer_with("C13", d.path(), "fixture", bare.path());
    let found = said["findings"].as_array().unwrap();
    assert_eq!(found.len(), 1, "{said}");
    assert_eq!(found[0]["file"], "lint/workspace-lints.toml");
    assert_eq!(found[0]["severity"], "error");
}

/// The check over each app of this tree as its own workflow runs it (`--app <app> --root apps/<app> --paddock .`), the same on both hosts.
#[test]
fn live_c13_every_app_of_this_tree_gets_the_javascript_answer() {
    let root = repo_root();
    let apps = ["debrief", "dyno", "pitcrew", "pitwall", "spotter"];
    for app in apps {
        let app_root = root.join("apps").join(app);
        let got = rust_answer_with("C13", &app_root, app, &root);
        assert_eq!(got["errors"], 0, "{app}: {got}");
        if js_module_present("C13") && has_node() {
            assert_eq!(
                got,
                js_answer_with("C13", &app_root, app, Some(&root)),
                "{app}: the Rust and JavaScript checks differ"
            );
        }
    }
}

/// ER-33: a member manifest the check lists but cannot read, and a register that exists but cannot be read. The JavaScript check read the
/// member as empty text (so the member was skipped, clean) and crashed on the register; the port reports "not measured" for both.
#[cfg(unix)]
#[test]
fn c13_an_unreadable_member_or_register_is_not_measured_where_the_javascript_passed_or_crashed() {
    use std::os::unix::fs::PermissionsExt;
    let p = paddock("");
    crate::ported::blind_in(
        "c13-blind-member",
        "C13",
        &tree(&files(&[])),
        "crates/a-core/Cargo.toml",
        "JS: empty text, member skipped, clean",
        Some(p.path()),
    );
    let p = paddock("");
    let register = p.path().join("docs/gates.toml");
    std::fs::set_permissions(&register, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&register).is_ok() {
        return;
    }
    let root = tree(&files(&[]));
    let mut opts = crate::ported::options("C13", root.path(), "fixture");
    opts.config = opts.config.with("paddock", serde_json::json!(p.path().display().to_string()));
    let report = paddock_dev::check::run_checks(&opts, &paddock_dev::check::registry())
        .unwrap()
        .json();
    assert!(
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["check"] == "C13" && f["outcome"] == "not-measured"),
        "an unreadable register must be not measured, got {report}"
    );
}

/// Paddock's own root: the engine leaves an apps check out of the root run (its scope, `run_checks`), so there is no error for having no
/// workspace manifest at the root; the JavaScript contract skipped C13 there.
#[test]
fn c13_paddocks_own_root_is_not_applicable() {
    let d = tree_of(&[("README.md", "x")]);
    let p = paddock("");
    let got = rust_answer_with("C13", d.path(), "paddock", p.path());
    assert_eq!(got["errors"], 0, "{got}");
    assert!(got["findings"].as_array().unwrap().is_empty(), "{got}");
}

/// The check accepts CRLF text in the manifest, the member and `clippy.toml` (a Windows checkout; ER-61: input from outside git).
#[test]
fn c13_a_good_tree_with_crlf_text_is_as_good_as_with_lf() {
    let p = paddock("");
    let crlf: Vec<(String, String)> = files(&[]).into_iter().map(|(f, t)| (f, t.replace('\n', "\r\n"))).collect();
    let d = tree(&crlf);
    let got = rust_answer_with("C13", d.path(), "fixture", p.path());
    assert_eq!(got["errors"], 0, "{got}");
}

/// ER-33: a Paddock checkout with no `docs/gates.toml`. The JavaScript check read the missing register as empty (nothing exempt), so a
/// run against a checkout that lacked it could not tell; the port reports "not measured".
#[test]
fn c13_a_paddock_checkout_without_the_register_is_not_measured_where_the_javascript_read_it_as_empty() {
    let p = tree_of(&[
        ("templates/repo/manifest.json", "{}\n"),
        ("lint/workspace-lints.toml", &preset("workspace-lints.toml")),
        ("lint/clippy.toml", &preset("clippy.toml")),
    ]);
    let root = tree(&files(&[]));
    let mut opts = crate::ported::options("C13", root.path(), "fixture");
    opts.config = opts.config.with("paddock", serde_json::json!(p.path().display().to_string()));
    let report = paddock_dev::check::run_checks(&opts, &paddock_dev::check::registry())
        .unwrap()
        .json();
    assert!(
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["check"] == "C13" && f["outcome"] == "not-measured"),
        "an absent register must be not measured, got {report}"
    );
}
