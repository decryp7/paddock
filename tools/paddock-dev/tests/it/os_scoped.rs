//! OS-scoped tests (`hostTests`, docs/research/2026-11-22-os-scoped-tests.md, user decision 2026-11-22; ADR 0117 §7, WP-6), on the real
//! contracts and the real sources. The placement is derived from the code and the contracts hold only exceptions: conformance C155
//! finds nothing on this tree; the derived placement holds the cases that made the old import rule (`ci_setup_rust` imports
//! `local_sccache`, `ci_run` imports `pre_push::exec`) and a package with OS code; each exception that takes an OS away goes red when
//! it is new (ER-46) or contradicts the code (ER-33). The Linux leg is never scoped: what leaves a host leg still runs there.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::check::{RunOptions, registry, run_checks};
use paddock_dev::host_tests::{LINUX, read};
use paddock_dev::os_placement::{DiskBulk, RustcLex, derive, workspaces};
use serde_json::Value;
use std::path::{Path, PathBuf};

#[path = "../support/own_tests.rs"]
mod own_tests;

fn root() -> PathBuf {
    crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

/// The sources and contracts C155 reads, copied into a scratch tree: `.rs`, `Cargo.toml` and `paddock.ci.json` files of the folders
/// that declare `hostTests`, without build output.
fn copy_tree(from: &Path, to: &Path, rel: &str) {
    for e in std::fs::read_dir(from.join(rel)).unwrap().flatten() {
        let name = e.file_name().into_string().unwrap();
        let sub = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        let ty = e.file_type().unwrap();
        if ty.is_dir() {
            if ["target", "node_modules", ".git", "dist", ".angular", "fixtures", "golden"].contains(&name.as_str()) {
                continue;
            }
            copy_tree(from, to, &sub);
        } else if ty.is_file() && (name.ends_with(".rs") || name == "Cargo.toml" || name == "paddock.ci.json") {
            let dest = to.join(&sub);
            std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
            std::fs::copy(e.path(), dest).unwrap();
        }
    }
}

fn scratch() -> tempfile::TempDir {
    scratch_of(&["crates", "apps", "tools/paddock-dev"])
}

/// [`scratch`] with only the workspaces `tops`: a test about one contract copies and derives that workspace alone. Each C155 run
/// derives every workspace it finds, and the five runs of the register test over all three tops took 31.5 s at a load of about 25
/// (2026-11-23) and were stopped at 120 s at a load of 50; `crates` alone is about a third of the files (docs/benchmarks.md
/// "paddock-dev tests under load").
fn scratch_of(tops: &[&str]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let root = root();
    for top in tops {
        copy_tree(&root, d.path(), top);
    }
    d
}

/// [`scratch_of`] of `crates` as a repository whose one commit is also `origin/main` (the merge base of the branch the test then makes).
/// Not a `git_fixture` template: the copy is the live tree's `crates` folder, far over the template size limit and different at every
/// commit, so it is copied per test (that is the cost the comment of [`scratch_of`] measures); the base is four starts, written once.
fn committed_scratch() -> tempfile::TempDir {
    let d = scratch_of(&["crates"]);
    git(d.path(), &["init", "-q", "-b", "work"]);
    git(d.path(), &["add", "-A"]);
    git(d.path(), &["commit", "-q", "-m", "chore: base"]);
    git(d.path(), &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    d
}

fn run(root: &Path) -> (Vec<(String, String)>, usize) {
    run_with(root, Some("origin/main"))
}

fn run_with(root: &Path, base_ref: Option<&str>) -> (Vec<(String, String)>, usize) {
    let opts = RunOptions {
        root: root.to_path_buf(),
        config: paddock_dev::check::config::Config::bare("paddock"),
        scope: None,
        only: Some(vec!["C155".into()]),
        files: None,
        today: "2026-11-22".into(),
        base_ref: base_ref.map(str::to_string),
        ci: Some(false),
        main_run: false,
    };
    let r = run_checks(&opts, &registry()).unwrap();
    let probes = r.runs.iter().map(|x| x.record.probes).sum();
    (r.findings.iter().map(|f| (f.file.clone(), f.message.clone())).collect(), probes)
}

/// C155 at `stage`: each finding's file, message and whether it fails the run.
fn run_at(root: &Path, stage: paddock_approvals::Stage) -> Vec<(String, String, bool)> {
    let opts = RunOptions {
        root: root.to_path_buf(),
        config: paddock_dev::check::config::Config::bare("paddock"),
        scope: None,
        only: Some(vec!["C155".into()]),
        files: None,
        today: "2026-11-22".into(),
        base_ref: Some("origin/main".into()),
        ci: Some(false),
        main_run: false,
    };
    let r = paddock_dev::check::run_checks_at(&opts, &registry(), stage).unwrap();
    r.findings
        .iter()
        .map(|f| {
            (
                f.file.clone(),
                f.message.clone(),
                f.severity == paddock_dev::check::finding::Severity::Error,
            )
        })
        .collect()
}

fn edit_contract(root: &Path, rel: &str, f: impl Fn(&mut Value)) {
    let path = root.join(rel);
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    f(&mut v);
    std::fs::write(path, serde_json::to_string_pretty(&v).unwrap()).unwrap();
}

/// `git <args>` in `dir` as a throwaway committer (no hook, no signing, no global config).
fn git(dir: &Path, args: &[&str]) {
    let out = paddock_proc::command("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn tracked(root: &Path) -> Vec<String> {
    let out = paddock_proc::command("git").args(["ls-files"]).current_dir(root).output().unwrap();
    String::from_utf8(out.stdout).unwrap().lines().map(str::to_string).collect()
}

fn real_files() -> (PathBuf, Vec<String>) {
    let root = root();
    let files = tracked(&root);
    (root, files)
}

#[test]
fn tree_the_real_tree_has_no_exception_that_contradicts_the_code_and_the_check_read_many_files() {
    let d = scratch();
    let (findings, probes) = run(d.path());
    assert!(findings.is_empty(), "C155 on the real tree:\n{findings:#?}");
    assert!(
        probes > 1500,
        "a check that read almost nothing proves nothing (ER-33): {probes} source files"
    );
}

#[test]
fn tree_the_derived_placement_holds_the_packages_and_modules_the_hand_lists_named() {
    let (root, files) = real_files();
    let bulk = DiskBulk(root.clone());
    let crates = derive("crates", &files, &bulk).unwrap();
    for p in ["paddock-proc", "paddock-env", "paddock-service"] {
        assert!(crates.derived.packages.contains(p), "{p} has OS code: {:?}", crates.why.get(p));
    }
    assert!(
        crates.derived.known_packages.len() > crates.derived.packages.len(),
        "some crates are portable"
    );
    assert!(
        !crates.derived.modules.is_empty() || crates.derived.known_modules.is_empty(),
        "crates are judged by package"
    );
    let dev = derive("tools/paddock-dev", &files, &bulk).unwrap();
    assert!(dev.derived.packages.len() <= 1, "paddock-dev is judged by module, not by package");
    // The two cases that made the old import rule: a host module calls these, so their tests run where the caller's do.
    for m in ["local_sccache::", "pre_push::exec::"] {
        assert!(dev.derived.modules.contains(m), "{m}: {:?}", dev.why.get(m));
    }
    // Planner modules have no OS code and no host caller: Linux only.
    for m in ["audit::judge::", "check::c131::"] {
        assert!(
            dev.derived.known_modules.contains(m) && !dev.derived.modules.contains(m),
            "{m} is portable: {:?}",
            dev.why.get(m)
        );
    }
}

#[test]
fn tree_a_module_that_a_host_module_calls_is_derived_and_a_pure_one_nobody_calls_is_not() {
    let d = scratch();
    let src = d.path().join("tools/paddock-dev/src");
    std::fs::write(src.join("zz_callee.rs"), "pub fn f() {}\n").unwrap();
    std::fs::write(src.join("zz_pure.rs"), "pub fn g() {}\n").unwrap();
    std::fs::write(
        src.join("zz_host.rs"),
        "use crate::zz_callee::f;\n#[cfg(windows)]\nfn w() { f(); }\n",
    )
    .unwrap();
    let files = tracked_plus(
        d.path(),
        &[
            "tools/paddock-dev/src/zz_callee.rs",
            "tools/paddock-dev/src/zz_pure.rs",
            "tools/paddock-dev/src/zz_host.rs",
        ],
    );
    let with = derive("tools/paddock-dev", &files, &DiskBulk(d.path().to_path_buf())).unwrap();
    assert!(with.derived.modules.contains("zz_host::") && with.derived.modules.contains("zz_callee::"));
    assert!(with.derived.known_modules.contains("zz_pure::") && !with.derived.modules.contains("zz_pure::"));
    // Positive control: without the import line the callee is portable again.
    std::fs::write(src.join("zz_host.rs"), "#[cfg(windows)]\nfn w() {}\n").unwrap();
    let without = derive("tools/paddock-dev", &files, &DiskBulk(d.path().to_path_buf())).unwrap();
    assert!(without.derived.modules.contains("zz_host::") && !without.derived.modules.contains("zz_callee::"));
}

/// The real tree's tracked files plus new ones of the scratch tree (the scratch is not a checkout).
fn tracked_plus(scratch: &Path, extra: &[&str]) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    fn walk(base: &Path, rel: &str, out: &mut Vec<String>) {
        for e in std::fs::read_dir(base.join(rel)).unwrap().flatten() {
            let name = e.file_name().into_string().unwrap();
            let sub = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            if e.file_type().unwrap().is_dir() {
                walk(base, &sub, out);
            } else {
                out.push(sub);
            }
        }
    }
    walk(scratch, "", &mut files);
    for x in extra {
        assert!(files.iter().any(|f| f == x), "{x} is in the scratch tree");
    }
    files
}

#[test]
fn tree_a_new_package_with_an_os_cfg_is_derived_and_without_it_is_not() {
    let d = scratch();
    let dir = d.path().join("crates/zz-new");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"zz-new\"\n").unwrap();
    std::fs::write(dir.join("src/lib.rs"), "#[cfg(windows)]\nfn w() {}\n").unwrap();
    let files = tracked_plus(d.path(), &["crates/zz-new/src/lib.rs"]);
    let with = derive("crates", &files, &DiskBulk(d.path().to_path_buf())).unwrap();
    assert!(with.derived.packages.contains("zz-new"));
    std::fs::write(dir.join("src/lib.rs"), "fn w() {}\n").unwrap();
    let without = derive("crates", &files, &DiskBulk(d.path().to_path_buf())).unwrap();
    assert!(without.derived.known_packages.contains("zz-new") && !without.derived.packages.contains("zz-new"));
}

#[test]
fn an_app_with_code_for_one_system_is_tested_on_that_system() {
    let (root, files) = real_files();
    let p = derive("apps/pitwall", &files, &DiskBulk(root.clone())).unwrap();
    assert!(
        p.derived.packages.contains("pitwall-app"),
        "the app has OS code: {:?}",
        p.why.get("pitwall-app")
    );
    let v: Value = serde_json::from_str(&std::fs::read_to_string(root.join("apps/pitwall/paddock.ci.json")).unwrap()).unwrap();
    let h = read(&v, "apps/pitwall/paddock.ci.json", &p.derived).unwrap().unwrap();
    for package in ["pitwall-app", "pitwall-server"] {
        assert!(h.scope("windows-latest").packages.contains(&package.to_string()), "{package}");
    }
}

#[test]
fn tree_a_skip_over_a_module_with_os_code_goes_red_and_a_skip_over_pure_logic_does_not() {
    let d = scratch_of(&["crates"]);
    std::fs::write(d.path().join("crates/paddock-proc/src/zz_probe.rs"), "#[cfg(windows)]\nfn w() {}\n").unwrap();
    std::fs::write(d.path().join("crates/paddock-proc/src/zz_pure.rs"), "fn p() {}\n").unwrap();
    // Windows code in a file whose module is not its file name.
    let brings_in = "#[path = \"zz_odd.rs\"]\nmod cases;\n";
    std::fs::write(d.path().join("crates/paddock-proc/src/zz_even.rs"), brings_in).unwrap();
    std::fs::write(d.path().join("crates/paddock-proc/src/zz_odd.rs"), "#[cfg(windows)]\nfn w() {}\n").unwrap();
    let skip = |modules: &[&str]| {
        let m: Vec<Value> = modules.iter().map(|m| Value::from(*m)).collect();
        edit_contract(d.path(), "crates/paddock.ci.json", |v| {
            let list = v["hostTests"]["skip"].as_array_mut().unwrap();
            list.retain(|e| e["name"] != "paddock-proc");
            list.push(serde_json::json!({"name": "paddock-proc", "modules": m, "reason": "a module the control claims is pure"}));
        });
    };
    skip(&["zz_pure::"]);
    let (findings, _) = run(d.path());
    assert!(findings.is_empty(), "{findings:#?}");
    for (module, file) in [("zz_probe::", "zz_probe.rs"), ("zz_even::cases::", "zz_odd.rs")] {
        skip(&[module]);
        let (findings, _) = run(d.path());
        let said = |(f, m): &(String, String)| f.ends_with(file) && m.contains("[skipped-os-code]") && m.contains(module);
        assert!(findings.iter().any(said), "{module}: {findings:#?}");
    }
    // Then nobody can say which modules the skip keeps, and each file says why.
    let unknown = |text: &str, file: &str| {
        std::fs::write(d.path().join("crates/paddock-proc/src/zz_even.rs"), text).unwrap();
        let (findings, _) = run(d.path());
        let said = |(_, m): &(String, String)| m.contains("for `paddock-proc` is not known") && m.contains(file);
        assert!(findings.iter().any(said), "{text}: {findings:#?}");
    };
    skip(&["zz_pure::"]);
    unknown(
        "fn f() { #[path = \"zz_odd.rs\"] mod cases; }\n",
        "zz_even.rs: it has a `#[path]` in a macro",
    );
    unknown("#[path = \"zz_even.rs\"]\nmod cases;\n", "lines lead back to");
}

#[test]
fn tree_a_stale_and_a_redundant_exception_go_red() {
    let d = scratch_of(&["crates"]);
    edit_contract(d.path(), "crates/paddock.ci.json", |v| {
        let add = serde_json::json!([
            {"name": "paddock-no-such-crate", "reason": "a typo the control makes"},
            {"name": "paddock-proc", "reason": "already derived from its code"}
        ]);
        v["hostTests"]["add"] = add;
    });
    let (findings, _) = run(d.path());
    assert!(
        findings
            .iter()
            .any(|(_, m)| m.contains("[stale-entry]") && m.contains("paddock-no-such-crate")),
        "{findings:#?}"
    );
    assert!(
        findings
            .iter()
            .any(|(_, m)| m.contains("[redundant-exception]") && m.contains("`paddock-proc`")),
        "{findings:#?}"
    );
}

#[test]
fn tree_a_new_skip_or_only_entry_is_an_os_removal_that_needs_the_user_and_an_add_is_free() {
    let d = committed_scratch();
    let root = d.path();
    // An add that is no removal: the code does not mark it, so it is an exception that is free, and no finding is about removal.
    edit_contract(root, "crates/paddock.ci.json", |v| {
        v["hostTests"]["add"] = serde_json::json!([{"name": "paddock-names", "reason": "a control for the free direction"}]);
    });
    git(root, &["commit", "-qam", "chore: an add"]);
    let (findings, _) = run(root);
    assert!(!findings.iter().any(|(_, m)| m.contains("[os-removal]")), "{findings:#?}");
    // A new `only`: it takes Windows away from a package the code puts there.
    edit_contract(root, "crates/paddock.ci.json", |v| {
        v["hostTests"]["only"] =
            serde_json::json!([{"os": "macos-latest", "name": "paddock-proc", "reason": "a control for the unsafe direction"}]);
    });
    git(root, &["commit", "-qam", "chore: an only"]);
    let (findings, _) = run(root);
    assert!(
        findings
            .iter()
            .any(|(f, m)| f == "crates/paddock.ci.json" && m.contains("[os-removal]") && m.contains("1 `skip`, `only` or `fullRun` entry")),
        "{findings:#?}"
    );
    // The user's approval, recorded where the check reads it (docs/os-removals.toml): the entry is no finding any more, but the
    // register is itself a shrink-only list (ER-46): an approval the merge base's register lacks is growth, one unwaivable finding.
    let approve = |by: &str| {
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(
            root.join("docs/os-removals.toml"),
            format!(
                "version = 1\n[[approved]]\ncontract = \"crates/paddock.ci.json\"\nby = \"{by}\"\ndate = \"2026-11-23\"\nwhy = \"a control\"\nentries = [\"only macos-latest paddock-proc\"]\n"
            ),
        )
        .unwrap();
    };
    approve("user");
    git(root, &["add", "docs/os-removals.toml"]);
    git(root, &["commit", "-qm", "chore: the user approves the removal"]);
    let (findings, _) = run(root);
    assert!(
        !findings
            .iter()
            .any(|(f, m)| f == "crates/paddock.ci.json" && m.contains("[os-removal]")),
        "{findings:#?}"
    );
    assert!(
        findings.iter().any(|(f, m)| f == "docs/os-removals.toml"
            && m.contains("[os-removal]")
            && m.contains("register of approvals grew")
            && m.contains("1 approval")),
        "an approval added on a branch is growth of the register: {findings:#?}"
    );
    // A new entry still needs the user: another `only` is a finding of its own.
    edit_contract(root, "crates/paddock.ci.json", |v| {
        v["hostTests"]["only"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"os": "macos-latest", "name": "paddock-env", "reason": "a second control for the unsafe direction"}));
    });
    git(root, &["commit", "-qam", "chore: a second only"]);
    let (findings, _) = run(root);
    assert!(
        findings
            .iter()
            .any(|(_, m)| m.contains("[os-removal]") && m.contains("1 `skip`, `only` or `fullRun` entry")),
        "{findings:#?}"
    );
    // An approval that is not the user's approves nothing, and says so.
    approve("coordinator");
    git(root, &["commit", "-qam", "chore: a coordinator approval"]);
    let (findings, _) = run(root);
    assert!(
        findings
            .iter()
            .any(|(_, m)| m.contains("[os-removal]") && m.contains("2 `skip`, `only` or `fullRun` entries")),
        "{findings:#?}"
    );
    assert!(
        findings.iter().any(|(f, m)| f == "docs/os-removals.toml" && m.contains("user")),
        "{findings:#?}"
    );
}

