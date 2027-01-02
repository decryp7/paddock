//! C202 by type (`./dev check dropped-errors`): how the answer of Clippy is read, how each find is judged, and the whole run over a small
//! real workspace.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_cli::Exit;
use paddock_dev::check::Ctx;
use paddock_dev::check::c202::types::{Area, ByType, Clippy, Found, command, judge, said, start};
use paddock_dev::check::config::Config;
use paddock_dev::check::tree::Tree;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const HEAD: &str = "#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]\n";
const ROOT: &str = "crates/a/src/lib.rs";

/// Judges finds at these places (file, line, column) over a tree of these files; Clippy has read `built`.
fn judged(files: &[(&str, &str)], found: &[(&str, usize, usize)], built: &[&str]) -> Result<ByType, String> {
    judged_in(Area::Crates, files, found, built)
}

fn judged_in(area: Area, files: &[(&str, &str)], found: &[(&str, usize, usize)], built: &[&str]) -> Result<ByType, String> {
    let (tree, config) = (Tree::in_memory(files), Config::bare("fixture"));
    let ctx = Ctx::new(&tree, tree.files(), None, &config, None, String::new());
    let found = found.iter().map(|(file, line, column)| Found {
        file: (*file).into(),
        at: (*line, *column),
    });
    judge(&ctx, area, &found.collect(), &built.iter().map(|f| f.to_string()).collect())
}

/// The place of the first `needle` in the text, as Clippy counts.
fn place(text: &str, needle: &str) -> (usize, usize) {
    let (n, line) = text.lines().enumerate().find(|(_, l)| l.contains(needle)).expect(needle);
    (n + 1, line.split(needle).next().unwrap().chars().count() + 1)
}

/// What becomes of a find at `method` in `body`: the lines of the open findings, how many have a reason, how many lose nothing, how many stand in tests.
fn of(body: &str, method: &str) -> (Vec<usize>, usize, usize, usize) {
    let text = format!("{HEAD}{body}");
    let at = place(&text, method);
    let out = judged(&[(ROOT, &text)], &[(ROOT, at.0, at.1)], &[ROOT]).unwrap();
    let (excused, open): (Vec<_>, Vec<_>) = out.findings.iter().partition(|f| f.inline_waiver.is_some());
    (open.iter().map(|f| f.line).collect(), excused.len(), out.nothing_lost, out.in_tests)
}

#[test]
fn a_find_is_open_until_its_error_is_read_or_a_reason_stands_beside_it() {
    let open = (vec![3], 0, 0, 0);
    for (call, method) in [
        ("look().unwrap_or(1)", "unwrap_or"),
        ("look().unwrap_or_default()", "unwrap_or_default"),
        ("look().is_ok_and(|n| n > 1)", "is_ok_and"),
        ("look().map_or(1, |n| n)", "map_or"),
        ("held.unwrap_or(1)", "unwrap_or"),
        ("look().map(|n| n + 1).unwrap_or(1)", "unwrap_or"),
        ("look().map_err(|_| ()).unwrap_or(1)", "unwrap_or"),
        ("\"\u{e4}\u{f6}\".len() + look().unwrap_or(1)", "unwrap_or"),
        ("say!(\"{}\", look().unwrap_or(1))", "unwrap_or"),
        ("all.map(Result::unwrap_or_default)", "Result"),
        ("by_macro!(look())", "by_macro"),
    ] {
        assert_eq!(of(&format!("fn f() {{\n    {call};\n}}\n"), method), open, "{call}");
        let said = format!("fn f() {{\n    // conformance: dropped-error — nobody waits any more\n    {call};\n}}\n");
        assert_eq!(of(&said, method), (vec![], 1, 0, 0), "{call}");
        let bare = format!("fn f() {{\n    // conformance: dropped-error\n    {call};\n}}\n");
        assert_eq!(of(&bare, method).0, [4], "{call}");
    }
}

