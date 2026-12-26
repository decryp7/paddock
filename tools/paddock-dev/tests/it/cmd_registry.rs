//! The `./dev` command registry (user decision 417): a command is a module of `src/cmd/`, and nothing lists the commands by hand.
//! `cmd_scan` writes each group's enum from the file names; these tests check it on temporary folders, check that no hand-written
//! `Subcommand` enum is left in `cli.rs` or `src/cmd/` (the file two branches add a command to at once), and that the check sees one.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_dev::check::lists::region_files;
use paddock_dev::cmd_scan::{
    Kind, all_sources, command_name, declared_order, entries, group_source, hand_listed, mods_source, variant, with_region,
};
use std::path::{Path, PathBuf};

fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn tree(files: &[&str]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for f in files {
        let p = d.path().join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "").unwrap();
    }
    d
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if paddock_testkit::path::is_dir(&p) {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn a_new_file_is_a_new_command_and_nothing_else_is_edited() {
    let d = tree(&[
        "a_b.rs",
        "z.rs",
        "self_.rs",
        "flatten_host.rs",
        "grp/mod.rs",
        "grp/x.rs",
        "plain/readme.txt",
    ]);
    let list = entries(d.path()).unwrap();
    let names: Vec<(&str, &str, Kind)> = list.iter().map(|e| (e.module.as_str(), e.name.as_str(), e.kind)).collect();
    assert_eq!(
        names,
        vec![
            ("a_b", "a-b", Kind::Leaf),
            ("grp", "grp", Kind::Group),
            ("flatten_host", "host", Kind::Flatten),
            ("self_", "self", Kind::Leaf),
            ("z", "z", Kind::Leaf),
        ],
        "a folder without a mod.rs is not a command, and the order is by command name"
    );
    let text = group_source(d.path(), "Command").unwrap();
    for needle in [
        "#[command(name = \"a-b\")]\n    ABCmd(a_b::Args),",
        "#[command(name = \"self\")]\n    SelfCmd(self_::Args),",
        "#[command(flatten)]\n    HostCmd(flatten_host::Steps),",
        "#[command(name = \"grp\")]\n    GrpCmd(grp::Args),",
        "Command::SelfCmd(a) => self_::run(a, io),",
    ] {
        assert!(text.contains(needle), "the source lacks {needle:?}:\n{text}");
    }
    // A fifth file shows up with no other edit: the positive control that the scan reads the folder.
    std::fs::write(d.path().join("new_one.rs"), "").unwrap();
    assert!(group_source(d.path(), "Command").unwrap().contains("new_one::Args"));
}

#[test]
fn names_and_variants_follow_the_file_name() {
    assert_eq!(command_name("s3_guard"), "s3-guard");
    assert_eq!(command_name("gen_"), "gen");
    assert_eq!(variant("s3_guard"), "S3GuardCmd");
    assert_eq!(variant("self_"), "SelfCmd");
}

#[test]
fn every_group_folder_of_the_real_tree_gets_a_source() {
    let all = all_sources(&src().join("cmd")).unwrap();
    let files: Vec<&str> = all.iter().map(|(f, _)| f.as_str()).collect();
    for expected in [
        "cmd_registry.rs",
        "cmd_ci.rs",
        "cmd_ci_slot.rs",
        "cmd_merge.rs",
        "cmd_check.rs",
        "cmd_gates.rs",
    ] {
        assert!(files.contains(&expected), "no source for {expected}: {files:?}");
    }
    let top = &all.iter().find(|(f, _)| f == "cmd_registry.rs").unwrap().1;
    assert!(top.contains("pub(crate) enum Command"), "{top}");
}

#[test]
fn no_subcommand_enum_is_written_by_hand_in_cli_or_the_command_modules() {
    // Positive control (ER-33): the check sees a hand-written list, in each spelling.
    assert_eq!(hand_listed("fn a() {}\n#[derive(Subcommand)]\nenum X {}\n"), vec![2]);
    assert_eq!(hand_listed("#[derive(Debug, clap::Subcommand)]\nenum X {}\n"), vec![1]);
    assert!(hand_listed("// #[derive(Subcommand)]\n#[derive(clap::Args)]\nstruct A {}\n").is_empty());
    let mut files = vec![src().join("cli.rs")];
    rust_files(&src().join("cmd"), &mut files);
    assert!(files.len() > 50, "the probe sees only {} files", files.len());
    let bad: Vec<String> = files
        .iter()
        .filter_map(|f| {
            let lines = hand_listed(&std::fs::read_to_string(f).unwrap());
            (!lines.is_empty()).then(|| format!("{}:{:?}", f.display(), lines))
        })
        .collect();
    assert!(
        bad.is_empty(),
        "a command group is a folder of command modules written into an enum by build.rs; do not write a Subcommand enum by hand in {bad:?}"
    );
}

#[test]
fn a_new_module_file_is_a_mod_line_with_no_list_edited() {
    let d = tree(&[
        "lib.rs",
        "main.rs",
        "zeta.rs",
        "alpha.rs",
        "folder/mod.rs",
        "folder/inner.rs",
        "plain/readme.txt",
        "test_sleeper.rs",
    ]);
    let text = mods_source(d.path(), "pub", &["lib", "main", "test_sleeper", "cli"]).unwrap();
    let lines: Vec<&str> = text.lines().filter(|l| l.starts_with("pub mod")).collect();
    assert_eq!(lines, ["pub mod alpha;", "pub mod folder;", "pub mod zeta;"], "{text}");
    std::fs::write(d.path().join("beta.rs"), "").unwrap();
    assert!(mods_source(d.path(), "", &["lib", "main"]).unwrap().contains("\nmod beta;\n"));
    assert!(
        !text.contains("mod split;"),
        "a file with a folder of submodules is declared by its root by hand:\n{text}"
    );
}

/// The files of src/ and tests/it/ are the modules: every one is declared by a committed `mod` line, so none can be left out of the build
/// and rustfmt walks every one. The committed regions equal what the scan writes (`./dev check lists` rewrites them).
#[test]
fn the_committed_mod_regions_equal_what_the_scan_writes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let regions = region_files(root).unwrap();
    let paths: Vec<&str> = regions.iter().map(|(p, _)| p.as_str()).collect();
    for p in [
        "src/lib.rs",
        "tests/it/main.rs",
        "src/cmd/mod.rs",
        "src/cmd/ci/mod.rs",
        "src/cmd/ci/slot/mod.rs",
    ] {
        assert!(paths.contains(&p), "no region for {p}: {paths:?}");
    }
    for (path, lines) in &regions {
        let have = std::fs::read_to_string(root.join(path)).unwrap();
        assert_eq!(
            with_region(&have, lines).unwrap(),
            have,
            "{path}: the generated-mods region is stale: run `./dev check lists`"
        );
    }
    let lib = &regions.iter().find(|(p, _)| p == "src/lib.rs").unwrap().1;
    for m in ["pub mod cmd;", "pub mod ci_runs;", "pub mod check;"] {
        assert!(lib.contains(m), "{m} missing:\n{lib}");
    }
    let it = &regions.iter().find(|(p, _)| p == "tests/it/main.rs").unwrap().1;
    for m in ["mod cmd_registry;", "mod check_c123;", "mod append_merge;"] {
        assert!(it.contains(m), "{m} missing:\n{it}");
    }
}