/// The register's second half (ER-46): an approval the branch adds for an entry the merge base already covers is stale, so the register
/// only shrinks; an approval the merge base's own register carries is spent, never stale for the tree that inherits it (decision 811).
/// Its own test, so neither half runs more than five C155 runs (each derives the placement of the copied tree).
#[test]
fn tree_an_approval_the_merge_base_already_covers_is_stale_but_an_inherited_one_is_not() {
    let d = committed_scratch();
    let root = d.path();
    edit_contract(root, "crates/paddock.ci.json", |v| {
        v["hostTests"]["only"] =
            serde_json::json!([{"os": "macos-latest", "name": "paddock-proc", "reason": "a control for the unsafe direction"}]);
    });
    git(root, &["commit", "-qam", "chore: an only"]);
    // The entry has landed (main holds the contract); the branch now adds an approval for it: nothing grew, and the approval is stale.
    git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::write(
        root.join("docs/os-removals.toml"),
        "version = 1\n[[approved]]\ncontract = \"crates/paddock.ci.json\"\nby = \"user\"\ndate = \"2026-11-23\"\nwhy = \"a control\"\nentries = [\"only macos-latest paddock-proc\"]\n",
    )
    .unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "chore: an approved only"]);
    let (findings, _) = run(root);
    assert!(
        findings
            .iter()
            .any(|(f, m)| f == "docs/os-removals.toml" && m.contains("stale approval") && m.contains("only macos-latest paddock-proc")),
        "an approval the branch adds for what the merge base already covers is stale: {findings:#?}"
    );
    // The branch lands (main holds the contract and the register): the approval is spent and the tree that inherits it has no finding.
    git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(root, &["commit", "-q", "--allow-empty", "-m", "chore: after landing"]);
    let (findings, _) = run(root);
    assert!(
        !findings.iter().any(|(_, m)| m.contains("stale approval")),
        "an approval the merge base's register carries is spent, not stale: {findings:#?}"
    );
    assert!(
        !findings
            .iter()
            .any(|(_, m)| m.contains("grew") || m.contains("`skip`, `only` or `fullRun` entr")),
        "{findings:#?}"
    );
    // Main's register is no text, or in a form that nobody knows: which approvals were there is not known, so the run is refused, and none is
    // called stale.
    let register = root.join("docs/os-removals.toml");
    let text = std::fs::read_to_string(&register).unwrap();
    let odd = [
        (format!("other = 1\n{text}").into_bytes(), "unknown key"),
        ([text.as_bytes(), b"# \xff\n"].concat(), "it is not UTF-8"),
    ];
    for (bytes, why) in odd {
        std::fs::write(&register, bytes).unwrap();
        git(root, &["commit", "-qam", "chore: another form"]);
        git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        std::fs::write(&register, &text).unwrap();
        git(root, &["commit", "-qam", "chore: the form that is known"]);
        let (findings, _) = run(root);
        assert!(
            findings
                .iter()
                .any(|(f, m)| f == "docs/os-removals.toml" && m.contains("not measured: which approvals") && m.contains(why)),
            "{findings:#?}"
        );
        assert!(!findings.iter().any(|(_, m)| m.contains("stale approval")), "{findings:#?}");
    }
}

