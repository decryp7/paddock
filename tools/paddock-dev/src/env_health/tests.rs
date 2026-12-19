use super::check::{Ground, Kept, Outcome, run as run_with};
use super::config::{self, Config};
use super::judge::{Item, Level, judge, worst};
use super::read::{DiskUse, Memory, Reading};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const GIB: u64 = 1 << 30;

fn reading(used: u8) -> Reading {
    Reading {
        disk: Ok(DiskUse {
            path: PathBuf::from("work"),
            used_percent: used,
            free_bytes: 100 * GIB,
        }),
        cores: 14,
        load: Ok((2.0, 3.0)),
        idle_percent: Ok(80.0),
        memory: Ok(Memory {
            available_mb: 16_000,
            total_mb: 32_000,
            swap_used_mb: 0,
            swap_total_mb: 4096,
        }),
        open_files: Ok(Some(10_240)),
        sccache_listening: true,
        sccache_port: "4226".into(),
    }
}

fn level_of(r: &Reading, c: &Config, item: Item) -> Level {
    judge(r, c).iter().find(|f| f.item == item).unwrap().level
}

#[test]
fn the_disk_levels_are_70_and_85_percent_by_default() {
    let c = Config::default();
    assert_eq!(level_of(&reading(69), &c, Item::Disk), Level::Ok);
    assert_eq!(level_of(&reading(70), &c, Item::Disk), Level::Warn);
    assert_eq!(level_of(&reading(84), &c, Item::Disk), Level::Warn);
    assert_eq!(level_of(&reading(85), &c, Item::Disk), Level::Emergency);
    assert_eq!(level_of(&reading(100), &c, Item::Disk), Level::Emergency);
}

#[test]
fn a_disk_that_cannot_be_read_is_not_measured_never_ok() {
    let mut r = reading(10);
    r.disk = Err("df did not run".into());
    assert_eq!(level_of(&r, &Config::default(), Item::Disk), Level::NotMeasured);
}

#[test]
fn load_warns_above_the_machine_limit_which_scales_with_the_cores() {
    let c = Config::default();
    // 14 cores: the limit of `./dev load` is 20; 7 cores: 10.
    let mut r = reading(10);
    r.load = Ok((25.0, 19.9));
    assert_eq!(level_of(&r, &c, Item::Load), Level::Ok);
    r.load = Ok((25.0, 20.1));
    assert_eq!(level_of(&r, &c, Item::Load), Level::Warn);
    r.cores = 7;
    r.load = Ok((1.0, 10.1));
    assert_eq!(level_of(&r, &c, Item::Load), Level::Warn);
    let set = Config {
        load_warn: Some(50.0),
        ..Config::default()
    };
    assert_eq!(level_of(&r, &set, Item::Load), Level::Ok);
}

#[test]
fn memory_swap_and_open_files_only_warn() {
    let c = Config::default();
    let mut r = reading(10);
    r.memory = Ok(Memory {
        available_mb: 1000,
        total_mb: 32_000,
        swap_used_mb: 3000,
        swap_total_mb: 4096,
    });
    r.open_files = Ok(Some(256));
    r.sccache_listening = false;
    for item in [Item::Memory, Item::Swap, Item::OpenFiles] {
        assert_eq!(level_of(&r, &c, item), Level::Warn, "{item:?}");
    }
    assert_eq!(
        worst(&judge(&r, &c)),
        Level::Warn,
        "no resource but the disk reaches the emergency level"
    );
    r.memory = Ok(Memory {
        available_mb: 1000,
        total_mb: 32_000,
        swap_used_mb: 0,
        swap_total_mb: 0,
    });
    assert_eq!(level_of(&r, &c, Item::Swap), Level::Ok, "no swap is not swapping");
    r.open_files = Ok(None);
    assert_eq!(level_of(&r, &c, Item::OpenFiles), Level::Ok);
}

fn run(r: &Reading, c: &Config, g: &mut dyn Ground, prune: bool) -> Outcome {
    run_with(r, c, g, prune, Level::Warn)
}