/// Positive control (ER-33): a stale region is seen, a missing or repeated marker is an error, and the lines outside are kept.
#[test]
fn a_region_is_rewritten_between_its_markers_and_a_stale_one_differs() {
    let text = "a\n// generated-mods:begin (x)\nmod old;\n// generated-mods:end\nb\n";
    let new = with_region(text, "mod new;\n").unwrap();
    assert_eq!(new, "a\n// generated-mods:begin (x)\nmod new;\n// generated-mods:end\nb\n");
    assert_ne!(new, text, "the stale region must differ from the rewritten one");
    assert!(with_region("no markers\n", "mod a;\n").is_err());
    assert!(with_region(&format!("{text}{text}"), "mod a;\n").is_err());
}

/// The module tree is declared by `mod` lines, never by an `include!` of a generated file: rustfmt follows `mod` declarations only, so a
/// module reachable through `include!` alone is never formatted and the fmt row passes it blind (ER-33; 94 files of src/cmd). The
/// generated group sources hold no `mod` line, and no `include!` brings in a `*_mods.rs` list.
#[test]
fn no_module_is_declared_only_through_an_include() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (name, text) in all_sources(&root.join("src/cmd")).unwrap() {
        assert!(!has_mod_line(&text), "{name} declares modules through an include:\n{text}");
    }
    let mut files = vec![root.join("src/lib.rs"), root.join("tests/it/main.rs")];
    rust_files(&root.join("src/cmd"), &mut files);
    assert!(files.len() > 100, "the probe sees only {} files", files.len());
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(
            !text.contains("_mods.rs\""),
            "{}: a module list is included, not declared",
            f.display()
        );
    }
    // Positive control: the probe sees a declaration in a generated text.
    assert!(has_mod_line("#[path = \"/x/a.rs\"]\nmod a;\n"));
    assert!(has_mod_line("pub mod a;\n"));
    assert!(!has_mod_line("pub(crate) enum Sub { A }\n// mod a;\n"));
}