#[test]
fn tree_every_declared_scope_is_unscoped_on_linux_and_scoped_on_the_hosts() {
    let (root, files) = real_files();
    let bulk = DiskBulk(root.clone());
    let mut declared = 0;
    for (ws, contract) in workspaces(&files) {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(root.join(&contract)).unwrap()).unwrap();
        if v.get("hostTests").is_none() {
            continue;
        }
        let p = derive(&ws, &files, &bulk).unwrap();
        let h = read(&v, &contract, &p.derived)
            .unwrap()
            .unwrap_or_else(|| panic!("{ws} declares hostTests and has OS code"));
        declared += 1;
        let linux = h.scope(LINUX);
        assert!(linux.packages.is_empty() && linux.filter.is_empty(), "{ws}: Linux runs everything");
        for os in ["windows-latest", "macos-latest"] {
            let s = h.scope(os);
            assert!(!s.packages.is_empty() || !s.filter.is_empty(), "{ws} on {os} is scoped");
        }
    }
    assert_eq!(declared, 7);
}

/// Decision 114 (user, 2026-11-27; ER-52): paddock-dev's Windows and macOS legs run only the OS-specific tests; the OS-independent areas
/// (pure logic: the merge check, the CI run readers, the planner's model and readers) run on Linux only, which stays unscoped. A module
/// of those areas that holds OS code itself (`merge_check::git` spawns git) stays on every
/// host (a test module touching OS-specific code stays on all OSes).
#[test]
fn tree_the_paddock_dev_host_legs_leave_out_the_os_independent_areas_and_linux_runs_everything() {
    let (root, files) = real_files();
    let contract = "tools/paddock-dev/paddock.ci.json";
    let v: Value = serde_json::from_str(&std::fs::read_to_string(root.join(contract)).unwrap()).unwrap();
    let p = derive("tools/paddock-dev", &files, &DiskBulk(root.clone())).unwrap();
    let h = read(&v, contract, &p.derived).unwrap().unwrap();
    let linux = h.scope(LINUX);
    assert!(linux.packages.is_empty() && linux.filter.is_empty(), "Linux runs every test");
    let independent = [
        "merge_check::",
        "ci_runs::",
        "ci_runs::verdict::",
        "plan_graph::",
        "plan_repo::",
        "plan_since::",
        "plan_gitea::",
        "run_scope::",
        "repo_model::hash::",
    ];
    // Code that holds OS behaviour itself, or that only a Mac runs, stays where it is.
    // The last six were taken for pure logic until roadmap 2074: they start programs, or find and write files, in the jobs of each host.
    let os_specific = [
        "git::",
        "local_sccache::",
        "pre_push::exec::",
        "build_jobs::",
        "ci_run::",
        "ci_runs::job_record::",
        "ci_runs::results_adapt::",
        "ci_runs::results_find::",
        "ci_runs::step::",
    ];
    for os in ["windows-latest", "macos-latest"] {
        let on = h.module_prefixes(os);
        for m in independent {
            assert!(!on.iter().any(|l| l == m), "{os} must not run the OS-independent {m}: {on:?}");
        }
        for m in os_specific {
            assert!(on.iter().any(|l| l == m), "{os} still runs the OS-specific {m}");
        }
    }
    assert!(h.module_prefixes("macos-latest").iter().any(|l| l == "check_ids::"));
    assert!(!h.module_prefixes("windows-latest").iter().any(|l| l == "check_ids::"));
}

