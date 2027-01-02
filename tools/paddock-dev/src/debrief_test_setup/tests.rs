//! The setup with invented data: temporary folders, a fake pin script output and a fake build; no network, no cargo, no HOME.

use super::*;
use std::cell::{Cell, RefCell};
use std::time::{Duration, SystemTime};

const OLD: &str = "1.2.3";
const NEW: &str = "2.0.0";

/// A worktree with a pin script naming `version`.
fn worktree(version: &str) -> (tempfile::TempDir, Places) {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("wt");
    let script = root.join(FETCH_SCRIPT);
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    std::fs::write(&script, format!("#!/usr/bin/env sh\nVERSION={version}\n")).unwrap();
    let places = Places {
        worktree: root,
        target: d.path().join("build"),
    };
    (d, places)
}

/// A header folder of `version` in `dir` (invented content in the shape of the real header).
fn header(dir: &Path, name: &str, prefix: &str, version: &str) {
    std::fs::create_dir_all(dir).unwrap();
    let mut parts = version.split('.');
    let text = ["MAJOR", "MINOR", "PATCH"]
        .iter()
        .map(|k| format!("#define {prefix}_{k} {}\n", parts.next().unwrap()))
        .collect::<String>();
    std::fs::write(dir.join(name), text).unwrap();
}

struct Fake {
    fetched_version: String,
    fetches: Cell<u32>,
    builds: Cell<u32>,
    fetch_fails: bool,
    build_makes: bool,
    /// The newest input the fake reports (`Err` when the inputs cannot be read).
    newest: Cell<Option<Result<Option<SystemTime>, ()>>>,
    built_with: RefCell<Vec<String>>,
}

impl Fake {
    fn new(fetched_version: &str) -> Fake {
        Fake {
            fetched_version: fetched_version.into(),
            fetches: Cell::new(0),
            builds: Cell::new(0),
            fetch_fails: false,
            build_makes: true,
            newest: Cell::new(Some(Ok(Some(SystemTime::UNIX_EPOCH)))),
            built_with: RefCell::new(Vec::new()),
        }
    }
}

impl Steps for Fake {
    fn fetch(&self, script: &Path, cache: &Path) -> Result<String, String> {
        self.fetches.set(self.fetches.get() + 1);
        assert!(paddock_testkit::path::is_file(script), "the pin script is the real worktree's");
        if self.fetch_fails {
            return Err("the download failed".into());
        }
        let dir = cache.join(&self.fetched_version).join("duckdb-shared-libs-test");
        header(&dir, "duckdb_v2.h", "DUCKDB_V2_API_VERSION", &self.fetched_version);
        std::fs::write(dir.join(".verified"), b"").unwrap();
        Ok(format!(
            "export DUCKDB_LIB_DIR='{}' DUCKDB_INCLUDE_DIR='{}'\n",
            dir.display(),
            dir.display()
        ))
    }

    fn newest_input(&self, _root: &Path) -> Result<Option<SystemTime>, String> {
        self.newest.get().unwrap().map_err(|()| "cannot read the inputs".to_owned())
    }

    fn build(&self, app: &Path, target: &Path, lib: &Path, packages: &[&str]) -> Result<(), String> {
        self.builds.set(self.builds.get() + 1);
        self.built_with
            .borrow_mut()
            .push(format!("{} {} {}", app.display(), lib.display(), packages.join(",")));
        if self.build_makes {
            let debug = target.join("debug");
            std::fs::create_dir_all(&debug).unwrap();
            for p in packages {
                std::fs::write(debug.join(format!("{p}{}", std::env::consts::EXE_SUFFIX)), b"").unwrap();
            }
        }
        Ok(())
    }
}

