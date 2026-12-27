//! `dev coverage-profiles`: what it says about real profiles (a good one, a cut one and an empty one), and what it answers when it can't
//! know (roadmap 1823; runs 9011 and 12570: one cut profile failed the whole merge of the coverage).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_cli::Exit;
use paddock_dev::coverage_profiles::{CoverageProfilesArgs, Look, MAX_UNUSABLE, command, judge, look, read_answer, report};
use paddock_testkit::StandIn;
use paddock_testkit::process::TestCommand;
use std::path::{Path, PathBuf};

const CORRUPT: &str = "invalid instrumentation profile data (file header is corrupt)";

fn names(all: &[&str]) -> Vec<String> {
    all.iter().map(ToString::to_string).collect()
}

fn put(folder: &Path, name: &str, bytes: &[u8]) {
    std::fs::write(folder.join(name), bytes).unwrap();
}

/// A stand-in for `llvm-profdata` in a folder of its own.
fn tool(dir: &Path, act: impl FnOnce(StandIn) -> StandIn) -> PathBuf {
    act(StandIn::new(dir, "llvm-profdata")).install().unwrap().program().into()
}

#[test]
fn the_damaged_files_and_their_reasons_are_read() {
    let asked = names(&["a.profraw", "crates-76023-16712472478787033568_3.profraw", "b.profraw"]);
    let printed = format!("warning: crates-76023-16712472478787033568_3.profraw: {CORRUPT}\nwarning: a.profraw: truncated profile data\n");
    let read = read_answer(&printed, &asked).unwrap();
    let read: Vec<(&str, &str)> = read.iter().map(|(n, w)| (n.as_str(), w.as_str())).collect();
    assert_eq!(
        read,
        [
            ("a.profraw", "truncated profile data"),
            ("crates-76023-16712472478787033568_3.profraw", CORRUPT)
        ]
    );
    assert!(read_answer("", &asked).unwrap().is_empty());
}

#[test]
fn an_answer_that_is_not_known_is_an_error_and_never_no_damage() {
    let asked = names(&["a.profraw"]);
    for printed in [
        "something new",
        "error: no profile can be merged",
        // A file that was not asked about.
        "warning: b.profraw: truncated profile data",
        // A reason that is no damage: the profile of another toolchain.
        "warning: a.profraw: raw profile version mismatch: Profile uses raw profile format version = 9; expected version = 10",
        "warning: a.profraw",
    ] {
        let why = read_answer(&format!("warning: a.profraw: {CORRUPT}\n{printed}\n"), &asked).unwrap_err();
        assert!(why.contains(printed), "{why}");
    }
}

#[test]
fn up_to_the_limit_is_measured_and_one_more_is_not() {
    let seen = |damaged: usize, empty: usize| Look {
        files: 7500,
        damaged: (0..damaged).map(|n| (format!("d{n}.profraw"), CORRUPT.to_string())).collect(),
        empty: (0..empty).map(|n| format!("e{n}.profraw")).collect(),
    };
    assert_eq!(MAX_UNUSABLE, 10);
    for (damaged, empty, exit) in [
        (0, 0, Exit::Ok),
        (3, 3, Exit::Ok),
        (10, 0, Exit::Ok),
        (0, 10, Exit::Ok),
        (11, 0, Exit::NotMeasured),
        (0, 11, Exit::NotMeasured),
        (6, 5, Exit::NotMeasured),
        (400, 0, Exit::NotMeasured),
    ] {
        let (got, lines) = judge(Path::new("f"), &seen(damaged, empty));
        let text = lines.join("\n");
        assert_eq!(got, exit, "{text}");
        let whole = 7500 - damaged - empty;
        let counts = format!("coverage profiles in f: looked at 7500, of which {damaged} damaged, {empty} empty, {whole} whole.");
        assert_eq!(lines.iter().filter(|l| l.contains(&counts)).count(), 1, "{text}");
        assert_eq!(text.contains("::error::coverage: not measured: "), exit != Exit::Ok, "{text}");
        assert!(lines.len() < 40, "{} lines", lines.len());
    }
    let (_, lines) = judge(Path::new("f"), &seen(400, 0));
    assert!(lines.contains(&"and 375 more damaged coverage profiles".to_string()), "{lines:?}");
}