/// The levels with the prune stopping at 70, as the first design had it.
fn to70() -> Config {
    Config {
        disk_prune_to_percent: 70,
        ..Config::default()
    }
}

/// A machine made by hand: kept folders with their sizes, the disk's use falling as things are removed.
struct Fake {
    kept: Vec<Kept>,
    used: u8,
    /// Points of disk use each removal gives back.
    per_removal: u8,
    removed: Vec<(PathBuf, &'static str)>,
    fail: bool,
    /// The n-th read of the disk (1 is the first) fails.
    fail_read: Option<usize>,
    reads: usize,
}

impl Fake {
    fn new(used: u8, kept: Vec<Kept>) -> Fake {
        Fake {
            kept,
            used,
            per_removal: 5,
            removed: Vec::new(),
            fail: false,
            fail_read: None,
            reads: 0,
        }
    }
    fn gone(&mut self, k: &Kept, what: &'static str, bytes: u64) -> Result<u64, String> {
        if self.fail {
            return Err("busy".into());
        }
        self.removed.push((k.path.clone(), what));
        self.used = self.used.saturating_sub(self.per_removal);
        Ok(bytes)
    }
}

impl Ground for Fake {
    fn kept(&mut self) -> Vec<Kept> {
        self.kept.clone()
    }
    fn size_of(&mut self, path: &Path) -> u64 {
        // The folder name's digit is its size in GiB.
        let n: u64 = path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .chars()
            .filter(char::is_ascii_digit)
            .collect::<String>()
            .parse()
            .unwrap();
        n * GIB
    }
    fn used_percent(&mut self) -> Result<u8, String> {
        self.reads += 1;
        if self.fail_read == Some(self.reads) {
            return Err("df failed".into());
        }
        Ok(self.used)
    }
    fn remove_incremental(&mut self, k: &Kept) -> Result<u64, String> {
        self.gone(k, "incremental", GIB)
    }
    fn remove_stale(&mut self, k: &Kept, _: std::time::Duration) -> Result<u64, String> {
        self.gone(k, "stale", GIB)
    }
    fn remove_folder(&mut self, k: &Kept) -> Result<u64, String> {
        self.gone(k, "folder", 2 * GIB)
    }
}

fn kept(name: &str, last_used: u64, own: bool, in_use: bool) -> Kept {
    Kept {
        path: PathBuf::from("dt").join(name),
        root: PathBuf::from("dt"),
        last_used,
        own,
        in_use,
    }
}

fn four() -> Vec<Kept> {
    vec![
        kept("new-3", 400, false, false),
        kept("old-22", 100, false, false),
        kept("mid-9", 200, false, false),
        kept("busy-7", 50, false, true),
    ]
}

fn names(g: &Fake) -> Vec<(String, &'static str)> {
    g.removed
        .iter()
        .map(|(p, w)| (p.file_name().unwrap().to_string_lossy().to_string(), *w))
        .collect()
}

#[test]
fn a_warning_names_the_biggest_kept_folders_and_deletes_nothing() {
    let mut g = Fake::new(75, four());
    let o = run(&reading(75), &Config::default(), &mut g, true);
    assert!(g.removed.is_empty(), "{:?}", g.removed);
    assert!(o.removed.is_empty());
    let n: Vec<_> = o
        .biggest
        .iter()
        .map(|(p, _)| p.file_name().unwrap().to_string_lossy().to_string())
        .collect();
    assert_eq!(n, ["old-22", "mid-9", "busy-7", "new-3"], "biggest first");
    assert_eq!(o.biggest[0].1, 22 * GIB);
}

#[test]
fn the_heavy_step_measures_no_folder_below_the_emergency_level() {
    let mut g = Fake::new(75, four());
    let o = run_with(&reading(75), &Config::default(), &mut g, true, Level::Emergency);
    assert!(o.biggest.is_empty(), "a quick caller does not walk the folders at a warning");
    let o = run_with(
        &reading(90),
        &Config::default(),
        &mut Fake::new(90, four()),
        false,
        Level::Emergency,
    );
    assert!(!o.biggest.is_empty());
}

#[test]
fn an_ok_disk_measures_no_folder_and_removes_nothing() {
    let mut g = Fake::new(40, four());
    let o = run(&reading(40), &Config::default(), &mut g, true);
    assert!(g.removed.is_empty() && o.biggest.is_empty() && o.removed.is_empty());
}

#[test]
fn only_the_emergency_level_prunes_oldest_first_and_stops_below_the_prune_to_level() {
    let mut g = Fake::new(85, four());
    g.per_removal = 6;
    let o = run(&reading(85), &to70(), &mut g, true);
    // 85 -> 79 -> 73 -> 67 (below 70): three removals, each the oldest folder that is not in use; the busy one is never touched.
    assert_eq!(
        names(&g),
        [
            ("old-22".to_string(), "incremental"),
            ("mid-9".to_string(), "incremental"),
            ("new-3".to_string(), "incremental")
        ]
    );
    assert_eq!(o.removed.len(), 3);
    assert!(o.removed.iter().all(|r| r.bytes == GIB && r.what == "incremental caches"));
    assert!(!g.removed.iter().any(|(p, _)| p.ends_with("busy-7")));
}

#[test]
fn the_prune_stops_at_the_prune_to_percent_which_defaults_to_80() {
    let mut g = Fake::new(86, four());
    g.per_removal = 3;
    run(&reading(86), &Config::default(), &mut g, true);
    assert_eq!(names(&g).len(), 3, "86 -> 83 -> 80 is not below 80, 77 is: {:?}", names(&g));
}

#[test]
fn stale_files_go_after_every_incremental_cache_and_whole_folders_last_never_the_jobs_own_or_one_in_use() {
    let mut folders = four();
    folders.push(kept("own-30", 10, true, false));
    let mut g = Fake::new(99, folders);
    g.per_removal = 1;
    let o = run(&reading(99), &to70(), &mut g, true);
    let w = names(&g);
    let order: Vec<_> = w.iter().take(9).cloned().collect();
    let incr = "incremental";
    let stale = "stale";
    assert_eq!(
        order,
        [
            ("old-22".to_string(), incr),
            ("mid-9".to_string(), incr),
            ("new-3".to_string(), incr),
            ("old-22".to_string(), stale),
            ("mid-9".to_string(), stale),
            ("new-3".to_string(), stale),
            ("own-30".to_string(), stale),
            ("own-30".to_string(), incr),
            ("old-22".to_string(), "folder"),
        ]
    );
    let whole: Vec<_> = w.iter().filter(|(_, what)| *what == "folder").collect();
    assert!(whole.iter().all(|(n, _)| n != "own-30" && n != "busy-7"), "{w:?}");
    assert!(
        o.notes.iter().any(|n| n.contains("still") && n.contains("./dev disk report")),
        "{:?}",
        o.notes
    );
}

#[test]
fn no_prune_flag_and_a_warn_level_remove_nothing_even_at_85() {
    let mut g = Fake::new(90, four());
    let o = run(&reading(90), &Config::default(), &mut g, false);
    assert!(g.removed.is_empty() && o.removed.is_empty());
    assert_eq!(level_of(&reading(90), &Config::default(), Item::Disk), Level::Emergency);
}

#[test]
fn a_disk_read_that_fails_in_the_middle_stops_the_prune_with_a_not_measured_note() {
    // ER-33: the first read says 90, the second fails: nothing more is removed, and it is said.
    let mut g = Fake::new(90, four());
    g.fail_read = Some(2);
    let o = run(&reading(90), &Config::default(), &mut g, true);
    assert_eq!(g.removed.len(), 1, "one removal was made before the read failed: {:?}", g.removed);
    assert!(
        o.notes.iter().any(|n| n.contains("not measured") && n.contains("stopped")),
        "{:?}",
        o.notes
    );
    // The first read failing removes nothing at all.
    let mut g = Fake::new(90, four());
    g.fail_read = Some(1);
    let o = run(&reading(90), &Config::default(), &mut g, true);
    assert!(
        g.removed.is_empty() && o.notes.iter().any(|n| n.contains("not measured")),
        "{:?}",
        o.notes
    );
}

#[test]
fn health_never_turns_a_check_red_whatever_it_finds() {
    // Every resource bad, the disk at the emergency level, every removal refused, a disk read that failed: the outcome still exits 0
    // and the command's report is an `Exit::Ok` one.
    let mut r = reading(95);
    r.load = Err("no load".into());
    r.memory = Err("no memory".into());
    r.open_files = Err("no limit".into());
    r.sccache_listening = false;
    let mut g = Fake::new(95, four());
    g.fail = true;
    let o: Outcome = run(&r, &Config::default(), &mut g, true);
    assert_eq!(o.exit_code(), 0);
    assert!(!o.notes.is_empty(), "the refused removals are said: {:?}", o.notes);
    let rep = super::report(&o, false, &[]);
    assert_eq!(rep.exit.code(), 0);
    assert!(rep.text.contains("EMERGENCY"), "{}", rep.text);
    let mut unread = reading(10);
    unread.disk = Err("df gone".into());
    let o = run(&unread, &Config::default(), &mut Fake::new(10, vec![]), true);
    assert_eq!(super::report(&o, false, &[]).exit.code(), 0);
}

#[test]
fn the_summary_line_is_one_line_with_a_warning_first_then_not_measured_then_ok() {
    let o = run(&reading(40), &Config::default(), &mut Fake::new(40, vec![]), false);
    let ok = super::summary_line(&o);
    assert!(ok.starts_with("health: ok") && !ok.contains('\n'), "{ok}");
    let mut r = reading(75);
    r.load = Err("no load average".into());
    let o = run(&r, &Config::default(), &mut Fake::new(75, vec![]), false);
    let bad = super::summary_line(&o);
    assert!(
        bad.starts_with("health: WARN disk; not measured: load") && !bad.contains('\n'),
        "{bad}"
    );
    let mut r = reading(40);
    r.load = Err("no load average".into());
    let o = run(&r, &Config::default(), &mut Fake::new(40, vec![]), false);
    let unread = super::summary_line(&o);
    assert!(
        unread.starts_with("health: not measured: load"),
        "never `ok` over a figure that was not read: {unread}"
    );
}

#[test]
fn sccache_not_listening_and_a_low_open_file_limit_are_not_in_a_jobs_lines() {
    let mut r = reading(40);
    r.sccache_listening = false;
    r.open_files = Ok(Some(256));
    let o = run(&r, &Config::default(), &mut Fake::new(40, vec![]), false);
    assert_eq!(
        level_of(&r, &Config::default(), Item::Sccache),
        Level::Ok,
        "the wrapper starts the server on the first build"
    );
    assert!(super::check::lines(&o, false).is_empty(), "{:?}", super::check::lines(&o, false));
    assert!(
        super::check::lines(&o, true).iter().any(|l| l.contains("open files")),
        "the status still shows it"
    );
}

#[test]
fn a_disk_that_reports_no_size_is_not_a_percentage() {
    assert!(super::read::percent_used(0, 0).is_err());
    assert_eq!(super::read::percent_used(25, 100), Ok(75));
    assert_eq!(super::read::percent_used(0, 100), Ok(100));
}

// ---- machine config ----

fn git_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
    let m: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    move |k: &str| m.get(k).cloned()
}

