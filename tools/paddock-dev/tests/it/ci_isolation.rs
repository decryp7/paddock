//! `dev ci isolation` (RT-1) as a real process, over the real slot holder: acquire,
//! a kept folder, release, and the sweep, plus the layouts of the ADR 0025 amendment of 2026-11-10 (`{src}` and retired layouts).
//! The cases of the contract live in conformance/test/job-isolation.test.mjs (`ISOLATION_CMD=<this binary>`). Unix only, like isolation.rs: the Windows host jobs run the real thing on every run.
// windows-twin: ci_isolation_windows.rs
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Output;

const AMENDED: &str =
    "target target-{name}-{src}-{slot} slot\nsrc src/{name}-{slot} slot\ntools tools shared\n# retired: target-{name}-{slot} 2026-11-10\n";

struct Host {
    ci: PathBuf,
    home: PathBuf,
    temp: PathBuf,
    env_file: PathBuf,
    tables: PathBuf,
    /// The settings of the machine besides the usual ones ([`Host::set`]).
    settings: Vec<(&'static str, &'static str)>,
}

impl Host {
    fn new(root: &Path, kept: &str) -> Host {
        let root = paddock_env::winpath::real(root).unwrap();
        let home = root.join("home");
        let temp = root.join("work/0123456789abcdef/tmp");
        let tables = root.join("tables");
        for d in [&home, &temp, &tables] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(tables.join("kept-folders.txt"), kept).unwrap();
        std::fs::write(tables.join("ports.txt"), "sccache 4227 1 1\n").unwrap();
        let env_file = root.join("work/0123456789abcdef/github-env");
        std::fs::write(&env_file, "").unwrap();
        Host {
            ci: home.join(".paddock-ci"),
            home,
            temp,
            env_file,
            tables,
            settings: Vec::new(),
        }
    }

    /// A setting of the machine, for every command of the test. One that only a single step got left the other steps to the usual value, and
    /// the test was right for another reason than it said (twice in roadmap 1714 and 1879), so [`Host::run`] refuses that.
    fn set(mut self, name: &'static str, value: &'static str) -> Host {
        self.settings.push((name, value));
        self
    }