#[test]
fn a_conversion_a_borrow_and_a_test_lose_nothing() {
    for call in [
        "text.trim().parse::<u32>().unwrap_or(1)",
        "u32::try_from(n).map(|n| n + 1).unwrap_or(1)",
        "held.as_ref().unwrap_or(1)",
        "say!(\"{}\", text.parse().unwrap_or(1))",
    ] {
        assert_eq!(
            of(&format!("fn f() {{\n    {call};\n}}\n"), "unwrap_or"),
            (vec![], 0, 1, 0),
            "{call}"
        );
    }
    for cfg in ["test", "any(test, feature = \"test-support\")"] {
        for item in [
            "fn f() { look().unwrap_or(1); }",
            "mod m { fn f() { look().unwrap_or(1); } }",
            "impl T { fn f() { look().unwrap_or(1); } }",
            "trait T { fn f() { look().unwrap_or(1); } }",
        ] {
            assert_eq!(of(&format!("#[cfg({cfg})]\n{item}\n"), "unwrap_or").3, 1, "{cfg} {item}");
        }
        for part in [
            "look().unwrap_or(1);",
            "let a = look().unwrap_or(1);",
            "{ look().unwrap_or(1) };",
            "say!(look().unwrap_or(1));",
        ] {
            let body = format!("fn f() {{\n    #[cfg({cfg})]\n    {part}\n    look();\n}}\n");
            assert_eq!(of(&body, "unwrap_or").3, 1, "{cfg} {part}");
        }
    }
    let shipped = "#[cfg(any(windows, test))]\nfn f() { look().unwrap_or(1); }\n";
    assert_eq!(of(shipped, "unwrap_or").0, [3], "Windows ships it");
    let after = "#[cfg(test)]\nfn t() {}\nfn f() { look().unwrap_or(1); }\n";
    assert_eq!(of(after, "unwrap_or").0, [4], "what stands behind a test is no test");
}

/// A file of a helper crate, of tests, or of a module that only tests see.
#[test]
fn a_find_in_a_file_of_tests_is_counted_and_no_finding() {
    let root = format!("{HEAD}#[cfg(test)]\nmod fake;\n");
    let files = [
        (ROOT, root.as_str()),
        ("crates/a/src/fake.rs", ""),
        ("crates/a/src/tests.rs", ""),
        ("crates/paddock-testkit/src/lib.rs", ""),
    ];
    let script = ("crates/a/build.rs", "fn main() {}\n");
    let found: Vec<(&str, usize, usize)> = files[1..].iter().chain([&script]).map(|(f, _)| (*f, 1, 1)).collect();
    let out = judged(&[&files[..], &[script]].concat(), &found, &[ROOT]).unwrap();
    assert_eq!((out.findings.len(), out.in_tests), (0, 3));
    assert_eq!(
        out.in_build_scripts,
        [(script.0.to_owned(), 1)].into(),
        "nobody judges a build script, so it is named"
    );
}

/// Each of these is "not measured", never "no finds".
#[test]
fn an_answer_that_does_not_cover_the_crates_is_no_answer() {
    let tree = [(ROOT, HEAD), ("crates/a/src/main.rs", HEAD), ("crates/b/src/lib.rs", HEAD)];
    let all = [ROOT, "crates/a/src/main.rs", "crates/b/src/lib.rs"];
    assert!(judged(&tree, &[], &all).is_ok());
    for lacking in all {
        let built: Vec<&str> = all.into_iter().filter(|f| *f != lacking).collect();
        assert!(judged(&tree, &[], &built).unwrap_err().contains(lacking), "{lacking}");
    }
    let nowhere = judged(&tree, &[("crates/a/src/gone.rs", 1, 1)], &all);
    assert!(nowhere.unwrap_err().contains("gone.rs"));
    let broken = judged(&[(ROOT, HEAD), ("crates/a/src/x.rs", "fn f( {\n")], &[], &[ROOT]);
    assert!(broken.unwrap_err().contains("x.rs"));
    assert!(
        judged(&[("docs/a.md", "")], &[], &[])
            .unwrap_err()
            .contains("no file of the shared crates")
    );
}