#[test]
fn defaults_live_in_code_and_need_no_file_or_git_setting() {
    let r = config::resolve(&git_of(&[]), None);
    assert_eq!(r.config, Config::default());
    assert!(r.notes.is_empty());
    assert_eq!((r.config.disk_warn_percent, r.config.disk_emergency_percent), (70, 85));
    assert_eq!(
        (r.config.disk_prune_to_percent, r.config.stale_days),
        (80, 7),
        "kubelet's 85 to 80, and a week"
    );
}

#[test]
fn git_config_beats_the_machine_file_which_beats_the_default() {
    let file = "disk-warn-percent = 60\ndisk-emergency-percent = 90\nmemory-low-mib = 512\nload-warn = 9.5\n";
    let r = config::resolve(&git_of(&[("paddock.health.disk-warn-percent", "65")]), Some(file));
    assert_eq!(r.config.disk_warn_percent, 65, "git config wins");
    assert_eq!(r.config.disk_emergency_percent, 90, "the file beats the default");
    assert_eq!(r.config.memory_low_mib, 512);
    assert_eq!(r.config.load_warn, Some(9.5));
    assert_eq!(r.config.swap_used_percent, 50, "the rest are the defaults");
    assert!(r.notes.is_empty(), "{:?}", r.notes);
    let r = config::resolve(
        &git_of(&[("paddock.health.disk-prune-to-percent", "75"), ("paddock.health.stale-days", "3")]),
        None,
    );
    assert_eq!((r.config.disk_prune_to_percent, r.config.stale_days), (75, 3));
    let r = config::resolve(&git_of(&[("paddock.health.disk-prune-to-percent", "90")]), None);
    assert_eq!(
        r.config.disk_prune_to_percent, 80,
        "a prune-to level at or over the emergency level is refused"
    );
    assert_eq!(r.notes.len(), 1, "{:?}", r.notes);
}