/// A full run by day that leaves tests out on one host takes that system away from them, so it needs the user as `skip` and `only` do, and
/// an approval holds only for the groups it names (roadmap 2074).
#[test]
fn tree_a_full_run_that_leaves_tests_out_needs_the_user_for_exactly_the_groups_that_come_back() {
    let d = scratch_of(&["tools/paddock-dev"]);
    let root = d.path();
    let contract = "tools/paddock-dev/paddock.ci.json";
    let full_run = |add: &[&str]| {
        edit_contract(root, contract, |v| {
            v["hostTests"]["fullRun"] = serde_json::json!({"os": "windows-latest", "add": add, "reason": "a control for the full run"});
        });
    };
    edit_contract(root, contract, |v| {
        v["hostTests"].as_object_mut().unwrap().remove("fullRun");
    });
    git(root, &["init", "-q", "-b", "work"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "chore: base"]);
    git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::write(
        root.join("docs/os-removals.toml"),
        "version = 1\n[[approved]]\ncontract = \"tools/paddock-dev/paddock.ci.json\"\nby = \"user\"\ndate = \"2026-11-23\"\nwhy = \"a control\"\nentries = [\"full windows-latest, and also next:: runs::\"]\n",
    )
    .unwrap();
    full_run(&["runs::", "next::"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "chore: the approved full run"]);
    let of_contract = || -> Vec<String> {
        let (findings, _) = run(root);
        findings.into_iter().filter(|(f, _)| f == contract).map(|(_, m)| m).collect()
    };
    assert_eq!(of_contract(), Vec::<String>::new());
    // A group more that comes back needs nobody, and the approval is not stale by it.
    full_run(&["runs::", "next::", "overview::"]);
    git(root, &["commit", "-qam", "chore: more comes back"]);
    let (findings, _) = run(root);
    assert!(!findings.iter().any(|(f, m)| f == contract || m.contains("stale")), "{findings:#?}");
    // The same after it has landed: main holds three groups and the approval of two, and a branch without a change is right at every stage.
    git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(root, &["commit", "-q", "--allow-empty", "-m", "chore: after the landing"]);
    for stage in [paddock_approvals::Stage::BranchPush, paddock_approvals::Stage::Landing] {
        let found = run_at(root, stage);
        assert!(
            !found.iter().any(|(f, m, _)| f == contract || m.contains("stale")),
            "{stage:?}: {found:#?}"
        );
    }
    // One group less, and a name that no module has.
    full_run(&["runs::", "no_such_module::"]);
    git(root, &["commit", "-qam", "chore: another full run"]);
    let found = of_contract();
    assert!(
        found
            .iter()
            .any(|m| m.contains("[os-removal]") && m.contains("1 `skip`, `only` or `fullRun` entry")),
        "{found:#?}"
    );
    assert!(
        found.iter().any(|m| m.contains("[stale-entry]") && m.contains("no_such_module::")),
        "{found:#?}"
    );
}