#[test]
fn a_cold_run_fetches_builds_and_writes_the_config() {
    let (_d, places) = worktree(NEW);
    let fake = Fake::new(NEW);
    let o = setup(&places, &fake, false).unwrap();
    assert_eq!((fake.fetches.get(), fake.builds.get()), (1, 1));
    assert!(!o.lib_present && o.config_written);
    assert_eq!(o.version, NEW);
    assert!(o.lib_dir.starts_with(places.cache()), "{:?}", o.lib_dir);
    // One cargo call builds both packages, for the app, against the library it fetched.
    assert_eq!(
        fake.built_with.borrow()[0],
        format!(
            "{} {} debrief-store-worker,debrief-plugins",
            places.app().display(),
            o.lib_dir.display()
        )
    );
    // The config is valid TOML and says what the tests need.
    let table: toml::Table = std::fs::read_to_string(places.config()).unwrap().parse().unwrap();
    let env = table["env"].as_table().unwrap();
    assert_eq!(
        env["DUCKDB_LIB_DIR"].as_str().unwrap(),
        o.lib_dir.to_string_lossy().replace('\\', "/")
    );
    assert_eq!(env["DUCKDB_INCLUDE_DIR"], env["DUCKDB_LIB_DIR"]);
    assert_eq!(
        env["DEBRIEF_PLUGINS"].as_str().unwrap(),
        o.plugins.to_string_lossy().replace('\\', "/")
    );
    assert_eq!(
        table["build"]["target-dir"].as_str().unwrap(),
        places.target.to_string_lossy().replace('\\', "/")
    );
}

#[test]
fn a_second_run_fetches_nothing_and_leaves_the_config_alone() {
    let (_d, places) = worktree(NEW);
    let fake = Fake::new(NEW);
    let first = setup(&places, &fake, false).unwrap();
    let before = std::fs::metadata(places.config()).unwrap().modified().unwrap();
    let second = setup(&places, &fake, false).unwrap();
    assert_eq!(fake.fetches.get(), 1, "a verified copy of the pinned version is used as it is");
    assert!(second.lib_present && !second.config_written);
    assert_eq!(second.env, first.env);
    assert_eq!(std::fs::metadata(places.config()).unwrap().modified().unwrap(), before);
    // Nothing could have changed: the build is not started again.
    assert_eq!((fake.builds.get(), first.built, second.built), (1, true, false));
}

/// A finished cold run, then the fake's state changed by `change`, then a second run: whether the second built.
fn second_run_builds(change: impl FnOnce(&Fake, &Places)) -> bool {
    let (_d, places) = worktree(NEW);
    let fake = Fake::new(NEW);
    setup(&places, &fake, false).unwrap();
    change(&fake, &places);
    setup(&places, &fake, false).unwrap().built
}

#[test]
fn a_source_newer_than_the_last_good_build_builds_again() {
    let later = SystemTime::now() + Duration::from_secs(3600);
    assert!(second_run_builds(|f, _| f.newest.set(Some(Ok(Some(later))))));
}

#[test]
fn a_build_whose_inputs_cannot_be_read_is_not_taken_as_up_to_date() {
    assert!(second_run_builds(|f, _| f.newest.set(Some(Err(())))));
    assert!(second_run_builds(|f, _| f.newest.set(Some(Ok(None)))));
}

#[test]
fn a_missing_binary_or_stamp_or_a_stamp_for_another_library_builds_again() {
    assert!(second_run_builds(
        |_, p| std::fs::remove_file(p.debug_exe("debrief-plugins")).unwrap()
    ));
    assert!(second_run_builds(|_, p| std::fs::remove_file(p.stamp()).unwrap()));
    assert!(second_run_builds(
        |_, p| std::fs::write(p.stamp(), "libduckdb /elsewhere\n").unwrap()
    ));
}

#[test]
fn a_failed_build_leaves_no_stamp_so_the_next_run_builds() {
    let (_d, places) = worktree(NEW);
    let mut fake = Fake::new(NEW);
    fake.build_makes = false;
    setup(&places, &fake, false).unwrap_err();
    assert!(!places.stamp().try_exists().unwrap());
}