/// In the tool a find counts in a module that is held, in each of its files; the others are only counted. The shared crates are not looked at.
#[test]
fn in_the_tool_a_held_module_has_findings_and_the_others_are_counted() {
    let one = "fn f() {\n    look().unwrap_or(1);\n}\n";
    let held = format!("{HEAD}{one}");
    let lib = "tools/paddock-dev/src/lib.rs";
    let main = "tools/paddock-dev/src/main.rs";
    let files = [
        (lib, "mod a;\nmod b;\n"),
        (main, HEAD),
        ("tools/paddock-dev/src/a.rs", held.as_str()),
        ("tools/paddock-dev/src/a/deep.rs", one),
        ("tools/paddock-dev/src/b/mod.rs", one),
        (ROOT, "fn not_held() {}\n"),
    ];
    let found = [
        ("tools/paddock-dev/src/a.rs", 3, 12),
        ("tools/paddock-dev/src/a/deep.rs", 2, 12),
        ("tools/paddock-dev/src/b/mod.rs", 2, 12),
    ];
    let out = judged_in(Area::Tool, &files, &found, &[lib, main]).unwrap();
    let open: Vec<(&str, usize)> = out.findings.iter().map(|f| (f.file.as_str(), f.line)).collect();
    assert_eq!(
        open,
        [("tools/paddock-dev/src/a.rs", 3), ("tools/paddock-dev/src/a/deep.rs", 2)],
        "{:?}",
        out.findings
    );
    assert_eq!(out.not_held, 1);
    for (built, lacking) in [(vec![], lib), (vec![main], lib), (vec![lib], main)] {
        let why = judged_in(Area::Tool, &files, &[], &built).unwrap_err();
        assert!(why.contains("did not read") && why.contains(lacking), "{why}");
    }
    let nothing = judged_in(Area::Tool, &[(ROOT, HEAD)], &[], &[ROOT]).unwrap_err();
    assert!(nothing.contains("no file of the developer tool"), "{nothing}");
}

const BUILT: &str = r#"{"reason":"compiler-artifact","target":{"src_path":"r/crates/a/src/lib.rs"}}"#;
const FOUND: &str = r#"{"reason":"compiler-message","message":{"code":{"code":"clippy::disallowed_methods"},"spans":[{"is_primary":false},{"is_primary":true,"file_name":"a/src/lib.rs","line_start":3,"column_start":7}]}}"#;
const OTHER: &str = r#"{"reason":"compiler-message","message":{"code":null,"spans":[]}}"#;
const ENDED: &str = r#"{"reason":"build-finished","success":true}"#;

#[test]
fn the_answer_of_clippy_is_read_whole_or_not_at_all() {
    let out = said(&[BUILT, FOUND, FOUND, OTHER, ENDED].join("\n")).unwrap();
    assert_eq!(out.built, BTreeSet::from([PathBuf::from("r/crates/a/src/lib.rs")]));
    assert_eq!(out.found, BTreeSet::from([(PathBuf::from("a/src/lib.rs"), (3, 7))]));
    let whole = [BUILT, FOUND, ENDED].join("\n");
    for (what, text) in [
        ("nothing", String::new()),
        ("no end", [BUILT, FOUND].join("\n")),
        ("a bad end", [BUILT, FOUND, &ENDED.replace("true", "false")].join("\n")),
        ("cut in a line", whole[..whole.len() - 5].into()),
        ("a line of something else", format!("hello\n{whole}")),
        ("a find without a place", whole.replace("line_start", "x")),
        ("a find without a file", whole.replace("file_name", "x")),
    ] {
        assert!(said(&text).is_err(), "{what}");
    }
}