#[test]
fn a_wrong_setting_is_ignored_with_a_note_and_never_stops_the_run() {
    let r = config::resolve(
        &git_of(&[("paddock.health.memory-low-mib", "lots")]),
        Some("disk-warn-percent = 90\n"),
    );
    assert_eq!(r.config.memory_low_mib, 2048);
    assert_eq!(
        (r.config.disk_warn_percent, r.config.disk_emergency_percent),
        (70, 85),
        "warn 90 is not under emergency 85"
    );
    assert_eq!(r.notes.len(), 2, "{:?}", r.notes);
    let r = config::resolve(&git_of(&[]), Some("this is [not toml"));
    assert_eq!(r.config, Config::default());
    assert!(r.notes[0].contains("not valid TOML"), "{:?}", r.notes);
    let r = config::resolve(&git_of(&[]), Some("load-warn = true\n"));
    assert!(r.notes[0].contains("must be a number"), "{:?}", r.notes);
}

#[test]
fn the_machine_file_is_under_xdg_config_home_else_dot_config_in_the_home_folder() {
    let env =
        |pairs: &'static [(&'static str, &'static str)]| move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
    let tail = |base: &Path| base.join("paddock").join("health.toml");
    assert_eq!(
        config::file_path(&env(&[("XDG_CONFIG_HOME", "x"), ("HOME", "h")])),
        Some(tail(Path::new("x")))
    );
    assert_eq!(
        config::file_path(&env(&[("HOME", "h")])),
        Some(tail(&Path::new("h").join(".config")))
    );
    assert_eq!(config::file_path(&env(&[])), None);
}