#[test]
fn the_build_decision_table() {
    let t = |s: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(s);
    let want = "w";
    assert_eq!(
        build_reason(true, Some(("w", t(10))), want, Some(t(10))),
        None,
        "an input as old as the stamp is not newer"
    );
    assert_eq!(build_reason(true, Some(("w", t(10))), want, Some(t(5))), None);
    assert!(build_reason(true, Some(("w", t(10))), want, Some(t(11))).is_some());
    assert!(build_reason(true, Some(("x", t(10))), want, Some(t(1))).is_some());
    assert!(build_reason(true, None, want, Some(t(1))).is_some());
    assert!(build_reason(false, Some(("w", t(10))), want, Some(t(1))).is_some());
    assert!(build_reason(true, Some(("w", t(10))), want, None).is_some());
}

#[test]
fn a_copy_of_another_version_is_not_used_when_the_pin_moves() {
    let (_d, places) = worktree(NEW);
    // An earlier pin's copy sits in the cache; the script now pins another version.
    let old = places.cache().join(OLD).join("duckdb-shared-libs-test");
    header(&old, "duckdb_v2.h", "DUCKDB_V2_API_VERSION", OLD);
    std::fs::write(old.join(".verified"), b"").unwrap();
    let fake = Fake::new(NEW);
    let o = setup(&places, &fake, false).unwrap();
    assert_eq!(fake.fetches.get(), 1);
    assert_ne!(o.lib_dir, old);
}

#[test]
fn an_unverified_or_wrong_header_copy_is_not_present() {
    let (_d, places) = worktree(NEW);
    let dir = places.cache().join(NEW).join("a");
    header(&dir, "duckdb_v2.h", "DUCKDB_V2_API_VERSION", NEW);
    assert_eq!(
        present_lib(&places.cache(), NEW),
        None,
        "no .verified marker: the fetch did not finish"
    );
    std::fs::write(dir.join(".verified"), b"").unwrap();
    assert_eq!(present_lib(&places.cache(), NEW), Some(dir.clone()));
    header(&dir, "duckdb_v2.h", "DUCKDB_V2_API_VERSION", OLD);
    assert_eq!(present_lib(&places.cache(), NEW), None, "its header says another version");
}

/// DuckDB 2.0.1 ships a header that says 2.0.0: it names the version of the interface, which a repair release leaves as it is.
#[test]
fn a_repair_release_whose_header_says_an_older_patch_is_the_pinned_one() {
    const PINNED: &str = "2.0.1";
    let (_d, places) = worktree(PINNED);
    struct OldHeader(Fake);
    impl Steps for OldHeader {
        fn fetch(&self, script: &Path, cache: &Path) -> Result<String, String> {
            let out = self.0.fetch(script, cache)?;
            header(&exported_lib_dir(&out).unwrap(), "duckdb_v2.h", "DUCKDB_V2_API_VERSION", "2.0.0");
            Ok(out)
        }
        fn newest_input(&self, r: &Path) -> Result<Option<SystemTime>, String> {
            self.0.newest_input(r)
        }
        fn build(&self, a: &Path, t: &Path, l: &Path, p: &[&str]) -> Result<(), String> {
            self.0.build(a, t, l, p)
        }
    }
    let steps = OldHeader(Fake::new(PINNED));
    let first = setup(&places, &steps, false).unwrap();
    assert_eq!((first.version.as_str(), first.lib_present), (PINNED, false));
    let second = setup(&places, &steps, false).unwrap();
    assert!(second.lib_present, "the copy is found again");
    assert_eq!(steps.0.fetches.get(), 1, "and not fetched a second time");
}

#[test]
fn a_header_fits_a_pin_of_the_same_first_two_numbers_only() {
    for (header, pinned, fits) in [
        ("2.0.0", "2.0.0", true),
        ("2.0.0", "2.0.1", true),
        ("2.0.0", "2.0.12", true),
        ("2.0.0", "2.1.0", false),
        ("2.1.0", "2.0.1", false),
        ("1.5.6", "2.0.1", false),
        ("2.0.0", "2.0", false),
        ("2.0.0", "", false),
        ("", "", false),
    ] {
        assert_eq!(header_fits(header, pinned), fits, "{header:?} and the pin {pinned:?}");
    }
}