/// Writes a workspace of one crate; its real place.
fn workspace(dir: &Path, lib: &str) -> PathBuf {
    let root = paddock_env::winpath::real(dir).unwrap();
    for (file, text) in [
        ("Cargo.toml", "[workspace]\nmembers = [\"a\"]\nresolver = \"3\"\n"),
        ("Cargo.lock", "version = 4\n\n[[package]]\nname = \"a\"\nversion = \"0.0.0\"\n"),
        (
            "a/Cargo.toml",
            "[package]\nname = \"a\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[features]\ntest-support = []\n",
        ),
        ("a/src/lib.rs", lib),
        ("a/src/main.rs", "fn main() {}\n"),
    ] {
        let to = root.join("crates").join(file);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    }
    root
}

/// Has the real Clippy look at a workspace of one crate.
fn look(dir: &Path, lib: &str) -> Result<ByType, String> {
    paddock_testkit::build_cost::charge("cargo clippy");
    look_at(&workspace(dir, lib))
}

/// The same over a workspace that is there already, in its folder `target`.
fn look_at(root: &Path) -> Result<ByType, String> {
    let clippy = Clippy {
        area: Area::Crates,
        workspace: root.join("crates"),
        target: root.join("target"),
        windows: false,
        start: &start,
    };
    let (found, built) = clippy.look(root)?;
    let (tree, config) = (Tree::open(root), Config::bare("fixture"));
    judge(
        &Ctx::new(&tree, tree.files(), None, &config, None, String::new()),
        Area::Crates,
        &found,
        &built,
    )
}

const LIB: &str = "pub fn look() -> Result<u8, String> { Ok(1) }
pub fn red() -> u8 {
    let a = look().unwrap_or(1);
    let b: u8 = look()
        .unwrap_or_default();
    #[allow(clippy::disallowed_methods, reason = \"for another ban\")]
    let c = look().is_ok_and(|n| n > 1);
    a + b + u8::from(c) + look().map_or(1, |n| n)
}
macro_rules! hidden { ($e:expr) => { $e.unwrap_or(1) }; }
pub fn by_a_macro() -> u8 { hidden!(look()) }
pub fn right(o: Option<u8>, text: &str) -> u8 {
    let a = o.unwrap_or(1) + o.unwrap_or_default() + o.map_or(1, |n| n) + u8::from(o.is_some_and(|n| n > 1));
    let b = text.parse::<u8>().unwrap_or(1);
    // conformance: dropped-error — nobody waits any more
    a + b + look().unwrap_or(1)
}
#[cfg(any(test, feature = \"test-support\"))]
pub fn helper() -> u8 { look().unwrap_or(1) }
";

/// The positive control on a real crate: each form red on a `Result`, none on an `Option`, and each way out green.
#[test]
fn build_the_real_clippy_finds_each_form_on_a_result_only() {
    let dir = tempfile::tempdir().unwrap();
    let out = look(dir.path(), LIB).unwrap();
    let (excused, open): (Vec<_>, Vec<_>) = out.findings.iter().partition(|f| f.inline_waiver.is_some());
    let lines: Vec<usize> = open.iter().map(|f| f.line).collect();
    assert_eq!(lines, [3, 5, 7, 8, 10], "{open:?}");
    let lines: Vec<usize> = excused.iter().map(|f| f.line).collect();
    assert_eq!((lines, out.nothing_lost, out.in_tests), (vec![16], 1, 1));
}