fn has_mod_line(text: &str) -> bool {
    text.lines().any(|l| {
        let l = l.trim_start();
        l.starts_with("mod ") || l.starts_with("pub mod ") || l.starts_with("#[path")
    })
}

/// What rustfmt visits from `entry` (its own parser, `-v`), with `--check`'s verdict: `(visited files, check passed)`.
#[allow(clippy::disallowed_methods)] // a test starts the pinned toolchain's rustfmt in a folder it owns (ER-14: no user data)
fn rustfmt_walk(dir: &Path, entries: &[&str]) -> (Vec<PathBuf>, bool) {
    let mut cmd = std::process::Command::new("rustfmt");
    cmd.args(["--edition", "2024", "--check", "-v"]).args(entries).current_dir(dir);
    let out = cmd.output().expect("rustfmt starts");
    let text = String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout);
    let seen = text
        .lines()
        .filter_map(|l| l.strip_prefix("Formatting "))
        .map(PathBuf::from)
        .collect();
    (seen, out.status.success())
}

/// The `.rs` files under `root/src` (but `test_sleeper.rs`) that rustfmt, started in `root` from `entries`, never visits, relative to
/// `root`. Both sides are compared resolved ([`paddock_env::winpath::real`]): rustfmt names each file by its canonical path (through a
/// link, the target; on Windows the spelling `canonicalize` gives), never by the spelling `root` was given in.
fn missed_by_rustfmt(root: &Path, entries: &[&str]) -> Vec<String> {
    let real = |p: &Path| paddock_env::winpath::real(p).unwrap_or_else(|e| panic!("{} cannot be resolved: {e}", p.display()));
    let root = real(root);
    let (seen, _) = rustfmt_walk(&root, entries);
    let seen: std::collections::BTreeSet<PathBuf> = seen.iter().map(|p| real(&root.join(p))).collect();
    let mut all = Vec::new();
    rust_files(&root.join("src"), &mut all);
    all.retain(|p| !p.ends_with("test_sleeper.rs"));
    all.iter()
        .map(|p| real(p))
        .filter(|p| !seen.contains(p))
        .map(|p| p.strip_prefix(&root).unwrap().display().to_string())
        .collect()
}

/// A crate whose folder is reached through a link is walked in full: rustfmt names each file it visits by its real path, so the
/// comparison must not depend on how the crate's folder is spelled (nightly 10759, Windows: every file of `src` was reported missed,
/// because the spelling there differs from rustfmt's).
#[cfg(unix)]
#[test]
fn a_crate_reached_through_a_link_is_walked_in_full() {
    let d = tempfile::tempdir().unwrap();
    let real = d.path().join("real");
    std::fs::create_dir_all(real.join("src")).unwrap();
    std::fs::write(real.join("src/lib.rs"), "mod a;\n").unwrap();
    std::fs::write(real.join("src/a.rs"), "pub fn a() {}\n").unwrap();
    let link = d.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert_eq!(missed_by_rustfmt(&link, &["src/lib.rs"]), Vec::<String>::new());
    // Positive control: a file no `mod` names is reported.
    std::fs::write(real.join("src/orphan.rs"), "pub fn o() {}\n").unwrap();
    assert_eq!(
        missed_by_rustfmt(&link, &["src/lib.rs"]),
        vec![Path::new("src").join("orphan.rs").display().to_string()]
    );
}

