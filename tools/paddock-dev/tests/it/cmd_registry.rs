//! The `./dev` command registry (user decision 417): a command is a module of `src/cmd/`, and nothing lists the commands by hand.
//! `cmd_scan` writes each group's enum from the file names; these tests check it on temporary folders, check that no hand-written
//! `Subcommand` enum is left in `cli.rs` or `src/cmd/` (the file two branches add a command to at once), and that the check sees one.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_dev::cmd_scan::{Kind, all_sources, command_name, declared_order, entries, group_source, hand_listed, mods_source, variant};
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
        if p.is_dir() {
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
    assert!(text.contains("folder/mod.rs"), "a folder module is loaded from its mod.rs:\n{text}");
    std::fs::write(d.path().join("beta.rs"), "").unwrap();
    assert!(mods_source(d.path(), "", &["lib", "main"]).unwrap().contains("\nmod beta;\n"));
    assert!(
        !text.contains("mod split;"),
        "a file with a folder of submodules is declared by its root by hand:\n{text}"
    );
}

/// The files of src/ and tests/it/ are the modules: every one is declared by the generated list, so none can be left out of the build
/// (the old hand-written list needed a test for that).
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