/// The register's growth is approved by the user's line in docs/gates.toml (ER-46): count and digest of exactly the added approvals.
/// No line, or a line that names other additions, leaves the finding; a matching line clears it. The digest is computed here by its
/// definition (SHA-256 of the sorted keys joined by a newline), an oracle independent of the check's code.
#[test]
fn tree_a_register_growth_is_cleared_only_by_the_users_gates_line_that_names_exactly_those_approvals() {
    use sha2::{Digest, Sha256};
    let d = committed_scratch();
    let root = d.path();
    edit_contract(root, "crates/paddock.ci.json", |v| {
        v["hostTests"]["only"] =
            serde_json::json!([{"os": "macos-latest", "name": "paddock-proc", "reason": "a control for the unsafe direction"}]);
    });
    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::write(
        root.join("docs/os-removals.toml"),
        "version = 1\n[[approved]]\ncontract = \"crates/paddock.ci.json\"\nby = \"user\"\ndate = \"2026-11-23\"\nwhy = \"a control\"\nentries = [\"only macos-latest paddock-proc\"]\n",
    )
    .unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "chore: an approved only"]);
    let grew = |findings: &[(String, String)]| {
        findings
            .iter()
            .any(|(f, m)| f == "docs/os-removals.toml" && m.contains("register of approvals grew"))
    };
    let (findings, _) = run(root);
    assert!(grew(&findings), "no approval of the growth: {findings:#?}");
    let line = |count: usize, digest: &str, by: &str| {
        format!(
            "version = 1\n[[register_growth]]\ncheck = \"C155\"\nby = \"{by}\"\ndate = \"2026-11-27\"\ncount = {count}\ndigest = \"{digest}\"\n"
        )
    };
    let digest: String = Sha256::digest("crates/paddock.ci.json only macos-latest paddock-proc".as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    // Another content (or another count): the approval names additions the user did not see.
    let other = Sha256::digest("crates/paddock.ci.json only macos-latest paddock-env".as_bytes());
    let other: String = other.iter().map(|b| format!("{b:02x}")).collect();
    std::fs::write(root.join("docs/gates.toml"), line(1, &other, "user")).unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "chore: a gates line for other additions"]);
    let (findings, _) = run(root);
    assert!(grew(&findings), "a digest of other additions approves nothing: {findings:#?}");
    std::fs::write(root.join("docs/gates.toml"), line(1, &digest, "coordinator")).unwrap();
    git(root, &["commit", "-qam", "chore: a gates line that is not the user's"]);
    let (findings, _) = run(root);
    assert!(grew(&findings), "a line that is not the user's approves nothing: {findings:#?}");
    // The user's line that matches.
    std::fs::write(root.join("docs/gates.toml"), line(1, &digest, "user")).unwrap();
    git(root, &["commit", "-qam", "chore: the user's gates line"]);
    let (findings, _) = run(root);
    assert!(!grew(&findings), "a matching line approves the growth: {findings:#?}");
}