#[test]
fn a_folder_without_a_whole_profile_is_not_measured() {
    let dir = tempfile::tempdir().unwrap();
    let nobody = dir.path().join("no-such-tool");
    put(dir.path(), "notes.txt", b"no profile");
    let none = look(dir.path(), &nobody).unwrap();
    assert_eq!(none, Look::default());
    let (exit, lines) = judge(dir.path(), &none);
    assert_eq!(exit, Exit::NotMeasured, "{lines:?}");
    assert!(lines[0].contains("looked at 0, "), "{lines:?}");
    assert!(lines[1].contains("there is no profile in the folder"), "{lines:?}");
    put(dir.path(), "a.profraw", b"");
    let (exit, lines) = judge(dir.path(), &look(dir.path(), &nobody).unwrap());
    assert_eq!(exit, Exit::NotMeasured, "{lines:?}");
    assert!(lines.last().unwrap().contains("no profile is whole"), "{lines:?}");
}

#[test]
fn what_can_not_be_looked_at_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let ok = tool(dir.path(), |t| t);
    let why = look(&dir.path().join("missing"), &ok).unwrap_err();
    assert!(why.contains("can't be read"), "{why}");
    let folder = dir.path().join("profiles");
    std::fs::create_dir(&folder).unwrap();
    put(&folder, "a.profraw", b"x");
    assert_eq!(look(&folder, &ok).unwrap().files, 1);
    let why = look(&folder, &dir.path().join("no-such-tool")).unwrap_err();
    assert!(why.contains("can't be started"), "{why}");
    let failed = tempfile::tempdir().unwrap();
    let why = look(&folder, &tool(failed.path(), |t| t.exit(1))).unwrap_err();
    assert!(why.contains("llvm-profdata failed"), "{why}");
    let odd = tempfile::tempdir().unwrap();
    let why = look(&folder, &tool(odd.path(), |t| t.stderr("a new text"))).unwrap_err();
    assert!(why.contains("a new text"), "{why}");
    let odd = tempfile::tempdir().unwrap();
    let why = look(&folder, &tool(odd.path(), |t| t.stdout("a text on the other stream"))).unwrap_err();
    assert!(why.contains("a text on the other stream"), "{why}");
    let said = command(&CoverageProfilesArgs {
        folder: dir.path().join("missing"),
    })
    .unwrap();
    assert_eq!(said.exit, Exit::NotMeasured);
    assert!(said.text.starts_with("::error::coverage: not measured: "), "{}", said.text);
}

/// The whole command but the search for the tool, on every system.
#[test]
fn the_answer_holds_what_was_found_and_is_not_measured_over_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("profiles");
    std::fs::create_dir(&folder).unwrap();
    put(&folder, "good.profraw", b"x");
    let mut damaged = Vec::new();
    for (more, exit) in [(9, Exit::Ok), (1, Exit::NotMeasured)] {
        put(&folder, "e1.profraw", b"");
        for _ in 0..more {
            let name = format!("d{}.profraw", damaged.len());
            put(&folder, &name, b"x");
            damaged.push(name);
        }
        let bin = tempfile::tempdir().unwrap();
        let tool = tool(bin.path(), |t| {
            damaged.iter().fold(t, |t, name| t.stderr(&format!("warning: {name}: {CORRUPT}")))
        });
        let said = report(&folder, Ok(tool));
        assert_eq!(said.exit, exit, "{}", said.text);
        assert_eq!(said.data["files"], damaged.len() + 2);
        assert_eq!(said.data["damaged"].as_object().unwrap().len(), damaged.len());
        assert_eq!(said.data["damaged"]["d0.profraw"], CORRUPT);
        assert_eq!(said.data["empty"], serde_json::json!(["e1.profraw"]));
    }
}