    fn exported(&self) -> HashMap<String, String> {
        let all: HashMap<String, String> = std::fs::read_to_string(&self.env_file)
            .unwrap()
            .lines()
            .filter_map(|l| l.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())))
            .collect();
        let sockets = all.get("PADDOCK_SOCKET_BASE");
        assert!(sockets.is_none_or(|s| Path::new(s).starts_with(&self.home)), "{sockets:?}");
        all
    }

    fn run(&self, args: &[&str], envs: &[(&str, &str)], later: bool) -> Output {
        for (name, _) in envs {
            assert!(
                !["PADDOCK_CI_KEEP_SLOTS", "PADDOCK_CI_SLOTS"].contains(name),
                "{name} is the machine's: use Host::set"
            );
        }
        let mut cmd = crate::dev_bin::command();
        cmd.args(["ci", "isolation"])
            .args(args)
            .env("HOME", &self.home)
            .env("RUNNER_OS", "macOS")
            .env("RUNNER_TEMP", &self.temp)
            .env("GITHUB_ENV", &self.env_file)
            .env("PADDOCK_CI_TABLES", &self.tables)
            .env("PADDOCK_CI_SLOTS", "3")
            .env("PADDOCK_CI_KEEP_SLOTS", "1")
            // ER-14: `dev disk check` must not depend on the real disk of the machine running the tests.
            .env("PADDOCK_DISK_WARN_GIB", "0")
            .env("PADDOCK_DISK_REFUSE_GIB", "0")
            .env("PADDOCK_DISK_INDEX", self.home.join("disk-index.sqlite"))
            // Its default is the machine's `/tmp`, where a sweep deletes the socket folders of ended jobs.
            .env("PADDOCK_SOCKET_ROOT", &self.home);
        cmd.envs(self.settings.iter().copied());
        if later {
            cmd.envs(self.exported());
        }
        cmd.envs(envs.iter().copied());
        cmd.output().unwrap()
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn acquires_uses_releases_and_sweeps_with_the_real_binary() {
    let d = tempfile::tempdir().unwrap();
    let h = Host::new(d.path(), "target target-{name}-{slot} slot\ntools tools shared\n");
    std::fs::create_dir_all(h.ci.join("target-old-s3")).unwrap();
    let acq = h.run(&["acquire"], &[], false);
    assert!(acq.status.success(), "{}", text(&acq.stderr));
    assert!(acq.stdout.is_empty(), "messages go to stderr");
    let env = h.exported();
    assert_eq!(env.get("PADDOCK_CI_SLOT").map(String::as_str), Some("s1"));
    assert!(env.get("PADDOCK_CI_SLOT_TOKEN").is_some_and(|t| !t.is_empty()));
    assert_eq!(
        env.get("PADDOCK_DEV").map(String::as_str),
        Some(crate::dev_bin::PATH),
        "the job pins this very binary"
    );
    assert!(
        !h.ci.join("target-old-s3").try_exists().unwrap(),
        "the sweep removed the idle slot's folder under its lock"
    );
    let st = h.run(&["status"], &[], true);
    assert!(text(&st.stdout).contains("s1 busy: job folder"), "{}", text(&st.stdout));

    let path = h.run(&["path", "target", "x-app"], &[], true);
    assert_eq!(text(&path.stdout).trim(), h.ci.join("target-x-app-s1").to_str().unwrap());
    std::fs::create_dir_all(h.ci.join("target-y-s2")).unwrap();
    let rel = h.run(&["release"], &[], true);
    assert!(rel.status.success(), "{}", text(&rel.stderr));
    assert!(!h.ci.join("target-y-s2").try_exists().unwrap());
    assert!(h.ci.join("target-x-app-s1").try_exists().unwrap(), "the kept slot's folder stays");
    assert!(text(&h.run(&["status"], &[], false).stdout).contains("s1 free"));
}

/// Slot affinity through the whole path: the runner's workflow, job and OS become the slot's key, and the slot the job took is
/// recorded under it (`<ci-home>/slots/last/<key>`), so the next job of that kind asks for it first. Without a workflow name there is no key.
#[test]
fn acquire_records_the_slot_under_the_jobs_workflow_job_and_os() {
    let d = tempfile::tempdir().unwrap();
    let h = Host::new(d.path(), "target target-{name}-{slot} slot\ntools tools shared\n");
    let envs = [("GITHUB_WORKFLOW", "CI"), ("GITHUB_JOB", "crate")];
    let acq = h.run(&["acquire"], &envs, false);
    assert!(acq.status.success(), "{}", text(&acq.stderr));
    assert_eq!(h.exported().get("PADDOCK_CI_SLOT").map(String::as_str), Some("s1"));
    let last = h.ci.join("slots/last/CI_crate_macOS");
    assert_eq!(
        std::fs::read_to_string(&last).unwrap().trim(),
        "s1",
        "the record of the kind `CI/crate/macOS`"
    );
    let rel = h.run(&["release"], &[], true);
    assert!(rel.status.success(), "{}", text(&rel.stderr));
    std::fs::remove_dir_all(h.ci.join("slots/last")).unwrap();
    let acq = h.run(&["acquire"], &[], false);
    assert!(acq.status.success(), "{}", text(&acq.stderr));
    assert!(
        !h.ci.join("slots/last").try_exists().unwrap(),
        "no workflow name: no key, no record"
    );
}

/// The job folders outside the temp folder of a test stay, whatever variable names them; made-up ones, and the answer says why.
#[test]
fn a_test_run_deletes_no_job_folder_outside_the_temp_folder() {
    let d = tempfile::tempdir().unwrap();
    let h = Host::new(d.path(), AMENDED);
    let outside = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = paddock_env::winpath::real(outside.path()).unwrap();
    let (socket, job) = (root.join("pd-1"), root.join("job-1"));
    for f in [&socket, &job] {
        std::fs::create_dir_all(f).unwrap();
        std::fs::write(f.join("data"), "x").unwrap();
    }
    for owner in [socket.join(".owner"), root.join("job-1.owner")] {
        std::fs::write(owner, "/no/such/job\n").unwrap();
    }
    let at = root.to_str().unwrap();
    let envs = [
        ("PADDOCK_SOCKET_ROOT", at),
        ("PADDOCK_INTERNAL_TMP_ROOT", at),
        ("PADDOCK_SOCKET_BASE", socket.to_str().unwrap()),
        ("PADDOCK_JOB_TEMP", job.to_str().unwrap()),
    ];
    for command in ["sweep", "remove"] {
        let out = h.run(&["tmpdir", command], &envs, false);
        let said = text(&out.stderr);
        assert!(
            socket.join("data").try_exists().unwrap()
                && job.join("data").try_exists().unwrap()
                && root.join("job-1.owner").try_exists().unwrap(),
            "{command}: {said}"
        );
        assert_eq!(said.matches("is outside the temp folder").count(), 2, "{command}: {said}");
        assert!(!said.contains("removed"), "{command}: {said}");
    }
}

#[test]
fn the_amended_layouts_key_by_source_retire_old_folders_once_and_never_retire_a_current_one() {
    let d = tempfile::tempdir().unwrap();
    let h = Host::new(d.path(), AMENDED).set("PADDOCK_CI_KEEP_SLOTS", "2");
    let (a, b) = (d.path().join("root-a"), d.path().join("root-b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let acq = h.run(&["acquire"], &[], false);
    assert!(acq.status.success(), "{}", text(&acq.stderr));

    let no_src = h.run(&["path", "target", "pitwall-app"], &[], true);
    assert_eq!(no_src.status.code(), Some(1));
    assert!(text(&no_src.stderr).contains("--source"), "{}", text(&no_src.stderr));
    let pa = text(
        &h.run(&["path", "target", "pitwall-app", "--source", a.to_str().unwrap()], &[], true)
            .stdout,
    );
    let pb = text(
        &h.run(&["path", "target", "pitwall-app", "--source", b.to_str().unwrap()], &[], true)
            .stdout,
    );
    assert_ne!(pa, pb, "two roots, two folders");
    let (pa, pb) = (pa.trim().to_string(), pb.trim().to_string());
    assert!(paddock_testkit::path::is_dir(Path::new(&pa)) && paddock_testkit::path::is_dir(Path::new(&pb)));

    // owns: yes for this slot's folder, no for another slot's, and for a folder with a source of the wrong shape (no `?*` is needed
    // to be strict here: the answer is by layout).
    assert!(h.run(&["owns", &pa, "target"], &[], true).status.success());
    let other = h.ci.join("target-pitwall-app-0123456789-s2");
    std::fs::create_dir_all(&other).unwrap();
    assert!(
        !h.run(&["owns", other.to_str().unwrap(), "target"], &[], true).status.success(),
        "another slot's folder"
    );

    // The sweep of idle slots: an old-layout folder of slot 2 is retired; a current folder (hyphenated name) of slot 2 is above the kept
    // slot, so it goes by the slot rule, and the same-looking folder of slot 1 (held, fresh) stays.
    let old_layout = h.ci.join("target-pitwall-app-s2");
    std::fs::create_dir_all(&old_layout).unwrap();
    let swept = h.run(&["sweep-slot"], &[("PADDOCK_CI_IDLE_SLOT", "s2")], true);
    assert!(swept.status.success(), "{}", text(&swept.stderr));
    let said = text(&swept.stderr);
    assert!(said.contains("removed target-pitwall-app-s2 (retired layout"), "{said}");
    assert!(
        !said.contains("0123456789-s2"),
        "a current folder inside the kept slots is never taken for a retired one: {said}"
    );
    assert!(!old_layout.try_exists().unwrap() && other.try_exists().unwrap() && Path::new(&pa).try_exists().unwrap());
}

#[test]
fn the_engine_reads_every_name_from_the_data_files() {
    // A table that names nothing of Paddock: the commands work on it all the same.
    let d = tempfile::tempdir().unwrap();
    let h = Host::new(d.path(), "cache cachedir/{name}-{slot} slot\n");
    std::fs::write(h.tables.join("ports.txt"), "thing 9000 2 10\n").unwrap();
    let acq = h.run(&["acquire"], &[], false);
    assert!(acq.status.success(), "{}", text(&acq.stderr));
    let p = h.run(&["path", "cache", "n1"], &[], true);
    assert_eq!(text(&p.stdout).trim(), h.ci.join("cachedir/n1-s1").to_str().unwrap());
    assert_eq!(text(&h.run(&["port", "thing"], &[], true).stdout).trim(), "9000");
    assert_eq!(
        text(&h.run(&["port", "thing"], &[("PADDOCK_CI_SLOT", "s3")], true).stdout).trim(),
        "9020"
    );
    let pat = h.run(&["pattern", "[/\\\\]elsewhere[/\\\\]job-{slot}"], &[], true);
    assert_eq!(
        pat.status.code(),
        Some(1),
        "a stem the table does not declare does not anchor {{slot}}"
    );
    let ok = h.run(&["pattern", "[/\\\\]cachedir[/\\\\]n1-{slot}"], &[], true);
    assert!(ok.status.success(), "{}", text(&ok.stderr));
    let rel = h.run(&["release"], &[], true);
    assert!(rel.status.success(), "{}", text(&rel.stderr));
}

#[test]
fn the_source_key_is_one_command_and_matches_the_folder_path_makes() {
    let d = tempfile::tempdir().unwrap();
    let h = Host::new(d.path(), AMENDED);
    let root = d.path().join("root-a");
    std::fs::create_dir_all(&root).unwrap();
    assert!(h.run(&["acquire"], &[], false).status.success());
    let key = text(&h.run(&["source-key", root.to_str().unwrap()], &[], true).stdout);
    let key = key.trim();
    assert_eq!(key.len(), 10);
    assert!(key.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()), "{key}");
    let p = text(
        &h.run(&["path", "target", "x", "--source", root.to_str().unwrap()], &[], true)
            .stdout,
    );
    assert!(p.trim().ends_with(&format!("target-x-{key}-s1")), "{p}");
    assert_eq!(h.run(&["source-key", "/no/such/folder"], &[], true).status.code(), Some(1));
}

#[test]
fn a_table_with_an_unknown_placeholder_stops_acquire_before_a_slot_is_taken_and_names_the_line() {
    let d = tempfile::tempdir().unwrap();
    let h = Host::new(d.path(), "src src/{name}-{slot} slot\ntarget target-{name}-{arch}-{slot} slot\n");
    let acq = h.run(&["acquire"], &[], false);
    assert_eq!(acq.status.code(), Some(1));
    let e = text(&acq.stderr);
    assert!(
        e.contains("::error::job-isolation: kept-folders.txt line 2") && e.contains("{arch}"),
        "{e}"
    );
    assert!(
        text(&h.run(&["status"], &[], false).stdout).contains("s1 free"),
        "no slot was taken"
    );
}

#[test]
fn release_gives_the_slot_back_even_when_the_tables_have_become_unreadable() {
    let d = tempfile::tempdir().unwrap();
    let h = Host::new(d.path(), "target target-{name}-{slot} slot\n");
    assert!(h.run(&["acquire"], &[], false).status.success());
    std::fs::write(h.tables.join("kept-folders.txt"), "target target-{name}-{arch}-{slot} slot\n").unwrap();
    let rel = h.run(&["release"], &[], true);
    assert_eq!(rel.status.code(), Some(1), "the table error is reported");
    assert!(
        text(&h.run(&["status"], &[], false).stdout).contains("s1 free"),
        "but the slot is free"
    );
}

#[test]
fn a_disk_that_cannot_be_measured_is_said_so_and_empties_no_slot() {
    let d = tempfile::tempdir().unwrap();
    let h = Host::new(d.path(), "target target-{name}-{slot} slot\n").set("PADDOCK_CI_KEEP_SLOTS", "3");
    let idle = h.ci.join("target-idle-s3");
    std::fs::create_dir_all(&idle).unwrap();
    let acq = h.run(
        &["acquire"],
        &[("PADDOCK_DF", "/usr/bin/false"), ("PADDOCK_DISK_REFUSE_GIB", "50")],
        false,
    );
    assert!(acq.status.success(), "{}", text(&acq.stderr));
    let e = text(&acq.stderr);
    assert!(
        e.contains("::warning::job-isolation: free disk on ") && e.contains("not measured (") && e.contains("no idle slot was emptied"),
        "{e}"
    );
    assert!(idle.try_exists().unwrap());
}

/// A build folder of the job's own slot: unit 1 was used today, units 2 and 3 were not on any of the last days.
struct BuildFolder {
    path: PathBuf,
    /// Where the files of units 1, 2 and 3 are.
    units: [PathBuf; 3],
}

impl BuildFolder {
    fn new(h: &Host, name: &str, days_before: u64) -> BuildFolder {
        use paddock_env::file_time::set_modified;
        use std::time::{Duration, SystemTime, UNIX_EPOCH};
        let path = h.ci.join(name);
        let now = SystemTime::now();
        let day = Duration::from_secs(24 * 3600);
        let units = ["1", "2", "3"].map(|n| path.join("debug/build/a").join(format!("{n:0>16}")));
        for (unit, marked) in units.iter().zip([now, now - 30 * day, now - 30 * day]) {
            let print = unit.join("fingerprint");
            std::fs::create_dir_all(&print).unwrap();
            for (file, text, time) in [
                ("lib-a", "0100000000000000", marked),
                ("lib-a.json", "{\"deps\":[]}", now - 40 * day),
            ] {
                std::fs::write(print.join(file), text).unwrap();
                set_modified(&print.join(file), time).unwrap();
            }
            for dir in [&print, unit] {
                set_modified(dir, now - 40 * day).unwrap();
            }
        }
        std::fs::write(path.join("debug/.cargo-lock"), "").unwrap();
        let today = now.duration_since(UNIX_EPOCH).unwrap().as_secs() / day.as_secs();
        let days: String = (1..=days_before).map(|n| format!("{}\n", today - n)).collect();
        std::fs::write(path.join(".devkit-used-days"), days).unwrap();
        BuildFolder { path, units }
    }

    fn stay(&self) -> [bool; 3] {
        self.units.each_ref().map(|u| u.join("fingerprint/lib-a").try_exists().unwrap())
    }
}

/// One job on a host whose table says `unused`: what its release says of the build folder.
fn job_with_a_build_folder(h: &Host, f: &BuildFolder) -> String {
    std::fs::write(&h.env_file, "").unwrap();
    let began = h.temp.join("build-folder-began");
    std::fs::write(&began, "").unwrap();
    paddock_env::file_time::set_modified(&began, std::time::SystemTime::now() - std::time::Duration::from_secs(3600)).unwrap();
    assert!(h.run(&["acquire"], &[], false).status.success());
    assert!(f.stay()[0], "the folder is there before the step that this is about");
    let envs = [
        ("PADDOCK_BUILD_FOLDER", f.path.to_str().unwrap()),
        ("__CARGO_TEST_CHANNEL_OVERRIDE_DO_NOT_USE_THIS", "nightly"),
    ];
    let rel = h.run(&["release"], &envs, true);
    let said = text(&rel.stderr);
    assert!(rel.status.success(), "a sweep never fails a job: {said}");
    said
}

#[test]
fn a_job_deletes_the_units_that_no_job_uses_any_more() {
    let d = tempfile::tempdir().unwrap();
    let h = Host::new(d.path(), "target target-{name}-{slot} slot unused-days=3 delete=on\n");
    let f = BuildFolder::new(&h, "target-app-s1", 4);
    let said = job_with_a_build_folder(&h, &f);
    assert!(
        said.contains("2 of 3 units were used on none of the last 3 days before today on which the folder was used, counted from 20")
            && said.contains("; 2 were deleted\n")
            && said.contains("build folder target-app-s1: 3 units, 1 used by this job, 0 of them built by it\n"),
        "{said}"
    );
    assert_eq!(f.stay(), [true, false, false], "{said}");
    assert_eq!(std::fs::read_dir(h.ci.join(".going/s1")).unwrap().count(), 0, "{said}");
    // The same day again: only what it used.
    let said = job_with_a_build_folder(&h, &f);
    assert!(said.contains("1 units, 1 used by this job") && !said.contains("days"), "{said}");
}

/// Each of these keeps every unit, and the job says why.
#[test]
fn a_job_deletes_no_unit_without_a_reason() {
    use paddock_env::held_lock::{HeldLock, Mode};
    let on = "target target-{name}-{slot} slot unused-days=3 delete=on\n";
    let off = "target target-{name}-{slot} slot unused-days=3 delete=off\n";
    let d = tempfile::tempdir().unwrap();
    let case = |name: &str, table: &str, folder: &str, days: u64, prepare: &dyn Fn(&BuildFolder) -> Option<HeldLock>| {
        let root = d.path().join(name);
        std::fs::create_dir(&root).unwrap();
        let h = Host::new(&root, table).set("PADDOCK_CI_KEEP_SLOTS", "3");
        let f = BuildFolder::new(&h, folder, days);
        let _held = prepare(&f);
        // The other slots keep their folders, so only this step could take something.
        let said = job_with_a_build_folder(&h, &f);
        assert_eq!(f.stay(), [true; 3], "{name}: {said}");
        said
    };
    let nothing = |_: &BuildFolder| None;
    let said = case("off", off, "target-app-s1", 4, &nothing);
    assert!(
        said.contains("2 of 3 units") && said.contains("Nothing was deleted (`delete=off`"),
        "{said}"
    );
    let said = case("days", on, "target-app-s1", 3, &nothing);
    assert!(
        said.contains("it was used on 4 day(s), counted from 20") && said.contains("After 1 more such day(s) the unused"),
        "{said}"
    );
    let said = case("slot", on, "target-app-s2", 4, &nothing);
    assert!(
        said.contains("no unused build file goes: it is no kept build folder of this job's slot"),
        "{said}"
    );
    let said = case("lock", on, "target-app-s1", 4, &|f| {
        let lock = std::fs::File::options()
            .read(true)
            .write(true)
            .open(f.path.join("debug/.cargo-lock"));
        HeldLock::try_lock(lock.unwrap(), Mode::Exclusive).unwrap()
    });
    assert!(
        said.contains("no unused build file goes: ") && said.contains("is held by a build"),
        "{said}"
    );
    let said = case("days unread", on, "target-app-s1", 4, &|f| {
        std::fs::write(f.path.join(".devkit-used-days"), "x\n").unwrap();
        None
    });
    assert!(
        said.contains("no unused build file goes: ") && said.contains("Delete it, then the days are counted"),
        "{said}"
    );
}

/// Idle slots are emptied below the very level at which a job is refused (roadmap 1714): they were emptied below 30 GiB only, so with
/// 30 to 50 GiB free every job was refused and nothing went.
#[test]
fn a_job_is_refused_for_the_disk_only_after_the_idle_slots_are_emptied() {
    let d = tempfile::tempdir().unwrap();
    let h = Host::new(d.path(), "target target-{name}-{slot} slot\n").set("PADDOCK_CI_KEEP_SLOTS", "3");
    let df = |gib: u64| {
        paddock_testkit::StandIn::new(d.path(), &format!("df-{gib}"))
            .stdout("Filesystem 1024-blocks Used Available Capacity Mounted on")
            .stdout(&format!("disk 1 1 {} 1% /", gib << 20))
            .install()
            .unwrap()
            .program()
            .display()
            .to_string()
    };
    let idle = h.ci.join("target-idle-s3");
    for (free, refuse, code, stays) in [(50, "", 0, true), (49, "", 1, false), (49, "49", 0, true)] {
        std::fs::create_dir_all(&idle).unwrap();
        let env = [("PADDOCK_DF", &*df(free)), ("PADDOCK_DISK_REFUSE_GIB", refuse)];
        let acq = h.run(&["acquire"], &env, false);
        let e = text(&acq.stderr);
        assert_eq!(
            (acq.status.code(), idle.try_exists().unwrap()),
            (Some(code), stays),
            "{free} GiB free, level {refuse:?}: {e}"
        );
        assert_eq!(e.matches("::error::").count(), usize::from(code == 1), "one refusal: {e}");
        if code == 0 {
            assert!(h.run(&["release"], &[], true).status.success());
        }
        assert!(text(&h.run(&["status"], &[], false).stdout).contains("s1 free"));
        std::fs::write(&h.env_file, "").unwrap();
    }
}

/// The space may lie in the slot that the job itself has just taken: the same kind of job always gets that slot again, so without this every
/// rerun was refused with the space still there (review of 68a51d1ebf). It goes last: not when the idle slots were enough.
#[test]
fn a_job_empties_its_own_slot_when_the_idle_ones_were_not_enough() {
    use paddock_testkit::{Actions, Case, StandIn};
    let d = tempfile::tempdir().unwrap();
    let h = Host::new(d.path(), "target target-{name}-{slot} slot\n").set("PADDOCK_CI_KEEP_SLOTS", "3");
    let (own, idle) = (h.ci.join("target-app-s1"), h.ci.join("target-app-s3"));
    let free = |gib: u64| {
        Actions::new()
            .stdout("Filesystem 1024-blocks Used Available Capacity Mounted on")
            .stdout(&format!("disk 1 1 {} 1% /", gib << 20))
    };
    // 45 GiB are free until `space` has gone.
    let df = |name: &str, space: &Path| {
        StandIn::new(d.path(), name)
            .answers(free(100))
            .when(&Case::new().file_exists(space), free(45))
            .install()
            .unwrap()
            .program()
            .display()
            .to_string()
    };
    for (name, space, own_stays) in [("df-own", &own, false), ("df-idle", &idle, true)] {
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(&idle).unwrap();
        let env = [("PADDOCK_DF", &*df(name, space)), ("PADDOCK_DISK_REFUSE_GIB", "50")];
        let acq = h.run(&["acquire"], &env, false);
        let e = text(&acq.stderr);
        assert_eq!(h.exported().get("PADDOCK_CI_SLOT").map(String::as_str), Some("s1"));
        assert_eq!(
            (acq.status.code(), own.try_exists().unwrap(), idle.try_exists().unwrap()),
            (Some(0), own_stays, false),
            "{name}: {e}"
        );
        assert!(h.run(&["release"], &[], true).status.success());
        std::fs::write(&h.env_file, "").unwrap();
    }
}

/// The folder of the single test runs begins empty with the first job of a day: in the job's own slot before it builds, in an idle one at its
/// end, never in the slot of another job, and once a day. The new folder has a new tag, so it counts from today. It is the table of this
/// repository that says so, and it takes no other build folder.
#[test]
fn the_daily_folder_goes_once_a_day_and_never_under_another_job() {
    use paddock_env::cachedir::FILE_NAME;
    let table = std::fs::read_to_string(crate::workflow_steps::root().join("conformance/ci/kept-folders.txt")).unwrap();
    let d = tempfile::tempdir().unwrap();
    let h = Host::new(d.path(), &table).set("PADDOCK_CI_KEEP_SLOTS", "3");
    // Made by the tool itself, then its tag is set back: `days` ago.
    let make = |name: &str, slot: &str, days: u64| {
        let path = h.run(&["path", "target", name], &[("PADDOCK_CI_SLOT", slot)], false);
        assert!(path.status.success(), "{}", text(&path.stderr));
        let folder = h.ci.join(format!("target-{name}-{slot}"));
        let time = std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86_400);
        paddock_env::file_time::set_modified(&folder.join(FILE_NAME), time).unwrap();
        folder
    };
    // Another job holds s1.
    assert!(h.run(&["acquire"], &[], false).status.success());
    let other = h.exported();
    std::fs::write(&h.env_file, "").unwrap();
    let (held, own, idle, app) = (
        make("run-test", "s1", 1),
        make("run-test", "s2", 1),
        make("run-test", "s3", 1),
        make("app", "s2", 1),
    );
    let there = || [&held, &own, &idle, &app].map(|f| f.try_exists().unwrap());

    let acq = h.run(&["acquire"], &[], false);
    let e = text(&acq.stderr);
    assert!(acq.status.success(), "{e}");
    assert_eq!(h.exported().get("PADDOCK_CI_SLOT").map(String::as_str), Some("s2"));
    assert_eq!(
        there(),
        [true, false, true, true],
        "only the slot of the job that begins is emptied: {e}"
    );
    assert!(e.contains("removed target-run-test-s2 (it was made before today)"), "{e}");
    // The job makes its folder anew, with a tag of now.
    let began = std::time::SystemTime::now() - std::time::Duration::from_secs(2);
    let path = h.run(&["path", "target", "run-test"], &[], true);
    assert!(path.status.success(), "{}", text(&path.stderr));
    let tag = own.join(FILE_NAME);
    assert!(tag.metadata().unwrap().modified().unwrap() >= began);
    // Midnight may come during the test.
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
    paddock_env::file_time::set_modified(&tag, later).unwrap();
    let rel = h.run(&["release"], &[], true);
    assert!(rel.status.success(), "{}", text(&rel.stderr));
    assert_eq!(there(), [true, true, false, true], "{}", text(&rel.stderr));
    std::fs::write(&h.env_file, "").unwrap();
    let again = h.run(&["acquire"], &[], false);
    assert!(!text(&again.stderr).contains("removed"), "{}", text(&again.stderr));
    assert_eq!(there(), [true, true, false, true]);

    assert!(h.run(&["release"], &[], true).status.success());
    let back: Vec<(&str, &str)> = other.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    assert!(h.run(&["release"], &back, false).status.success());
    assert_eq!(there(), [false, true, false, true], "its job has ended, and the slot is idle");
}

/// Before the user has seen what goes, a job only says it.
#[test]
fn a_daily_folder_that_is_switched_off_is_only_named() {
    let d = tempfile::tempdir().unwrap();
    let h = Host::new(
        d.path(),
        "target target-{name}-{slot} slot\n# daily: target-run-test-{slot} delete=off\n",
    );
    let folder = h.ci.join("target-run-test-s1");
    std::fs::create_dir_all(&folder).unwrap();
    paddock_env::cachedir::ensure(&folder).unwrap();
    let time = std::time::SystemTime::now() - std::time::Duration::from_secs(86_400);
    paddock_env::file_time::set_modified(&folder.join(paddock_env::cachedir::FILE_NAME), time).unwrap();
    let acq = h.run(&["acquire"], &[], false);
    let e = text(&acq.stderr);
    assert!(acq.status.success() && folder.try_exists().unwrap(), "{e}");
    assert!(
        e.contains("target-run-test-s1 would go now") && e.contains("Nothing was deleted"),
        "{e}"
    );
    assert!(h.run(&["release"], &[], true).status.success());
    // Without a tag its day isn't known, and that is said too.
    std::fs::remove_file(folder.join(paddock_env::cachedir::FILE_NAME)).unwrap();
    std::fs::write(&h.env_file, "").unwrap();
    let e = text(&h.run(&["acquire"], &[], false).stderr);
    assert!(
        e.contains("target-run-test-s1 does not go today: on which day it was made is not known") && !e.contains("would go now"),
        "{e}"
    );
    assert!(h.run(&["release"], &[], true).status.success());
}

/// A sweep deletes a folder in a place of its slot, never under its own name: half a build folder would fail every later build. What a removal
/// that stopped has left there goes with the slot's next sweep.
#[test]
fn a_swept_folder_goes_whole_or_stays_whole() {
    let d = tempfile::tempdir().unwrap();
    let h = Host::new(d.path(), "target target-{name}-{slot} slot\n");
    let (folder, going) = (h.ci.join("target-app-s2"), h.ci.join(".going/s2"));
    std::fs::create_dir_all(folder.join("inside")).unwrap();
    std::fs::create_dir_all(going.parent().unwrap()).unwrap();
    std::fs::write(&going, "a file in the way, so nothing can be moved there").unwrap();
    let sweep = || {
        let out = h.run(&["sweep-slot", "all"], &[("PADDOCK_CI_IDLE_SLOT", "s2")], false);
        assert!(out.status.success(), "{}", text(&out.stderr));
        text(&out.stderr)
    };
    let said = sweep();
    assert!(said.contains("could not remove") && said.contains("is as it was"), "{said}");
    assert!(folder.join("inside").try_exists().unwrap(), "{said}");
    std::fs::remove_file(&going).unwrap();
    std::fs::create_dir_all(going.join("1-1/inside")).unwrap();
    let said = sweep();
    assert!(said.contains("removed 1-1 (the rest of a removal that stopped)"), "{said}");
    assert!(!folder.try_exists().unwrap() && !going.join("1-1").try_exists().unwrap(), "{said}");
}

/// `./dev disk clean` takes no slot, so the refusal itself says what has gone, who holds the rest and what a person can do.
#[test]
fn a_refused_job_says_what_was_emptied_and_which_slots_are_held() {
    let d = tempfile::tempdir().unwrap();
    let h = Host::new(d.path(), "target target-{name}-{slot} slot\n");
    // Another job holds s1.
    assert!(h.run(&["acquire"], &[], false).status.success());
    let other = h.exported();
    let held = h.ci.join("target-app-s1");
    std::fs::create_dir_all(&held).unwrap();
    std::fs::write(&h.env_file, "").unwrap();
    let df = paddock_testkit::StandIn::new(d.path(), "df-20")
        .stdout("Filesystem 1024-blocks Used Available Capacity Mounted on")
        .stdout(&format!("disk 1 1 {} 1% /", 20_u64 << 20))
        .install()
        .unwrap();
    let df = df.program().display().to_string();
    let acq = h.run(&["acquire"], &[("PADDOCK_DF", &df), ("PADDOCK_DISK_REFUSE_GIB", "50")], false);
    let e = text(&acq.stderr);
    assert_eq!(acq.status.code(), Some(1), "{e}");
    for part in [
        "the idle slots and this job's own were emptied as far as possible first",
        "s1 busy: job folder",
        "s2 free",
        "Free disk on this machine, then run the job again",
    ] {
        assert!(e.contains(part), "{part}: {e}");
    }
    assert!(held.try_exists().unwrap(), "another job's slot stays: {e}");
    let back: Vec<(&str, &str)> = other.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    assert!(h.run(&["release"], &back, false).status.success());
}

#[test]
fn the_binary_answers_print_binary_with_its_own_path() {
    let out = crate::dev_bin::command().arg("--print-binary").output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        text(&out.stdout).trim(),
        std::env::current_exe().ok().map(|_| crate::dev_bin::PATH.to_string()).unwrap()
    );
}

