//! A `StartTime` is an identity, not a clock time (decision 237, 2026-12-03). On Linux it is boot-relative ticks with a boot-id tag, so
//! a caller that read it as microseconds since the Unix epoch and compared it with the wall clock was wrong, and only Linux CI saw it
//! (twice: `paddock-throttle`'s probe and one test). The raw number is therefore only reachable through `identity_bits`, and a program
//! that asks the start time for "micros" does not compile. Doctests are off in this repository, so the test compiles two one-file
//! programs against this crate: the control uses the two accessors and must build (ER-33: the check can see), the other asks
//! `as_micros` and must be refused for that reason.

use paddock_testkit::TestCommand;
use std::path::PathBuf;

/// Every folder cargo puts built libraries in under the profile folder: `deps/` (cargo before 1.100) and each
/// `build/<package>/<hash>/out/` (the new layout, where a package's library sits beside its test program's).
fn library_folders() -> Vec<PathBuf> {
    let profile = paddock_testkit::cargo_layout::profile_dir();
    let mut folders = vec![profile.join("deps")];
    for package in std::fs::read_dir(profile.join("build"))
        .into_iter()
        .flatten()
        .flatten()
    {
        for hash in std::fs::read_dir(package.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            folders.push(hash.path().join("out"));
        }
    }
    folders.retain(|f| f.is_dir());
    folders
}

/// The newest `libpaddock_proc-*.rlib` in `folders`.
fn newest_rlib(folders: &[PathBuf]) -> PathBuf {
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = folders
        .iter()
        .filter_map(|f| std::fs::read_dir(f).ok())
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("libpaddock_proc-") && n.ends_with(".rlib"))
        })
        .filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p)))
        .collect();
    found.sort();
    found
        .pop()
        .expect("a libpaddock_proc rlib in the profile folder")
        .1
}

/// Compiles `source` as a one-file program against this crate; the status and the compiler's messages.
fn compile(source: &str) -> (bool, String) {
    paddock_testkit::build_cost::charge("rustc of a one-file program against paddock-proc");
    let folders = library_folders();
    let d = paddock_testkit::tempdir();
    let file = d.path().join("probe.rs");
    std::fs::write(&file, source).unwrap();
    let mut cmd = TestCommand::new("rustc");
    cmd.args([
        "--edition",
        "2024",
        "--crate-type",
        "bin",
        "--emit",
        "metadata",
    ])
    .arg("--extern")
    .arg(format!("paddock_proc={}", newest_rlib(&folders).display()))
    .args(
        folders
            .iter()
            .flat_map(|f| ["-L".to_string(), format!("dependency={}", f.display())]),
    )
    .arg("--out-dir")
    .arg(d.path())
    .arg(&file);
    let out = cmd.output().unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn build_the_identity_and_the_wall_accessor_compile_and_the_old_micros_accessor_does_not() {
    let control = "use paddock_proc::StartTime;\n\
        fn main() {\n\
            let s = StartTime::from_identity_bits(7);\n\
            let _identity: u64 = s.identity_bits();\n\
            let _wall: u64 = s.wall_micros();\n\
        }\n";
    let (ok, messages) = compile(control);
    assert!(
        ok,
        "the control program must build, or the check below proves nothing:\n{messages}"
    );

    let as_clock = "use paddock_proc::StartTime;\n\
        fn main() {\n\
            let s = StartTime::from_identity_bits(7);\n\
            let _micros: u64 = s.as_micros();\n\
        }\n";
    let (ok, messages) = compile(as_clock);
    assert!(!ok, "a start time read as micros must not compile");
    assert!(
        messages.contains("no method named `as_micros`"),
        "refused for another reason than the missing accessor:\n{messages}"
    );
}