/// The kit's job on Linux gives the look the folder that Clippy has just used: cargo must not answer it with what it kept of that run.
#[test]
fn build_the_look_finds_its_places_in_a_folder_that_clippy_has_used() {
    paddock_testkit::build_cost::charge("cargo clippy");
    let dir = tempfile::tempdir().unwrap();
    let root = workspace(dir.path(), LIB);
    // conformance: test-env — the look starts cargo with this environment too; with another one cargo could build anew, and the test would show nothing
    let mut c = paddock_proc::command("cargo");
    c.args([
        "clippy",
        "--workspace",
        "--lib",
        "--bins",
        "--all-features",
        "--locked",
        "--message-format=json",
    ]);
    c.args(["--config", &format!("build.target-dir={:?}", root.join("target"))]);
    c.current_dir(root.join("crates"));
    let before = said(&start(c).unwrap()).unwrap();
    assert!(before.built.contains(&root.join("crates/a/src/lib.rs")), "{:?}", before.built);
    assert!(before.found.is_empty(), "without the look's configuration nothing is banned");
    let out = look_at(&root).unwrap();
    let lines: Vec<usize> = out.findings.iter().map(|f| f.line).collect();
    assert_eq!(lines, [3, 5, 7, 8, 10, 16], "{:?}", out.findings);
}

#[test]
fn build_a_crate_that_does_not_compile_is_not_measured() {
    let dir = tempfile::tempdir().unwrap();
    let why = look(dir.path(), "pub fn f() -> u8 { nothing }\n").unwrap_err();
    assert!(why.contains("over the shared crates") && why.contains("nothing"), "{why}");
}

/// The exit code is what CI reads: 0 for nothing open, 5 for a finding, 7 when nobody could look.
#[test]
fn build_the_command_says_by_its_exit_what_it_found() {
    paddock_testkit::build_cost::charge("cargo clippy");
    let dir = tempfile::tempdir().unwrap();
    let run = |lib: &str| {
        let root = workspace(dir.path(), lib);
        let target = root.join("target");
        command(Area::Crates, Some(root), Some(target), false, &start)
    };
    let open = run(&format!("{HEAD}{LIB}")).unwrap();
    assert_eq!(open.exit, Exit::Findings);
    assert!(open.text.contains("::error file=crates/a/src/lib.rs,line=4::C202"), "{}", open.text);
    assert!(
        open.text.contains(
            "5 open, 1 with a reason, 1 where nothing is lost, 0 in modules that are not held yet, 1 in tests, 0 in build scripts"
        ),
        "{}",
        open.text
    );
    let broken = run("pub fn f() -> u8 { nothing }\n").unwrap_err();
    assert_eq!(broken.exit, Exit::NotMeasured);
    assert!(broken.message.contains("not measured"), "{}", broken.message);
    let right = format!("{HEAD}pub fn f(o: Option<u8>) -> u8 {{ o.unwrap_or(1) }}\n");
    assert_eq!(run(&right).unwrap().exit, Exit::Ok);
    #[cfg(unix)]
    {
        let locked = dir.path().join("crates/a/src/locked");
        std::fs::create_dir(&locked).unwrap();
        let _shut = paddock_testkit::shut_folder(&locked, 0o000);
        // Root reads it all the same (the containers of CI).
        if std::fs::read_dir(&locked).is_err() {
            let unread = run(&right).unwrap_err();
            assert_eq!(unread.exit, Exit::NotMeasured);
            assert!(unread.message.contains("locked"), "{}", unread.message);
        }
    }
}

/// A lint that the code itself denies is a matter for the step `Clippy`: this look still has its answer.
#[test]
fn build_a_denied_lint_does_not_end_the_look() {
    let dir = tempfile::tempdir().unwrap();
    let lib = "#![deny(clippy::let_underscore_must_use)]\npub fn look() -> Result<u8, String> { Ok(1) }\npub fn f() -> u8 {\n    let _ = look();\n    look().unwrap_or(1)\n}\n";
    let out = look(dir.path(), lib).unwrap();
    let lines: Vec<usize> = out.findings.iter().map(|f| f.line).collect();
    assert_eq!(lines, [5], "{:?}", out.findings);
}