/// The fmt row is not blind to `src/cmd`: rustfmt, started from the crate's entry files, visits every file under `src/cmd`, `src/` and
/// `tests/it/`. Positive controls (ER-33): in a temporary crate a module declared by `mod` is visited and its unformatted text fails
/// `--check`, and one reachable only through `include!` is not visited (the blindness this test exists to catch).
#[test]
fn rustfmt_walks_every_module_and_an_unformatted_one_fails() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("lib.rs"), "mod seen;\ninclude!(\"hidden_decl.rs\");\n").unwrap();
    std::fs::write(d.path().join("hidden_decl.rs"), "mod hidden;\n").unwrap();
    std::fs::write(d.path().join("seen.rs"), "fn   a( ) { }\n").unwrap();
    std::fs::write(d.path().join("hidden.rs"), "fn   b( ) { }\n").unwrap();
    let (seen, ok) = rustfmt_walk(d.path(), &["lib.rs"]);
    assert!(!ok, "an unformatted module under `mod` must fail --check");
    assert!(seen.iter().any(|p| p.ends_with("seen.rs")), "{seen:?}");
    assert!(
        !seen.iter().any(|p| p.ends_with("hidden.rs")),
        "rustfmt reads an include!d `mod`: the control no longer shows the blindness: {seen:?}"
    );

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut cmd_files = Vec::new();
    rust_files(&root.join("src/cmd"), &mut cmd_files);
    assert!(cmd_files.len() > 100);
    let missed = missed_by_rustfmt(root, &["src/lib.rs", "src/main.rs", "tests/it/main.rs"]);
    assert!(
        missed.is_empty(),
        "rustfmt never reads these files (declared only through an include!?): {missed:?}"
    );
}

#[test]
fn every_source_and_test_file_of_the_real_tree_is_listed() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let lib = mods_source(&root.join("src"), "pub", &["lib", "main", "test_sleeper", "cli"]).unwrap();
    for m in ["pub mod cmd;", "pub mod ci_runs;", "pub mod check;"] {
        assert!(lib.contains(m), "{m} missing:\n{lib}");
    }
    let it = mods_source(&root.join("tests/it"), "", &["main"]).unwrap();
    for m in ["mod cmd_registry;", "mod check_c123;", "mod append_merge;"] {
        assert!(it.contains(m), "{m} missing:\n{it}");
    }
}

#[test]
fn a_declared_order_sets_the_help_order_and_the_rest_follows_by_name() {
    let d = tree(&["alpha.rs", "beta.rs", "gamma.rs", "grp/mod.rs", "grp/x.rs"]);
    let put = |f: &str, text: &str| std::fs::write(d.path().join(f), text).unwrap();
    put("gamma.rs", "/// First.\npub const ORDER: u32 = 10;\n");
    put("grp/mod.rs", "pub const ORDER: u32 = 20;\n");
    put("beta.rs", "pub const ORDER: u32 = 30;\n");
    let names: Vec<String> = entries(d.path()).unwrap().into_iter().map(|e| e.name).collect();
    assert_eq!(names, ["gamma", "grp", "beta", "alpha"], "ordered ones first, then by name");
    // The control: with the declarations gone the order is by name again.
    put("gamma.rs", "");
    put("grp/mod.rs", "");
    put("beta.rs", "");
    let names: Vec<String> = entries(d.path()).unwrap().into_iter().map(|e| e.name).collect();
    assert_eq!(names, ["alpha", "beta", "gamma", "grp"]);
}

#[test]
fn only_a_whole_order_line_counts() {
    assert_eq!(declared_order("pub const ORDER: u32 = 70;\n"), Some(70));
    assert_eq!(declared_order("//! a\n\npub const ORDER: u32 = 5;\nfn x() {}"), Some(5));
    for text in [
        "",
        "const ORDER: u32 = 1;",
        "pub const ORDER: u32 = x;",
        "// pub const ORDER: u32 = 1;",
        "pub const ORDER: u32 = 1",
    ] {
        assert_eq!(declared_order(text), None, "{text:?}");
    }
}

#[test]
fn every_command_module_of_the_real_tree_declares_its_help_position() {
    let mut files = Vec::new();
    rust_files(&src().join("cmd"), &mut files);
    for f in files
        .into_iter()
        .filter(|f| f.parent().is_some_and(|p| p != src().join("cmd")) || f.file_name().is_some_and(|n| n != "mod.rs"))
    {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        // A shared helper of a group is no command: only the files `entries` reports.
        let dir = f.parent().unwrap();
        let listed = entries(dir).unwrap();
        if listed.iter().any(|e| e.path == f) {
            assert!(
                declared_order(&std::fs::read_to_string(&f).unwrap()).is_some(),
                "{} has no `pub const ORDER: u32 = <n>;` ({name})",
                f.display()
            );
        }
    }
}