#[test]
fn old_layout_folders_with_and_without_a_hyphen_are_retired_and_current_ones_stay() {
    let d = tempfile::tempdir().unwrap();
    let h = Host::new(d.path(), AMENDED).set("PADDOCK_CI_KEEP_SLOTS", "2");
    for n in ["target-x-s2", "target-pitwall-app-s2", "target-pitwall-app-0123456789-s2"] {
        std::fs::create_dir_all(h.ci.join(n)).unwrap();
    }
    let swept = h.run(&["sweep-slot"], &[("PADDOCK_CI_IDLE_SLOT", "s2")], false);
    assert!(swept.status.success(), "{}", text(&swept.stderr));
    assert!(!h.ci.join("target-x-s2").try_exists().unwrap() && !h.ci.join("target-pitwall-app-s2").try_exists().unwrap());
    assert!(h.ci.join("target-pitwall-app-0123456789-s2").try_exists().unwrap());
}

/// Git-bash paths (`/c/...`) on any OS: `PADDOCK_CI_ASSUME_WINDOWS=1` reads `/c/x` as `C:/x`, which here is a folder named `C:` in the
/// current folder, so the whole chain (home, `--source`, `owns`, `source-key`) runs for real.
#[test]
fn git_bash_paths_drive_path_and_owns_and_source_key_end_to_end() {
    let d = tempfile::tempdir().unwrap();
    let h = Host::new(d.path(), AMENDED);
    let cwd = d.path().join("cwd");
    std::fs::create_dir_all(cwd.join("C:/ci")).unwrap();
    std::fs::create_dir_all(cwd.join("C:/w")).unwrap();
    let run = |args: &[&str], later: bool| {
        let mut cmd = crate::dev_bin::command();
        cmd.args(["ci", "isolation"])
            .args(args)
            .current_dir(&cwd)
            .env("HOME", &h.home)
            .env("RUNNER_OS", "Windows")
            .env("RUNNER_TEMP", &h.temp)
            .env("GITHUB_ENV", &h.env_file)
            .env("PADDOCK_CI_TABLES", &h.tables)
            .env("PADDOCK_CI_HOME", "/c/ci")
            .env("PADDOCK_CI_ASSUME_WINDOWS", "1")
            .env("PADDOCK_CI_SLOT", "s1")
            .env("PADDOCK_CI_SLOTS", "3");
        let _ = later;
        cmd.output().unwrap()
    };
    let key_bash = text(&run(&["source-key", "/c/w"], false).stdout);
    let key_drive = text(&run(&["source-key", "C:/w"], false).stdout);
    assert_eq!(key_bash.trim().len(), 10, "{key_bash}");
    assert_eq!(key_bash, key_drive, "/c/w and C:/w are one folder");
    let p = run(&["path", "target", "x", "--source", "/c/w"], false);
    assert!(p.status.success(), "{}", text(&p.stderr));
    let path = text(&p.stdout);
    assert!(path.trim().ends_with(&format!("target-x-{}-s1", key_bash.trim())), "{path}");
    assert!(paddock_testkit::path::is_dir(Path::new(path.trim())));
    assert!(
        run(&["owns", "/c/ci/target-x-0123456789-s1"], false).status.code() == Some(1),
        "no such folder"
    );
    let mine = cwd.join("C:/ci").join(Path::new(path.trim()).file_name().unwrap());
    assert!(paddock_testkit::path::is_dir(&mine));
    let spelled = format!("/c/ci/{}", mine.file_name().unwrap().to_str().unwrap());
    assert!(run(&["owns", &spelled, "target"], false).status.success(), "owns {spelled}");
    std::fs::create_dir_all(cwd.join("C:/ci/target-x-0123456789-s2")).unwrap();
    assert_eq!(
        run(&["owns", "/c/ci/target-x-0123456789-s2", "target"], false).status.code(),
        Some(1),
        "another slot"
    );
}