#[test]
fn git_config_keys_are_read_from_the_machines_git_configuration() {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let mut cmd = crate::git_env::git();
        cmd.arg("-C").arg(dir.path()).args(args);
        let out = paddock_proc::run_bounded(
            cmd,
            paddock_proc::Limits::new(std::time::Duration::from_secs(30)).max_output(1 << 14),
        )
        .unwrap();
        assert!(out.success(), "{}", out.stderr_text());
    };
    git(&["init", "-q"]);
    git(&["config", "--local", "paddock.health.disk-warn-percent", "55"]);
    let lookup = config::git_lookup(dir.path());
    assert_eq!(lookup("paddock.health.disk-warn-percent").as_deref(), Some("55"));
    assert_eq!(lookup("paddock.health.disk-emergency-percent"), None);
    assert_eq!(config::resolve(&lookup, None).config.disk_warn_percent, 55);
}

// ---- the real ground ----

#[cfg(unix)]
mod real {
    use super::super::check::{Ground, Kept, run};
    use super::super::config::Config;
    use super::super::folders::{IN_USE_SECS, RealGround, in_use_with};
    use super::super::judge::Level;
    use crate::disk::record::{self, Kind, Record};
    use paddock_env::held_lock::{HeldLock, Mode};
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime};

    fn now() -> u64 {
        SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs()
    }

    fn age(p: &Path, secs: u64) {
        let t = SystemTime::now() - Duration::from_secs(secs);
        std::fs::File::open(p).unwrap().set_modified(t).unwrap();
    }

    /// A build folder with a record last used `idle` seconds ago, an incremental cache and a lock file.
    fn build_folder(dt: &Path, name: &str, idle: u64) -> PathBuf {
        let dir = dt.join(name);
        std::fs::create_dir_all(dir.join("debug/incremental/x")).unwrap();
        std::fs::write(dir.join("debug/incremental/x/blob"), vec![0u8; 4096]).unwrap();
        std::fs::write(dir.join("debug/keep.rlib"), b"keep").unwrap();
        std::fs::write(dir.join("debug/.cargo-build-lock"), b"").unwrap();
        let mut r = Record::new(Kind::Build, "builder:test");
        r.last_used = now() - idle;
        record::write(&dir, &r).unwrap();
        age(&dir, idle);
        dir
    }

    fn ground<'a>(env: &'a HashMap<String, String>, dt: &Path) -> RealGround<'a> {
        RealGround {
            env,
            dev_targets: Some(dt.to_path_buf()),
            now: now(),
            disk_path: dt.to_path_buf(),
            df: "df".into(),
        }
    }

    fn no_processes() -> Result<Vec<PathBuf>, String> {
        Ok(Vec::new())
    }

    fn kept_of(g: &mut RealGround<'_>, dir: &Path) -> Kept {
        g.kept().into_iter().find(|k| k.path == dir).unwrap()
    }

    #[test]
    fn kept_folders_are_the_build_records_of_the_dev_targets_folder_and_recent_ones_are_in_use() {
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let old = build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
        let recent = build_folder(&dt, "recent-crates", 60);
        std::fs::create_dir_all(dt.join("not-a-build/target")).unwrap();
        let env = HashMap::new();
        let mut g = ground(&env, &dt);
        let mut kept = g.kept();
        kept.sort_by(|a, b| a.path.cmp(&b.path));
        assert_eq!(kept.iter().map(|k| k.path.clone()).collect::<Vec<_>>(), [old.clone(), recent]);
        assert_eq!(kept.iter().map(|k| k.in_use).collect::<Vec<_>>(), [false, true]);
        assert!(g.size_of(&old) >= 4096);
    }

    #[test]
    fn a_ci_job_does_not_walk_the_dev_targets_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
        let env: HashMap<String, String> = [
            ("CI".to_string(), "true".to_string()),
            ("HOME".to_string(), tmp.path().display().to_string()),
        ]
        .into();
        let s = super::super::setup(env, tmp.path(), None);
        assert!(s.dev_targets.is_none(), "{:?}", s.dev_targets);
    }

    #[test]
    fn pruning_removes_incremental_data_stale_files_then_the_folder_under_its_root() {
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let old = build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
        std::fs::write(old.join("debug/stale.rlib"), b"stale").unwrap();
        age(&old.join("debug/stale.rlib"), 30 * 86_400);
        let env = HashMap::new();
        let mut g = ground(&env, &dt);
        let k = kept_of(&mut g, &old);
        assert!(g.remove_incremental(&k).unwrap() >= 4096);
        assert!(!old.join("debug/incremental").exists());
        assert!(old.join("debug/keep.rlib").exists(), "only the incremental caches go first");
        assert!(g.remove_stale(&k, Duration::from_secs(7 * 86_400)).unwrap() > 0);
        assert!(!old.join("debug/stale.rlib").exists(), "a file untouched for 30 days is swept");
        assert!(
            old.join("debug/keep.rlib").exists() && old.join("debug/.cargo-build-lock").exists(),
            "a fresh file and cargo's lock stay"
        );
        assert!(g.remove_folder(&k).unwrap() > 0);
        assert!(!old.exists() && dt.exists());
    }

    #[test]
    fn a_held_cargo_build_lock_is_a_running_build_and_nothing_is_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let dir = build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
        let env = HashMap::new();
        let mut g = ground(&env, &dt);
        let k = kept_of(&mut g, &dir);
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(dir.join("debug/.cargo-build-lock"))
            .unwrap();
        let held = HeldLock::lock(lock, Mode::Exclusive).unwrap();
        for e in [
            g.remove_incremental(&k).unwrap_err(),
            g.remove_stale(&k, Duration::ZERO).unwrap_err(),
            g.remove_folder(&k).unwrap_err(),
        ] {
            assert!(e.contains("held by a build"), "{e}");
        }
        assert!(dir.join("debug/incremental/x/blob").exists() && dir.join("debug/keep.rlib").exists());
        drop(held);
        assert!(g.remove_incremental(&k).is_ok(), "free once the build ends");
    }

    #[test]
    fn a_folder_that_became_busy_after_the_listing_is_judged_again_before_the_removal() {
        // The snapshot race: `kept()` saw it idle; a build then touched its record. The removal re-reads and refuses.
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let dir = build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
        let env = HashMap::new();
        let mut g = ground(&env, &dt);
        let k = kept_of(&mut g, &dir);
        assert!(!k.in_use, "idle at the listing");
        assert!(record::touch(&dir));
        let e = g.remove_incremental(&k).unwrap_err();
        assert!(e.contains("was used"), "{e}");
        assert!(dir.join("debug/incremental/x/blob").exists());
    }

    #[test]
    fn a_process_inside_or_a_process_list_that_cannot_be_read_means_busy() {
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let dir = build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
        let env = HashMap::new();
        let mut g = ground(&env, &dt);
        let k = kept_of(&mut g, &dir);
        assert!(in_use_with(&k, g.now, &no_processes).is_ok());
        let e = in_use_with(&k, g.now, &|| Err("lsof failed".to_string())).err().unwrap();
        assert!(e.contains("cannot be read") && e.contains("lsof failed"), "{e}");
        let inside = dir.join("debug");
        let e = in_use_with(&k, g.now, &|| Ok(vec![inside.clone()])).err().unwrap();
        assert!(e.contains("a process is inside"), "{e}");
    }

    fn git(dir: &Path, args: &[&str]) {
        let mut cmd = crate::git_env::git();
        cmd.arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args);
        let out = paddock_proc::run_bounded(cmd, paddock_proc::Limits::new(Duration::from_secs(60)).max_output(1 << 16)).unwrap();
        assert!(out.success(), "{args:?}: {}", out.stderr_text());
    }

    #[test]
    fn a_build_folder_serving_a_locked_linked_worktree_is_live() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "x"]);
        let wt = tmp.path().join("wt-a");
        git(&repo, &["worktree", "add", "-q", "-b", "a", &wt.display().to_string()]);
        git(&repo, &["worktree", "lock", &wt.display().to_string()]);
        let dt = tmp.path().join("dev-targets");
        let dir = build_folder(&dt, "a-crates", 10 * IN_USE_SECS);
        let mut r = record::read(&dir).unwrap().unwrap();
        r.link = wt.display().to_string();
        record::write(&dir, &r).unwrap();
        age(&dir, 10 * IN_USE_SECS);
        let env = HashMap::new();
        let mut g = ground(&env, &dt);
        let k = kept_of(&mut g, &dir);
        let e = g.remove_incremental(&k).unwrap_err();
        assert!(e.contains("worktree it serves is live"), "{e}");
        assert!(dir.join("debug/incremental/x/blob").exists());
    }

    #[test]
    fn another_slots_folder_is_never_the_jobs_own() {
        let tmp = crate::ci_host::canonical_tempdir();
        let home = paddock_env::winpath::real(tmp.path()).unwrap().join("home");
        let ci = home.join(".paddock-ci");
        std::fs::create_dir_all(ci.join("target-app-app-s1/debug")).unwrap();
        std::fs::create_dir_all(ci.join("target-app-app-s2/debug")).unwrap();
        let env_for = |folder: &Path| -> HashMap<String, String> {
            [
                ("HOME", home.display().to_string()),
                ("RUNNER_OS", "macOS".to_string()),
                ("PADDOCK_CI_SLOT", "s1".to_string()),
                ("PADDOCK_BUILD_FOLDER", folder.display().to_string()),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect()
        };
        let mine = env_for(&ci.join("target-app-app-s1"));
        assert!(ground(&mine, tmp.path()).own().is_some(), "this slot's folder is the job's own");
        let theirs = env_for(&ci.join("target-app-app-s2"));
        assert!(
            ground(&theirs, tmp.path()).own().is_none(),
            "another slot's folder belongs to a job that may be running"
        );
        let outside = env_for(&home);
        assert!(ground(&outside, tmp.path()).own().is_none());
    }

    /// A ground over a real folder whose disk use is how many bytes the folder holds.
    struct Sim<'a> {
        inner: RealGround<'a>,
        total: u64,
        other: u64,
        folder: PathBuf,
    }

    impl Ground for Sim<'_> {
        fn kept(&mut self) -> Vec<Kept> {
            self.inner.kept()
        }
        fn size_of(&mut self, p: &Path) -> u64 {
            self.inner.size_of(p)
        }
        fn used_percent(&mut self) -> Result<u8, String> {
            let held = self.inner.size_of(&self.folder) + self.other;
            Ok((held * 100 / self.total) as u8)
        }
        fn remove_incremental(&mut self, k: &Kept) -> Result<u64, String> {
            self.inner.remove_incremental(k)
        }
        fn remove_stale(&mut self, k: &Kept, d: Duration) -> Result<u64, String> {
            self.inner.remove_stale(k, d)
        }
        fn remove_folder(&mut self, k: &Kept) -> Result<u64, String> {
            self.inner.remove_folder(k)
        }
    }

    #[test]
    fn a_ci_folder_that_grew_past_its_old_size_is_bounded_at_the_emergency_level_by_sweeping_stale_files() {
        // The job's own folder holds a little incremental data and a lot of old dependency builds that cargo never collects.
        // Without the age sweep the emergency prune could only drop the incremental data and the disk stayed over the level.
        let tmp = crate::ci_host::canonical_tempdir();
        let home = paddock_env::winpath::real(tmp.path()).unwrap().join("home");
        let own = home.join(".paddock-ci/target-app-app-s1");
        std::fs::create_dir_all(own.join("debug/artifacts")).unwrap();
        std::fs::create_dir_all(own.join("debug/incremental/x")).unwrap();
        std::fs::write(own.join("debug/incremental/x/blob"), vec![1u8; 20_000]).unwrap();
        for i in 0..40 {
            let f = own.join(format!("debug/artifacts/old-{i}.rlib"));
            std::fs::write(&f, vec![2u8; 20_000]).unwrap();
            age(&f, 30 * 86_400);
        }
        std::fs::write(own.join("debug/artifacts/fresh.rlib"), vec![3u8; 20_000]).unwrap();
        let env: HashMap<String, String> = [
            ("HOME", home.display().to_string()),
            ("RUNNER_OS", "macOS".to_string()),
            ("PADDOCK_CI_SLOT", "s1".to_string()),
            ("PADDOCK_BUILD_FOLDER", own.display().to_string()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let inner = RealGround {
            env: &env,
            dev_targets: None,
            now: now(),
            disk_path: own.clone(),
            df: "df".into(),
        };
        let total = 1_000_000;
        let mut sim = Sim {
            inner,
            total,
            other: 0,
            folder: own.clone(),
        };
        let before = sim.inner.size_of(&own);
        assert!(before * 100 / total >= 85, "the fixture is over the emergency level: {before}");
        let c = Config::default();
        let reading = super::reading(90);
        let o = run(&reading, &c, &mut sim, true, Level::Warn);
        let after = sim.inner.size_of(&own);
        assert!(
            after * 100 / total < u64::from(c.disk_prune_to_percent),
            "bounded: {before} -> {after} bytes; {:?}",
            o.notes
        );
        assert!(o.removed.iter().any(|r| r.what == "stale files"), "{:?}", o.removed);
        assert!(own.join("debug/artifacts/fresh.rlib").exists(), "a fresh file stays");
        assert!(own.exists(), "the job's own folder is never removed whole");
    }
}