#[test]
fn a_fetch_that_yields_another_version_fails_and_writes_nothing() {
    let (_d, places) = worktree(NEW);
    let fake = Fake::new(NEW);
    // The script's exports name a folder whose header is not the pin.
    struct Wrong(Fake);
    impl Steps for Wrong {
        fn fetch(&self, script: &Path, cache: &Path) -> Result<String, String> {
            let out = self.0.fetch(script, cache)?;
            let dir = exported_lib_dir(&out).unwrap();
            header(&dir, "duckdb_v2.h", "DUCKDB_V2_API_VERSION", OLD);
            Ok(out)
        }
        fn newest_input(&self, r: &Path) -> Result<Option<SystemTime>, String> {
            self.0.newest_input(r)
        }
        fn build(&self, a: &Path, t: &Path, l: &Path, p: &[&str]) -> Result<(), String> {
            self.0.build(a, t, l, p)
        }
    }
    let wrong = Wrong(fake);
    let err = setup(&places, &wrong, false).unwrap_err();
    assert!(format!("{err:?}").contains("not the pinned"), "{err:?}");
    assert_eq!(wrong.0.builds.get(), 0, "nothing is built against another DuckDB");
    assert!(!places.config().try_exists().unwrap());
}

#[test]
fn a_failed_download_is_an_error_with_the_next_step_and_no_config() {
    let (_d, places) = worktree(NEW);
    let mut fake = Fake::new(NEW);
    fake.fetch_fails = true;
    let err = setup(&places, &fake, false).unwrap_err();
    let text = format!("{err:?}");
    assert!(
        text.contains("Could not get libduckdb 2.0.0") && text.contains("download failed"),
        "{text}"
    );
    assert_eq!(fake.builds.get(), 0);
    assert!(
        !places.config().try_exists().unwrap(),
        "a setup that cannot confirm itself leaves no config (ER-33)"
    );
}

#[test]
fn a_build_that_makes_no_binary_is_an_error_not_a_pass() {
    let (_d, places) = worktree(NEW);
    let mut fake = Fake::new(NEW);
    fake.build_makes = false;
    let err = setup(&places, &fake, false).unwrap_err();
    assert!(format!("{err:?}").contains("is missing"), "{err:?}");
    assert!(!places.config().try_exists().unwrap());
}

#[test]
fn print_writes_no_config_and_names_the_three_variables() {
    let (_d, places) = worktree(NEW);
    let o = setup(&places, &Fake::new(NEW), true).unwrap();
    assert!(!o.config_written && !places.config().try_exists().unwrap());
    let keys: Vec<&str> = o.env.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["DUCKDB_LIB_DIR", "DUCKDB_INCLUDE_DIR", "DEBRIEF_PLUGINS"]);
}