/// The stage policy on the real C155 (user decision 2026-11-27): a removal the branch adds without the user's approval is a warning at
/// a branch push and an error in a trial and at landing; an approval the merge base already covers is a warning on a branch and
/// an error at landing, which `./dev land` clears (this broke train y's trials: its 16 approvals went stale when the member landed).
#[test]
fn tree_stage_decides_whether_a_missing_or_stale_os_removal_approval_fails() {
    use paddock_approvals::Stage;
    let d = committed_scratch();
    let root = d.path();
    edit_contract(root, "crates/paddock.ci.json", |v| {
        v["hostTests"]["only"] =
            serde_json::json!([{"os": "macos-latest", "name": "paddock-proc", "reason": "a control for the unsafe direction"}]);
    });
    git(root, &["commit", "-qam", "chore: an only without approval"]);
    let removal = |stage| -> Vec<bool> {
        run_at(root, stage)
            .into_iter()
            .filter(|(_, m, _)| m.contains("`skip`, `only` or `fullRun` entry"))
            .map(|(_, _, error)| error)
            .collect()
    };
    assert_eq!(removal(Stage::BranchPush), [false], "a push may carry it: a warning");
    assert_eq!(removal(Stage::Trial), [true], "a trial refuses it");
    assert_eq!(removal(Stage::Landing), [true], "landing refuses it");
    // The entry lands; the branch then adds its approval, which the merge base's entry already covers: stale.
    git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::write(
        root.join("docs/os-removals.toml"),
        "version = 1\n[[approved]]\ncontract = \"crates/paddock.ci.json\"\nby = \"user\"\ndate = \"2026-11-23\"\nwhy = \"a control\"\nentries = [\"only macos-latest paddock-proc\"]\n",
    )
    .unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "chore: the user's approval"]);
    let stale = |stage| -> Vec<bool> {
        run_at(root, stage)
            .into_iter()
            .filter(|(f, m, _)| f == "docs/os-removals.toml" && m.contains("stale approval"))
            .map(|(_, _, error)| error)
            .collect()
    };
    assert_eq!(stale(Stage::BranchPush), [false]);
    assert_eq!(stale(Stage::Trial), [false]);
    assert_eq!(stale(Stage::Landing), [true], "an error at landing");
    // Once it has landed it is the merge base's own approval: spent, not stale, at every stage.
    git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(root, &["commit", "-q", "--allow-empty", "-m", "chore: after landing"]);
    for stage in [Stage::BranchPush, Stage::Trial, Stage::Landing] {
        assert!(stale(stage).is_empty(), "{stage:?}");
    }
}

