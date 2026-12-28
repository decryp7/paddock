//! The pinned cargo marks what a build uses, in both layouts, and a mark never hides a changed source. When a new Rust turns this red, the
//! marks have stopped or mean something else: see `marks.rs`, "When a new cargo drops it", before the pin moves.

use devkit_build_sweep::marks::VARIABLE;
use devkit_build_sweep::units::{Count, Units};
use devkit_build_sweep::unused::{self, Idle};
use paddock_env::file_time::set_modified;
use paddock_testkit::process::TestCommand;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The repository's own configuration, which switches the option on.
const REPOSITORY: &str = include_str!("../../../../.cargo/config.toml");

/// Its table `[unstable]`; empty when there is none.
fn unstable_table() -> &'static str {
    let Some(at) = REPOSITORY.find("\n[unstable]\n") else {
        return "";
    };
    let table = &REPOSITORY[at + 1..];
    &table[..table.find("\n[").unwrap_or(table.len())]
}

const OLD_LAYOUT: &str = "__CARGO_TEMPORARY_BUILD_DIR_NEW_LAYOUT_OPT_OUT";
const DAY: Duration = Duration::from_secs(24 * 3600);

/// The marked file of one unit, beside one that only a build writes.
#[derive(Debug)]
struct Unit {
    file: PathBuf,
    marked: SystemTime,
    built: SystemTime,
}

impl Unit {
    /// Built before `start` and marked after it: that is cargo's mark and no build.
    fn marked_since(&self, start: SystemTime) -> bool {
        self.built < start && self.marked >= start
    }
}

/// Every `<kind>-<name>` in `dir` that has a `<kind>-<name>.json` beside it. Both layouts have the two in the unit's fingerprint folder, and
/// nothing else in a build folder looks like this.
fn collect(dir: &Path, units: &mut Vec<Unit>) {
    let modified = |path: &Path| path.metadata().unwrap().modified().unwrap();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if paddock_testkit::path::is_dir(&path) {
            collect(&path, units);
        } else if path.extension().is_some_and(|e| e == "json")
            && paddock_testkit::path::is_file(path.with_extension(""))
        {
            units.push(Unit {
                marked: modified(&path.with_extension("")),
                built: modified(&path),
                file: path,
            });
        }
    }
}

/// A workspace of a library with a build script and a program that uses it.
struct Toy {
    _dir: tempfile::TempDir,
    root: PathBuf,
    old_layout: bool,
}

impl Toy {
    fn new(old_layout: bool) -> Toy {
        let dir = paddock_testkit::tempdir();
        let root = dir.path().to_path_buf();
        for (file, text) in [
            (".cargo/config.toml", unstable_table()),
            (
                "Cargo.toml",
                "[workspace]\nmembers = [\"a\", \"b\"]\nresolver = \"3\"\n",
            ),
            (
                "a/Cargo.toml",
                "[package]\nname = \"a\"\nversion = \"0.0.0\"\nedition = \"2024\"\nbuild = \"build.rs\"\n",
            ),
            (
                "a/build.rs",
                "fn main() {\n    println!(\"cargo::rerun-if-changed=build.rs\");\n}\n",
            ),
            ("a/src/lib.rs", "pub fn f() -> u32 {\n    1\n}\n"),
            (
                "b/Cargo.toml",
                "[package]\nname = \"b\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[dependencies]\na = { path = \"../a\" }\n",
            ),
            (
                "b/src/main.rs",
                "fn main() {\n    println!(\"{}\", a::f());\n}\n#[test]\nfn t() {}\n",
            ),
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        Toy {
            _dir: dir,
            root,
            old_layout,
        }
    }

    /// Runs cargo; what it said on standard error.
    fn cargo(&self, marks: bool, args: &[&str]) -> String {
        paddock_testkit::build_cost::charge("a real `cargo build` of a workspace of two crates");
        let mut cmd = TestCommand::new("cargo");
        cmd.args(args)
            .args(["--offline", "--target-dir"])
            .arg(self.root.join("target"))
            .current_dir(&self.root)
            // The linker that comes with every toolchain for Windows, as in this repository's own configuration.
            .env("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER", "rust-lld.exe");
        if self.old_layout {
            cmd.env(OLD_LAYOUT, "1");
        }
        if marks {
            cmd.env(VARIABLE.0, VARIABLE.1);
        }
        let out = cmd.output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{said}");
        said
    }

    /// The units of the build folder.
    fn units(&self) -> Vec<Unit> {
        let mut units = Vec::new();
        collect(&self.root.join("target/debug"), &mut units);
        units
    }

    /// Gives every file below `dir` the time `time`; how many there were.
    fn set_times(dir: &Path, time: SystemTime) -> usize {
        let mut files = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                files += Toy::set_times(&entry.path(), time);
            }
            set_modified(&entry.path(), time).unwrap();
            files += 1;
        }
        files
    }
}