#[test]
fn nothing_is_written_outside_the_worktree_and_the_build_folder() {
    let (d, places) = worktree(NEW);
    setup(&places, &Fake::new(NEW), false).unwrap();
    let mut top: Vec<String> = std::fs::read_dir(d.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    top.sort();
    assert_eq!(top, ["build", "wt"]);
}

#[test]
fn the_config_keeps_awkward_paths_intact() {
    let t = Path::new("a b/\"q\"/t");
    let text = render_config(t, Path::new("l\\x"), Some(Path::new("p")));
    let table: toml::Table = text.parse().unwrap();
    assert_eq!(table["build"]["target-dir"].as_str().unwrap(), "a b/\"q\"/t");
    assert_eq!(table["env"]["DUCKDB_LIB_DIR"].as_str().unwrap(), "l/x");
}

#[test]
fn the_header_version_prefers_the_v2_header_as_the_ci_script_does() {
    let d = tempfile::tempdir().unwrap();
    assert!(header_version(d.path()).unwrap_err().contains("duckdb.h"));
    header(d.path(), "duckdb.h", "DUCKDB_API_VERSION", "1.5.6");
    assert_eq!(header_version(d.path()).as_deref(), Ok("1.5.6"));
    header(d.path(), "duckdb_v2.h", "DUCKDB_V2_API_VERSION", "2.0.0");
    assert_eq!(header_version(d.path()).as_deref(), Ok("2.0.0"));
    std::fs::write(d.path().join("duckdb_v2.h"), "#define DUCKDB_V2_API_VERSION_MAJOR 2\n").unwrap();
    let why = header_version(d.path()).unwrap_err();
    assert!(why.ends_with("duckdb_v2.h has no DUCKDB_V2_API_VERSION_MINOR"), "{why}");
    // One that is there and can't be read is not "there is none": the older header would name another version.
    std::fs::remove_file(d.path().join("duckdb_v2.h")).unwrap();
    std::fs::create_dir(d.path().join("duckdb_v2.h")).unwrap();
    assert!(header_version(d.path()).unwrap_err().contains("duckdb_v2.h"));
}

/// Each of these was "there is none" before, without a word. The next step is the same: fetch or build again.
#[test]
fn what_cannot_be_looked_at_is_made_again() {
    let (_d, places) = worktree(NEW);
    std::fs::create_dir_all(places.cache()).unwrap();
    std::fs::write(places.cache().join(NEW), "a file where the copies stand").unwrap();
    assert_eq!(present_lib(&places.cache(), NEW), None);
    assert!(second_run_builds(|_, p| {
        std::fs::remove_file(p.stamp()).unwrap();
        std::fs::create_dir(p.stamp()).unwrap();
    }));
}

#[test]
fn an_input_that_cannot_be_looked_at_is_an_error_and_a_deleted_one_is_not() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("a"), "").unwrap();
    let newest = |files: &[&str]| newest_of(d.path(), files.iter().map(|f| (*f).to_string()));
    assert!(newest(&["a", "deleted"]).unwrap().is_some());
    assert_eq!(newest(&["deleted"]), Ok(None));
    // A name with a zero byte can't be looked at on any system.
    assert!(newest(&["a", "b\0"]).unwrap_err().contains("cannot be looked at"));
}

#[test]
fn the_pin_is_read_from_the_script_ci_runs() {
    // The real script of this tree, through the same reader: a rename of the line or the file fails here, not on a developer's machine.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let script = std::fs::read_to_string(root.join(FETCH_SCRIPT)).unwrap();
    let v = pinned_version(&script).unwrap();
    assert!(v.split('.').count() == 3 && v.split('.').all(|p| p.parse::<u32>().is_ok()), "{v}");
    assert!(pinned_version("no pin here").is_err());
    assert!(pinned_version("VERSION=$(evil)\n").is_err());
}

#[test]
fn the_export_line_names_the_library_folder() {
    assert_eq!(
        exported_lib_dir("export DUCKDB_LIB_DIR='x/y' DUCKDB_INCLUDE_DIR='x/y'\n"),
        Some(PathBuf::from("x/y"))
    );
    assert_eq!(exported_lib_dir("nothing"), None);
    assert_eq!(exported_lib_dir("export DUCKDB_LIB_DIR=''"), None);
}

/// The real build: what `cargo` ends with is what the setup hears.
#[test]
fn a_build_that_fails_is_a_failure_of_the_setup() {
    let d = tempfile::tempdir().unwrap();
    for code in [0, 3] {
        let cargo = paddock_testkit::StandIn::new(d.path(), &format!("cargo-{code}"))
            .answers(paddock_testkit::Actions::new().exit(code))
            .install()
            .unwrap();
        let real = Real {
            root: d.path().to_path_buf(),
            env: HashMap::from([("PADDOCK_DEV_TARGETS".to_string(), d.path().join("dt").display().to_string())]),
            cargo: cargo.program().display().to_string(),
            stop: Arc::default(),
        };
        let built = real.build(d.path(), &d.path().join("target"), d.path(), &["x"]);
        assert_eq!(built.is_ok(), code == 0, "{built:?}");
    }
}