/// An inherited approval is silent only while the contract still has the entry it approves: when the branch removes the entry, the
/// approval is stale at landing (it would otherwise stay on main and approve the same removal coming back, with no user).
#[test]
fn tree_an_inherited_os_removal_approval_is_stale_when_the_branch_removes_its_entry() {
    use paddock_approvals::Stage;
    let d = scratch_of(&["crates"]);
    let root = d.path();
    git(root, &["init", "-q", "-b", "work"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "chore: base"]);
    edit_contract(root, "crates/paddock.ci.json", |v| {
        v["hostTests"]["only"] =
            serde_json::json!([{"os": "macos-latest", "name": "paddock-proc", "reason": "a control for the unsafe direction"}]);
    });
    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::write(
        root.join("docs/os-removals.toml"),
        "version = 1\n[[approved]]\ncontract = \"crates/paddock.ci.json\"\nby = \"user\"\ndate = \"2026-11-23\"\nwhy = \"a control\"\nentries = [\"only macos-latest paddock-proc\"]\n",
    )
    .unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "chore: an approved only (landed)"]);
    git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    // The branch removes only the entry; main keeps the entry and its approval.
    edit_contract(root, "crates/paddock.ci.json", |v| {
        v["hostTests"]["only"] = serde_json::json!([]);
    });
    git(root, &["commit", "-qam", "chore: the branch drops the only entry"]);
    let stale: Vec<bool> = run_at(root, Stage::Landing)
        .into_iter()
        .filter(|(f, m, _)| f == "docs/os-removals.toml" && m.contains("stale approval"))
        .map(|(_, _, error)| error)
        .collect();
    assert_eq!(
        stale,
        [true],
        "the approval of an entry the contract no longer has is stale at landing"
    );
}

/// The integration tests; `host_tests` asks the same for those of the tool's own modules.
#[test]
fn every_test_of_this_program_stands_in_the_file_that_the_graph_names_for_it() {
    let (gone, all) = own_tests::out_of_place("tests");
    assert!(all > 500, "the list of the tests holds only {all}");
    assert!(
        gone.is_empty(),
        "{} of {all} tests have another name than the graph gives their file: {gone:#?}",
        gone.len()
    );
}