/// Clippy looks and finds nothing any more: then its answer is no answer.
#[test]
fn build_a_clippy_that_finds_no_planted_place_is_not_measured() {
    paddock_testkit::build_cost::charge("cargo clippy");
    let dir = tempfile::tempdir().unwrap();
    let root = workspace(dir.path(), &format!("{HEAD}{LIB}"));
    std::fs::create_dir(root.join("crates/.cargo")).unwrap();
    let blind = "[build]\nrustflags = [\"--cap-lints\", \"allow\"]\n";
    std::fs::write(root.join("crates/.cargo/config.toml"), blind).unwrap();
    let out = command(Area::Crates, Some(root.clone()), Some(root.join("target")), false, &start).unwrap_err();
    assert_eq!(out.exit, Exit::NotMeasured);
    assert!(out.message.contains("[2, 3, 4, 6] it found []"), "{}", out.message);
}

/// What cargo is started with, over a stand-in that finds the planted places and nothing else.
#[test]
fn the_command_reads_what_windows_builds_when_it_is_asked_to_and_waits_for_another_look() {
    let dir = tempfile::tempdir().unwrap();
    let root = workspace(dir.path(), HEAD);
    let control = [2, 3, 4, 6].map(|n| FOUND.replace(":3", &format!(":{n}"))).join("\n");
    let built = ["lib", "main"].map(|f| {
        let at = root.join(format!("crates/a/src/{f}.rs"));
        serde_json::json!({"reason": "compiler-artifact", "target": {"src_path": at}}).to_string()
    });
    for (windows, words, reads) in [
        (true, "xwin clippy --target x86_64-pc-windows-msvc", "windows"),
        (false, "clippy", std::env::consts::OS),
    ] {
        let runs = std::cell::Cell::new(0);
        // As a person may give it; cargo starts in another folder than this test.
        let here = std::env::current_dir().unwrap();
        let up: PathBuf = here.ancestors().skip(1).map(|_| "..").collect();
        let given = up
            .join(root.strip_prefix(here.ancestors().last().unwrap()).unwrap_or(&root))
            .join("target");
        let stand_in = |c: std::process::Command| {
            let args: Vec<String> = c.get_args().map(|a| a.to_str().unwrap().into()).collect();
            assert!(args.join(" ").starts_with(&format!("{words} --manifest-path ")), "{args:?}");
            let (_, folder) = c.get_envs().find(|(name, _)| *name == "CLIPPY_CONF_DIR").unwrap();
            assert!(Path::new(folder.unwrap()).is_absolute(), "{folder:?}");
            let lock = std::fs::File::open(root.join("target/look.lock")).unwrap();
            let free = paddock_env::held_lock::HeldLock::try_lock(lock, paddock_env::held_lock::Mode::Exclusive).unwrap();
            assert!(free.is_none(), "one lock over the control and the look");
            runs.set(runs.get() + 1);
            Ok(match runs.get() {
                1 => format!("{control}\n{ENDED}"),
                _ => format!("{}\n{ENDED}", built.join("\n")),
            })
        };
        let out = command(Area::Crates, Some(root.clone()), Some(given), windows, &stand_in).unwrap();
        assert_eq!((out.exit, runs.get()), (Exit::Ok, 2));
        assert!(
            out.text.contains(&format!("what {reads} builds: Clippy read 2 files")),
            "{}",
            out.text
        );
    }
}

/// The word on the command line chooses the area: a folder without either workspace can't be read, and the refusal names the command that was run.
#[test]
fn the_option_tool_asks_for_the_tool() {
    let d = tempfile::tempdir().unwrap();
    for (more, again) in [
        (&["--tool"][..], "`./dev check dropped-errors --tool` again"),
        (&[], "`./dev check dropped-errors` again"),
    ] {
        let out = crate::dev_bin::command()
            .args(["check", "dropped-errors", "--root"])
            .arg(d.path())
            .args(more)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
        assert!(out.status.code() == Some(6) && said.contains(again), "{more:?}: {said}");
    }
}