/// The control with real profiles: the program is compiled and run here, and the `llvm-profdata` of the same toolchain is asked.
#[test]
fn build_a_cut_and_an_empty_profile_are_found_beside_a_good_one() {
    paddock_testkit::build_cost::charge("rustc -C instrument-coverage");
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("profiles");
    std::fs::create_dir(&folder).unwrap();
    let libs = TestCommand::new("rustc").args(["--print", "target-libdir"]).output().unwrap();
    assert!(libs.status.success());
    let bin = PathBuf::from(String::from_utf8(libs.stdout).unwrap().trim()).with_file_name("bin");
    let profdata = bin.join(format!("llvm-profdata{}", std::env::consts::EXE_SUFFIX));
    if !profdata.try_exists().unwrap() {
        // CI measures the coverage on Linux, so the tool has to be there.
        assert_ne!(std::env::consts::OS, "linux", "{} is not there", profdata.display());
        paddock_testkit::not_measured!("this toolchain has no llvm-profdata");
    }
    let source = dir.path().join("p.rs");
    std::fs::write(&source, "fn main() { println!(\"{}\", std::env::args().count()); }").unwrap();
    let program = dir.path().join(format!("p{}", std::env::consts::EXE_SUFFIX));
    let built = TestCommand::new("rustc")
        .args(["-C", "instrument-coverage", "-o"])
        .arg(&program)
        .arg(&source)
        .output()
        .unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let ran = TestCommand::new(&program)
        .env("LLVM_PROFILE_FILE", folder.join("good.profraw"))
        .output()
        .unwrap();
    assert!(ran.status.success());
    let good = std::fs::read(folder.join("good.profraw")).unwrap();
    let judged = || {
        let seen = look(&folder, &profdata).unwrap();
        let (exit, lines) = judge(&folder, &seen);
        (seen, exit, lines.join("\n"))
    };
    let (seen, exit, text) = judged();
    assert_eq!(
        (seen.files, seen.damaged.len(), seen.empty.len(), exit),
        (1, 0, 0, Exit::Ok),
        "{text}"
    );

    put(&folder, "cut.profraw", &good[..good.len() / 2]);
    put(&folder, "empty.profraw", b"");
    let (seen, exit, text) = judged();
    assert_eq!(seen.files, 3, "{text}");
    assert_eq!(seen.damaged.keys().collect::<Vec<_>>(), ["cut.profraw"], "{text}");
    assert_eq!(seen.empty, ["empty.profraw"], "{text}");
    assert_eq!(exit, Exit::Ok, "{text}");
    assert!(
        text.contains("damaged coverage profile: cut.profraw (") && text.contains("empty coverage profile: empty.profraw"),
        "{text}"
    );
    assert!(
        text.contains("looked at 3, ") && text.contains("of which 1 damaged, 1 empty, 1 whole."),
        "{text}"
    );

    // Nine more cut ones, at any length: eleven that can't be used.
    for n in 1..=9 {
        put(&folder, &format!("cut{n}.profraw"), &good[..good.len() * n / 10]);
    }
    let (seen, exit, text) = judged();
    assert_eq!((seen.files, seen.damaged.len(), seen.empty.len()), (12, 10, 1), "{text}");
    assert_eq!(exit, Exit::NotMeasured, "{text}");
    let said = command(&CoverageProfilesArgs { folder }).unwrap();
    assert_eq!(said.exit, Exit::NotMeasured, "{}", said.text);
    assert_eq!(said.data["files"], 12);
    assert_eq!(said.data["damaged"].as_object().unwrap().len(), 10);
    assert_eq!(said.data["empty"].as_array().unwrap().len(), 1);
}