/// Both layouts, each with every step.
fn build_and_mark(old_layout: bool) {
    let toy = Toy::new(old_layout);
    let now = SystemTime::now();
    let (built, start) = (now - 10 * DAY, now - DAY);
    Toy::set_times(&toy.root, built - DAY);
    toy.cargo(false, &["build"]);
    assert!(Toy::set_times(&toy.root.join("target"), built) > 20);
    // The build script, its run, the library and the program, where this layout has them.
    let fingerprints =
        toy.root
            .join("target/debug")
            .join(if old_layout { ".fingerprint" } else { "build" });
    let units = toy.units();
    assert!(
        units.len() == 4 && units.iter().all(|u| u.file.starts_with(&fingerprints)),
        "{units:?}"
    );

    // Without the switch no mark changes, so this test can see them missing.
    let said = toy.cargo(false, &["build"]);
    assert!(!said.contains("Compiling"), "{said}");
    let units = toy.units();
    assert!(
        units.len() == 4 && units.iter().all(|u| u.marked < start),
        "{units:?}"
    );

    // With it every unit is marked, though nothing is built.
    let said = toy.cargo(true, &["build"]);
    assert!(
        !said.contains("Compiling"),
        "the switch makes no other units: {said}"
    );
    let units = toy.units();
    assert!(
        units.len() == 4 && units.iter().all(|u| u.marked_since(start)),
        "{units:?}"
    );

    // What a build doesn't use stays as it was: the test program is new, the program itself isn't used.
    Toy::set_times(&toy.root.join("target"), built);
    toy.cargo(true, &["test", "--no-run", "-p", "b"]);
    let units = toy.units();
    let count = |is: &dyn Fn(&Unit) -> bool| units.iter().filter(|u| is(u)).count();
    assert_eq!(
        (
            count(&|u| u.marked_since(start)),
            count(&|u| u.built >= start),
            count(&|u| u.marked < start)
        ),
        (3, 1, 1),
        "{units:?}"
    );
    // The job's log line says the same.
    let said = Units::read(&toy.root.join("target"), Duration::from_secs(60))
        .unwrap()
        .count(start);
    assert_eq!(
        said,
        Count {
            units: 5,
            used: 4,
            built: 1
        }
    );

    // A source that was changed after the build and is older than the mark is built again.
    Toy::set_times(&toy.root.join("target"), built);
    toy.cargo(true, &["build"]);
    let source = toy.root.join("a/src/lib.rs");
    std::fs::write(&source, "pub fn f() -> u32 {\n    2\n}\n").unwrap();
    set_modified(&source, built + DAY).unwrap();
    let said = toy.cargo(true, &["build"]);
    assert!(
        said.contains("Compiling a ") && said.contains("Compiling b "),
        "{said}"
    );
}

/// Gives the build folder three earlier days of use and says what a look finds unused.
fn idle(toy: &Toy) -> Vec<Idle> {
    let target = toy.root.join("target");
    let now = SystemTime::now();
    let since = now.duration_since(SystemTime::UNIX_EPOCH).unwrap();
    let today = since.as_secs() / DAY.as_secs();
    let days: String = (1..=4)
        .map(|before| format!("{}\n", today - before))
        .collect();
    std::fs::write(target.join(unused::DAYS), days).unwrap();
    Units::read(&target, Duration::from_secs(60))
        .unwrap()
        .note_day_and_find_idle(3, now)
        .unwrap()
        .unwrap()
        .idle
}

/// Deletes the first `steps` places of each unit, as a sweep that is stopped there.
fn delete(units: Vec<Idle>, steps: usize) {
    for unit in units {
        let gone = unit.go(|places| {
            for place in places.iter().take(steps) {
                let gone = match place.symlink_metadata() {
                    Ok(about) if about.is_dir() => std::fs::remove_dir_all(place),
                    Ok(_) => std::fs::remove_file(place),
                    Err(why) => Err(why),
                };
                gone.map_err(|why| why.to_string())?;
            }
            Ok(())
        });
        gone.unwrap();
    }
}

/// After a sweep a build of the same thing builds nothing, and a sweep that was stopped at any step leaves a folder that cargo can use.
fn build_and_sweep(old_layout: bool) {
    let toy = Toy::new(old_layout);
    let old = SystemTime::now() - 10 * DAY;
    Toy::set_times(&toy.root, old);
    let release = ["build", "--release", "-p", "a"];
    toy.cargo(true, &["build"]);
    toy.cargo(true, &["test", "--no-run", "-p", "b"]);
    toy.cargo(true, &release);
    Toy::set_times(&toy.root.join("target"), old);

    // Only the program is used, so the test program goes, and with it what the compiler keeps for the next build of our own crates.
    toy.cargo(true, &["build"]);
    let units = toy.units().len();
    delete(idle(&toy), usize::MAX);
    assert_eq!(units - toy.units().len(), 1, "the test program");
    let said = toy.cargo(true, &["build"]);
    assert!(!said.contains("Compiling"), "{said}");
    toy.cargo(true, &["test", "--no-run", "-p", "b"]);

    // Nothing of the debug build is used. Each of its units is stopped at the same step: nothing gone, the fingerprint, one more, all.
    for steps in [0, 1, 2, usize::MAX] {
        toy.cargo(true, &release);
        Toy::set_times(&toy.root.join("target"), old);
        toy.cargo(true, &release);
        let units = idle(&toy);
        assert!(units.len() >= 5, "{units:?}");
        delete(units, steps);
        let said = toy.cargo(true, &["build"]);
        assert_eq!(said.contains("Compiling a "), steps > 0, "{steps}: {said}");
        toy.cargo(true, &["test", "--no-run", "-p", "b"]);
    }
}

#[test]
fn build_a_sweep_of_the_new_layout_costs_no_build_of_what_was_used() {
    build_and_sweep(false);
}

#[test]
fn build_a_sweep_of_the_old_layout_costs_no_build_of_what_was_used() {
    build_and_sweep(true);
}

#[test]
fn build_the_new_layout_is_marked_by_what_uses_it() {
    build_and_mark(false);
}

#[test]
fn build_the_old_layout_is_marked_by_what_uses_it() {
    build_and_mark(true);
}
