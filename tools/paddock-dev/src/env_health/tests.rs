use super::check::{Failed, Ground, Kept, Outcome, run as run_with};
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
    run_with(r, c, g, prune, Some(Level::Warn))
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
    /// Every removal stops half way, having freed this many bytes.
    partial: Option<u64>,
    /// The n-th read of the disk (1 is the first) fails.
    fail_read: Option<usize>,
    reads: usize,
    /// Listing the kept folders fails with this.
    list_error: Option<String>,
}

impl Fake {
    fn new(used: u8, kept: Vec<Kept>) -> Fake {
        Fake {
            kept,
            used,
            per_removal: 5,
            removed: Vec::new(),
            fail: false,
            partial: None,
            fail_read: None,
            reads: 0,
            list_error: None,
        }
    }
    fn gone(&mut self, k: &Kept, what: &'static str, bytes: u64) -> Result<u64, Failed> {
        if let Some(freed) = self.partial {
            return Err(Failed {
                freed,
                why: "the disk refused the rest".into(),
            });
        }
        if self.fail {
            return Err("busy".to_string().into());
        }
        self.removed.push((k.path.clone(), what));
        self.used = self.used.saturating_sub(self.per_removal);
        Ok(bytes)
    }
}

impl Ground for Fake {
    fn kept(&mut self) -> Result<Vec<Kept>, String> {
        match &self.list_error {
            Some(e) => Err(e.clone()),
            None => Ok(self.kept.clone()),
        }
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
    fn remove_incremental(&mut self, k: &Kept) -> Result<u64, Failed> {
        self.gone(k, "incremental", GIB)
    }
    fn remove_folder(&mut self, k: &Kept) -> Result<u64, Failed> {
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
fn the_heavy_step_sizes_nothing_even_at_the_emergency_level_the_prune_child_does() {
    for used in [75, 90] {
        let mut g = Fake::new(used, four());
        let o = run_with(&reading(used), &Config::default(), &mut g, false, None);
        assert!(o.biggest.is_empty(), "no folder is walked before the step goes on (disk {used}%)");
    }
    let o = run_with(
        &reading(90),
        &Config::default(),
        &mut Fake::new(90, four()),
        false,
        Some(Level::Emergency),
    );
    assert!(
        !o.biggest.is_empty(),
        "a caller that asks for sizes at the emergency level gets them"
    );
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
fn whole_folders_go_last_after_every_incremental_cache_and_never_the_jobs_own_or_one_in_use() {
    let mut folders = four();
    folders.push(kept("own-30", 10, true, false));
    let mut g = Fake::new(99, folders);
    g.per_removal = 1;
    let o = run(&reading(99), &to70(), &mut g, true);
    let w = names(&g);
    let incr = "incremental";
    assert_eq!(
        w.iter().take(5).cloned().collect::<Vec<_>>(),
        [
            ("old-22".to_string(), incr),
            ("mid-9".to_string(), incr),
            ("new-3".to_string(), incr),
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
fn a_removal_that_stops_half_way_reports_what_it_removed_before_the_error() {
    let mut g = Fake::new(90, vec![kept("old-22", 100, false, false)]);
    g.partial = Some(3 * GIB);
    let o = run(&reading(90), &Config::default(), &mut g, true);
    assert!(o.removed.iter().any(|r| r.bytes == 3 * GIB), "{:?}", o.removed);
    assert!(
        o.notes.iter().any(|n| n.contains("removed 3.0 GiB of incremental caches")
            && n.contains("the rest of it remains")
            && n.contains("refused the rest")
            && !n.contains("alone")),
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
    assert!(super::check::lines(&o, false).is_empty(), "a heavy step prints nothing for ok");
    let job = super::check::ok_line(&o).unwrap();
    assert!(
        job.starts_with("health: ok: disk") && !job.contains("open files") && !job.contains("sccache"),
        "{job:?}"
    );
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
    assert_eq!(r.config.disk_prune_to_percent, 80, "kubelet's 85 to 80");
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
    let r = config::resolve(&git_of(&[("paddock.health.disk-prune-to-percent", "75")]), None);
    assert_eq!(r.config.disk_prune_to_percent, 75);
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
    use super::super::check::{Failed, Ground, Kept, run};
    use super::super::config::Config;
    use super::super::folders::{IN_USE_SECS, RealGround};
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

    /// [`age`] of everything at and below `p`, the deepest first.
    fn age_all(p: &Path, secs: u64) {
        if p.is_dir() {
            for e in std::fs::read_dir(p).unwrap().flatten() {
                age_all(&e.path(), secs);
            }
        }
        age(p, secs);
    }

    /// A build folder with a record last used `idle` seconds ago, an incremental cache and a lock file.
    fn build_folder(dt: &Path, name: &str, idle: u64) -> PathBuf {
        let dir = dt.join(name);
        std::fs::create_dir_all(dir.join("debug/incremental/x")).unwrap();
        std::fs::write(dir.join("debug/incremental/x/blob"), vec![0u8; 4096]).unwrap();
        std::fs::write(dir.join("debug/keep.rlib"), b"keep").unwrap();
        std::fs::write(dir.join("debug/.cargo-build-lock"), b"").unwrap();
        std::fs::write(dir.join("CACHEDIR.TAG"), b"Signature").unwrap();
        age_all(&dir, idle);
        let mut r = Record::new(Kind::Build, "builder:test");
        r.last_used = now() - idle;
        record::write(&dir, &r).unwrap();
        age_all(&dir, idle);
        dir
    }

    fn ground<'a>(env: &'a HashMap<String, String>, dt: &Path) -> RealGround<'a> {
        RealGround {
            env,
            dev_targets: Some(dt.to_path_buf()),
            started_in: None,
            now: now(),
            disk_path: dt.to_path_buf(),
            df: "df".into(),
        }
    }

    fn kept_of(g: &mut RealGround<'_>, dir: &Path) -> Kept {
        g.kept().unwrap().into_iter().find(|k| k.path == dir).unwrap()
    }

    #[test]
    fn a_dev_targets_folder_that_cannot_be_listed_is_an_error_from_the_real_ground() {
        let tmp = tempfile::tempdir().unwrap();
        let env = HashMap::new();
        let mut g = ground(&env, &tmp.path().join("no-such-dev-targets"));
        assert!(g.kept().is_err(), "a folder that is not there is not an empty list");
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
        let mut kept = g.kept().unwrap();
        kept.sort_by(|a, b| a.path.cmp(&b.path));
        assert_eq!(kept.iter().map(|k| k.path.clone()).collect::<Vec<_>>(), [old.clone(), recent]);
        assert_eq!(kept.iter().map(|k| k.in_use).collect::<Vec<_>>(), [false, true]);
        assert!(g.size_of(&old) >= 4096);
    }

    /// The `gen-check` folders have no limit of their own any more, so the 85 % step has to see them.
    #[test]
    fn the_folders_of_gen_check_are_kept_build_folders_too() {
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let keyed = build_folder(&dt.join("gen-check"), "w-1a2b3c4d", 10 * IN_USE_SECS);
        let env = HashMap::new();
        let mut g = ground(&env, &dt);
        let k = kept_of(&mut g, &keyed);
        assert!(g.remove_folder(&k).unwrap() > 0);
        assert!(!keyed.exists() && dt.join("gen-check").is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if !paddock_testkit::denied::modes_bind() {
                paddock_testkit::not_measured!(paddock_testkit::denied::NOT_BOUND);
            }
            let shut = |mode| std::fs::set_permissions(dt.join("gen-check"), std::fs::Permissions::from_mode(mode)).unwrap();
            shut(0o000);
            let listed = g.kept();
            shut(0o755);
            assert!(listed.is_err(), "a container that cannot be read is not an empty one");
        }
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
    fn pruning_removes_incremental_data_then_the_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let old = build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
        let env = HashMap::new();
        let mut g = ground(&env, &dt);
        let k = kept_of(&mut g, &old);
        assert!(g.remove_incremental(&k).unwrap() >= 4096);
        assert!(!old.join("debug/incremental").exists());
        assert!(old.join("debug/keep.rlib").exists(), "only the incremental caches go first");
        assert!(g.remove_folder(&k).unwrap() > 0);
        assert!(!old.exists() && dt.exists());
        let leftovers: Vec<_> = std::fs::read_dir(&dt).unwrap().flatten().collect();
        assert_eq!(leftovers.len(), 1, "only the set-aside folder, which is empty: {leftovers:?}");
        assert_eq!(crate::safe_remove::aside::items(&leftovers[0].path()), Ok(Vec::new()));
    }

    /// The delete stops at a file nobody may remove (`uchg` is the one mark that `unlock` does not lift). Then the bytes are not free, and the
    /// prune must say where the rest is.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_whole_folder_that_cannot_be_deleted_is_left_set_aside_with_its_record_not_half_removed_in_place() {
        let tmp = tempfile::tempdir().unwrap();
        let dt = paddock_env::winpath::real(tmp.path()).unwrap().join("dev-targets");
        let dir = build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
        let flag = |mark: &str, at: &Path| {
            let mut c = paddock_env::command::command("/usr/bin/chflags");
            c.args(["-R", mark]).arg(at);
            paddock_proc::run_bounded(c, paddock_proc::Limits::new(std::time::Duration::from_secs(30)).max_output(1 << 12)).unwrap()
        };
        assert!(flag("uchg", &dir.join("debug/keep.rlib")).success());
        let env = HashMap::new();
        let mut g = ground(&env, &dt);
        let k = kept_of(&mut g, &dir);
        let r = g.remove_folder(&k);
        let home = dt.join(".paddock-set-aside");
        let _ = flag("nouchg", &dt);
        let Err(e) = r else {
            panic!("it is not gone, and the prune says {r:?}")
        };
        assert_eq!(e.freed, 0, "{}", e.why);
        assert!(e.why.contains(&home.display().to_string()), "{}", e.why);
        assert!(!dir.exists(), "the folder is not left half-deleted under its own name");
    }

    #[test]
    fn a_second_scheduled_prune_does_not_run_while_one_holds_the_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        std::fs::create_dir_all(&dt).unwrap();
        let s = super::super::setup(HashMap::new(), tmp.path(), Some(&dt));
        let s = super::super::Setup {
            dev_targets: Some(dt.clone()),
            ..s
        };
        let dir = crate::disk::self_clean::lock_dir_of(&dt.join(crate::disk::config::INDEX_FILE));
        let held = crate::disk::self_clean::take_lock(&dir).unwrap();
        let Err(e) = super::super::prune_lock(&s) else {
            panic!("the lock is held")
        };
        assert!(e.contains("holds the lock"), "{e}");
        drop(held);
        assert!(super::super::prune_lock(&s).is_ok(), "free once the first ends");
    }

    /// A clean that main's tool should have made and did not is said, with who makes it.
    #[test]
    fn a_disk_clean_that_is_overdue_is_a_warning() {
        const DAY: u64 = 86_400;
        let now = 1_800_000_000;
        for (done, warns, word) in [
            (Ok(Some(now - 6 * DAY)), false, "finished"),
            (Ok(Some(now - 8 * DAY)), true, "8 days ago"),
            (Ok(None), true, "none finished yet"),
            (Err("the index is locked".to_string()), true, "not known (the index is locked)"),
        ] {
            let said = super::super::clean_line(done.clone(), now);
            assert!(said.starts_with("::warning::") == warns && said.contains(word), "{done:?}: {said}");
            assert_eq!(said.contains("./dev land"), warns && done.is_ok(), "{said}");
        }
    }

    #[test]
    fn a_removal_that_fails_half_way_reports_what_it_removed() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let dir = build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
        // `debug/incremental` goes first (sorted); `release/` is read-only, so its `incremental` cannot be removed.
        std::fs::create_dir_all(dir.join("release/incremental/y")).unwrap();
        std::fs::write(dir.join("release/incremental/y/blob"), b"x").unwrap();
        age_all(&dir, 10 * IN_USE_SECS);
        std::fs::set_permissions(dir.join("release"), std::fs::Permissions::from_mode(0o555)).unwrap();
        age(&dir, 10 * IN_USE_SECS);
        let env = HashMap::new();
        let mut g = ground(&env, &dt);
        let k = kept_of(&mut g, &dir);
        let r = g.remove_incremental(&k);
        std::fs::set_permissions(dir.join("release"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let Err(Failed { freed, why }) = r else {
            return; // running as a user that ignores permissions: the failure cannot be made here
        };
        assert!(freed >= 4096, "the first folder went and is reported: {freed}");
        assert!(!why.is_empty());
        assert!(!dir.join("debug/incremental").exists());
    }

    #[test]
    fn a_folder_that_cannot_be_read_holds_its_locks_unproven() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let dir = build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
        std::fs::set_permissions(dir.join("debug"), std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable = std::fs::read_dir(dir.join("debug")).is_ok();
        let held = super::super::folders::hold_locks(&dir);
        std::fs::set_permissions(dir.join("debug"), std::fs::Permissions::from_mode(0o755)).unwrap();
        if readable {
            return; // running as a user that ignores permissions: the unreadable folder cannot be made here
        }
        let Err(p) = held else {
            panic!("a folder that cannot be read is not proved free")
        };
        assert!(p.ends_with("debug"), "the unreadable folder is named: {p:?}");
    }

    #[test]
    fn a_link_to_a_folder_where_git_fails_is_in_use() {
        // The record names a worktree that is there, but git cannot read it (it is no repository): its state is unknown, so busy.
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let not_a_repo = tmp.path().join("plain-folder");
        std::fs::create_dir_all(&not_a_repo).unwrap();
        let dir = build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
        let mut r = record::read(&dir).unwrap().unwrap();
        r.link = not_a_repo.display().to_string();
        record::write(&dir, &r).unwrap();
        age_all(&dir, 10 * IN_USE_SECS);
        let env = HashMap::new();
        let mut g = ground(&env, &dt);
        let k = kept_of(&mut g, &dir);
        let e = g.remove_incremental(&k).unwrap_err();
        assert!(e.why.contains("its repository cannot be read"), "{}", e.why);
        assert!(dir.join("debug/incremental/x/blob").exists());
        // One that cannot be looked at (its parent is a file here) is not known to be gone.
        std::fs::write(tmp.path().join("file"), "x").unwrap();
        r.link = tmp.path().join("file/w").display().to_string();
        record::write(&dir, &r).unwrap();
        age_all(&dir, 10 * IN_USE_SECS);
        let e = g.remove_incremental(&k).unwrap_err();
        assert!(e.why.contains("it serves the worktree"), "{}", e.why);
        // A link to a folder that is gone is a build folder with no worktree: nothing to lose, so it may go.
        let mut r = record::read(&dir).unwrap().unwrap();
        r.link = tmp.path().join("gone").display().to_string();
        record::write(&dir, &r).unwrap();
        age_all(&dir, 10 * IN_USE_SECS);
        assert!(g.remove_incremental(&k).is_ok());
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
        for e in [g.remove_incremental(&k).unwrap_err(), g.remove_folder(&k).unwrap_err()] {
            assert!(e.why.contains("held by a build"), "{}", e.why);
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
        assert!(e.why.contains("written in the last 2 hours"), "{}", e.why);
        assert!(dir.join("debug/incremental/x/blob").exists());
    }

    /// At 85 % is when builds run and a disk is short: a folder with work in it, or one just written in, stays whatever the disk says.
    #[test]
    fn a_folder_with_work_in_it_or_just_written_in_is_not_pruned() {
        let mut wrong = Vec::new();
        for (what, word) in [
            ("a repository", "a git repository lies in it"),
            ("written deep inside", "written in the last"),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let dt = tmp.path().join("dev-targets");
            let dir = build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
            if what == "a repository" {
                for clone in [dir.join("debug/clone"), dir.join("debug/incremental/clone")] {
                    std::fs::create_dir_all(&clone).unwrap();
                    git(&clone, &["init", "-q", "-b", "main"]);
                    git(&clone, &["commit", "-q", "--allow-empty", "-m", "the only copy"]);
                }
                age_all(&dir, 10 * IN_USE_SECS);
            } else {
                std::fs::create_dir_all(dir.join("debug/build/x/y")).unwrap();
                age_all(&dir, 10 * IN_USE_SECS);
                std::fs::write(dir.join("debug/build/x/y/now"), b"a test run's file").unwrap();
            }
            age(&dir, 10 * IN_USE_SECS);
            let env = HashMap::new();
            let mut g = ground(&env, &dt);
            let k = kept_of(&mut g, &dir);
            for (step, got) in [("incremental", g.remove_incremental(&k)), ("whole", g.remove_folder(&k))] {
                if !got.as_ref().is_err_and(|e| e.why.contains(word) && e.freed == 0) || !dir.join("debug/keep.rlib").exists() {
                    wrong.push(format!("{what}, {step}: {got:?}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    fn git(dir: &Path, args: &[&str]) {
        let mut cmd = crate::git_env::git();
        cmd.arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "maintenance.auto=false",
            ])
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
        age_all(&dir, 10 * IN_USE_SECS);
        let env = HashMap::new();
        let mut g = ground(&env, &dt);
        let k = kept_of(&mut g, &dir);
        let e = g.remove_incremental(&k).unwrap_err();
        assert!(e.why.contains("it serves the worktree") && e.why.contains("is locked"), "{}", e.why);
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
        folder: PathBuf,
    }

    impl Ground for Sim<'_> {
        fn kept(&mut self) -> Result<Vec<Kept>, String> {
            self.inner.kept()
        }
        fn size_of(&mut self, p: &Path) -> u64 {
            self.inner.size_of(p)
        }
        fn used_percent(&mut self) -> Result<u8, String> {
            Ok((self.inner.size_of(&self.folder) * 100 / self.total) as u8)
        }
        fn remove_incremental(&mut self, k: &Kept) -> Result<u64, Failed> {
            self.inner.remove_incremental(k)
        }
        fn remove_folder(&mut self, k: &Kept) -> Result<u64, Failed> {
            self.inner.remove_folder(k)
        }
    }

    #[test]
    fn in_ci_the_emergency_prune_takes_only_the_jobs_own_incremental_data_and_never_old_files_or_the_record() {
        // The runner's folders are bounded by the slot acquire (its 14-day sweep, the idle eviction under 30 GB free, the refusal under
        // 50 GiB). Health deletes no file by age: an old file of a build script's OUT_DIR that cargo thinks fresh must stay, and so
        // must the folder's own owner record.
        let tmp = crate::ci_host::canonical_tempdir();
        let home = paddock_env::winpath::real(tmp.path()).unwrap().join("home");
        let own = home.join(".paddock-ci/target-app-app-s1");
        std::fs::create_dir_all(own.join("debug/build/x-1/out")).unwrap();
        std::fs::create_dir_all(own.join("debug/incremental/x")).unwrap();
        std::fs::write(own.join("debug/incremental/x/blob"), vec![1u8; 200_000]).unwrap();
        std::fs::write(own.join("debug/build/x-1/out/generated.rs"), vec![2u8; 20_000]).unwrap();
        age(&own.join("debug/build/x-1/out/generated.rs"), 30 * 86_400);
        let mut rec = Record::new(Kind::Build, "ci:test");
        rec.last_used = now() - 30 * 86_400;
        record::write(&own, &rec).unwrap();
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
            started_in: None,
            now: now(),
            disk_path: own.clone(),
            df: "df".into(),
        };
        let mut sim = Sim {
            inner,
            total: 250_000,
            folder: own.clone(),
        };
        assert!(
            sim.inner.size_of(&own) * 100 / 250_000 >= 85,
            "the fixture is over the emergency level"
        );
        let o = run(&super::reading(90), &Config::default(), &mut sim, true, Some(Level::Warn));
        assert!(
            !own.join("debug/incremental").exists(),
            "the incremental data went: {:?}",
            o.removed
        );
        assert!(own.join("debug/build/x-1/out/generated.rs").exists(), "an old OUT_DIR file stays");
        assert!(record::path_of(&own).exists(), "the folder's owner record stays");
        assert!(own.exists(), "the job's own folder is never removed whole");
    }
}

// ---- the detached prune ----

mod schedule {
    use super::super::schedule::{self, STARTED_KEY};
    use std::collections::HashMap;

    #[test]
    fn the_child_runs_in_the_folder_the_step_runs_in_where_dev_targets_can_be_derived() {
        // The dev-targets folder is in no git repository: a child started in it cannot read `paddock.worktreeRoot`. The child runs in
        // the worktree the heavy step runs in, and derives dev-targets from there.
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let dt = tmp.path().join("dt");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&dt).unwrap();
        let git = |args: &[&str]| {
            let mut cmd = crate::git_env::git();
            cmd.arg("-C").arg(&repo).args(args);
            let out = paddock_proc::run_bounded(
                cmd,
                paddock_proc::Limits::new(std::time::Duration::from_secs(30)).max_output(1 << 14),
            )
            .unwrap();
            assert!(out.success(), "{}", out.stderr_text());
        };
        git(&["init", "-q"]);
        git(&["config", "--local", "paddock.worktreeRoot", &dt.join("wt").display().to_string()]);
        let cmd = schedule::prune_command(std::path::Path::new("dev"), &repo);
        assert_eq!(cmd.get_current_dir(), Some(repo.as_path()), "started from the step's own folder");
        let from_repo = super::super::setup(HashMap::new(), cmd.get_current_dir().unwrap(), None);
        assert_eq!(from_repo.dev_targets.as_deref(), Some(dt.as_path()), "derivable from there");
        let from_dt = super::super::setup(HashMap::new(), &dt, None);
        assert!(
            from_dt.dev_targets.is_none(),
            "not derivable from the dev-targets folder itself: {:?}",
            from_dt.dev_targets
        );
        let args: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert!(
            args.ends_with(&["health".to_string(), "check".to_string(), "--scheduled".to_string()]),
            "{args:?}"
        );
    }

    #[test]
    fn a_start_within_six_hours_is_not_followed_by_another_whatever_the_disk_says() {
        let tmp = tempfile::tempdir().unwrap();
        let index = schedule::index_of(tmp.path());
        assert_eq!(schedule::due(1_000_000, &index), Ok(()), "no index yet: nothing started before");
        schedule::stamp_started(&index, 1_000_000).unwrap();
        assert_eq!(schedule::read_started(&index), Ok(Some(1_000_000)));
        assert!(schedule::due(1_000_000 + 3600, &index).is_err(), "an hour later");
        assert!(schedule::due(1_000_000 + 7 * 3600, &index).is_ok(), "seven hours later");
        assert!(STARTED_KEY.starts_with("last_health"), "its own row, not the clean's");
    }

    #[test]
    fn a_stamp_that_cannot_be_read_counts_as_a_recent_start() {
        let tmp = tempfile::tempdir().unwrap();
        let index = schedule::index_of(tmp.path());
        std::fs::write(&index, b"this is not a database").unwrap();
        let e = schedule::due(1_000_000, &index).unwrap_err();
        assert!(e.contains("cannot be read"), "{e}");
    }

    #[test]
    fn the_log_lines_carry_the_start_the_pid_the_duration_and_the_outcome() {
        let start = schedule::start_line(1_797_000_000, 4242);
        assert!(start.contains("started at 20") && start.contains("pid 4242"), "{start}");
        let end = schedule::end_line(12.34, 3, 5 << 30, 1);
        assert!(
            end.contains("finished in 12.3 s") && end.contains("removed 3 item(s)") && end.contains("5.0 GiB"),
            "{end}"
        );
    }
}

#[test]
fn only_health_check_prints_the_ok_line_a_heavy_step_prints_none() {
    let o = run(&reading(40), &Config::default(), &mut Fake::new(40, vec![]), false);
    assert!(super::check::lines(&o, false).is_empty(), "the lines a heavy step prints");
    let line = super::check::ok_line(&o).unwrap();
    assert!(
        line.starts_with("health: ok: disk") && !line.contains("::warning") && !line.contains('\n'),
        "{line}"
    );
    let report = super::report(&o, false, &[]);
    assert!(
        report.text.contains("health: ok: disk"),
        "`health check` prints it: {}",
        report.text
    );
}

#[test]
fn a_reading_that_failed_says_not_measured_once() {
    let mut r = reading(40);
    r.disk = Err("df failed: no such folder".into());
    let o = run(&r, &Config::default(), &mut Fake::new(40, vec![]), false);
    let line = super::check::lines(&o, false).into_iter().find(|l| l.contains("disk")).unwrap();
    assert_eq!(line.matches("not measured").count(), 1, "{line}");
    assert!(line.contains("df failed"), "{line}");
}

#[test]
fn a_build_folder_not_made_yet_is_measured_on_its_direct_parent_and_says_so() {
    let tmp = tempfile::tempdir().unwrap();
    let (p, note) = super::build_folder_disk(&tmp.path().join("target"));
    assert_eq!(p, tmp.path());
    let note = note.unwrap();
    assert!(note.contains("measured on") && note.contains("target"), "{note}");
    let there = tmp.path().join("there");
    std::fs::create_dir(&there).unwrap();
    assert_eq!(super::build_folder_disk(&there), (there.clone(), None));
}

#[test]
fn a_build_folder_whose_parent_is_missing_too_a_dangling_link_or_an_unreadable_folder_keeps_its_own_path() {
    let tmp = tempfile::tempdir().unwrap();
    let deep = tmp.path().join("no-such-disk").join("wt").join("target");
    assert_eq!(
        super::build_folder_disk(&deep),
        (deep.clone(), None),
        "one level only: no climbing to another disk"
    );
    #[cfg(unix)]
    {
        let link = tmp.path().join("dangling");
        std::os::unix::fs::symlink(tmp.path().join("gone"), &link).unwrap();
        assert_eq!(super::build_folder_disk(&link), (link.clone(), None));
    }
}

#[test]
fn health_of_a_missing_build_folder_on_a_missing_disk_is_not_measured_through_setup() {
    let tmp = tempfile::tempdir().unwrap();
    let gone = tmp.path().join("no-such-disk").join("wt").join("target");
    let env = HashMap::from([(
        paddock_ci_config::settings::PADDOCK_BUILD_FOLDER.name.to_string(),
        gone.display().to_string(),
    )]);
    let s = super::setup(env, tmp.path(), None);
    assert_eq!(s.disk_path, gone);
    let o = super::check_here(&s, false, false, None);
    let disk = o.findings.iter().find(|f| f.item == Item::Disk).unwrap();
    assert_eq!(disk.level, Level::NotMeasured, "{}", disk.text);
}

#[test]
fn a_path_argument_never_climbs_to_a_parent() {
    let tmp = tempfile::tempdir().unwrap();
    let missing = tmp.path().join("target");
    let s = super::setup(HashMap::new(), tmp.path(), Some(&missing));
    assert_eq!(s.disk_path, missing);
    assert!(s.disk_note.is_none());
}

#[test]
fn the_land_summary_has_no_brackets_inside_brackets_for_a_disk_that_was_not_read() {
    let mut r = reading(40);
    r.disk = Err("df failed: no such folder".into());
    let o = run(&r, &Config::default(), &mut Fake::new(40, vec![]), false);
    let line = super::summary_line(&o);
    assert!(line.starts_with("health: not measured: disk") && !line.contains("(("), "{line}");
    assert!(!line.contains("(disk:"), "{line}");
}

#[test]
fn a_reading_that_could_not_be_read_is_never_a_figure_the_judge_can_pass() {
    // Every field of a reading that can fail is a `Result`: the judge has no default to fall back on (ER-33).
    let mut r = reading(40);
    r.disk = Err("x".into());
    r.load = Err("x".into());
    r.idle_percent = Err("x".into());
    r.memory = Err("x".into());
    r.open_files = Err("x".into());
    let f = super::judge::judge(&r, &Config::default());
    for item in [Item::Disk, Item::Load, Item::Cpu, Item::Memory, Item::Swap, Item::OpenFiles] {
        assert_eq!(f.iter().find(|f| f.item == item).unwrap().level, Level::NotMeasured, "{item:?}");
    }
}

#[test]
fn kept_folders_that_cannot_be_listed_are_not_measured_never_none_found_and_an_emergency_prune_says_so() {
    let mut g = Fake::new(90, vec![kept("a-1", 10, false, false)]);
    g.list_error = Some("/dt cannot be listed: permission denied".into());
    let o = run_with(&reading(90), &Config::default(), &mut g, true, Some(Level::Warn));
    assert!(g.removed.is_empty() && o.removed.is_empty(), "nothing removed on a guess");
    assert!(o.biggest.is_empty());
    let notes = o.notes.join("\n");
    assert!(
        notes.contains("could not be listed") && notes.contains("not measured") && notes.contains("nothing was pruned"),
        "{notes}"
    );
}

#[test]
fn the_measured_on_note_reaches_the_printed_line_and_only_for_a_disk_that_was_read() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("target");
    let key = paddock_ci_config::settings::PADDOCK_BUILD_FOLDER.name.to_string();
    let env = HashMap::from([(key.clone(), folder.display().to_string())]);
    let s = super::setup(env, tmp.path(), None);
    let o = super::check_here(&s, false, false, None);
    let printed = super::check::ok_line(&o).unwrap_or_default() + &super::check::lines(&o, true).join("\n");
    assert!(printed.contains("measured on") && printed.contains("is not made yet"), "{printed}");
    // A reading that failed names nothing it did not measure.
    let env = HashMap::from([
        (key, folder.display().to_string()),
        (
            paddock_ci_config::settings::PADDOCK_DF.name.to_string(),
            "/no/such/df-program".to_string(),
        ),
    ]);
    let s = super::setup(env, tmp.path(), None);
    let o = super::check_here(&s, false, false, None);
    let disk = o.findings.iter().find(|f| f.item == Item::Disk).unwrap();
    assert_eq!(disk.level, Level::NotMeasured, "{}", disk.text);
    assert!(!disk.text.contains("measured on"), "{}", disk.text);
}

#[test]
fn a_build_folder_in_an_unreadable_parent_keeps_its_own_path() {
    // The read error is injected: a real unreadable folder cannot be made by a process that is root (CI's Linux jobs: mode 0o000 does not
    // stop it, run 11422) or on Windows, so a test on the real file system measured nothing there.
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("locked").join("target");
    // The parent is there, so a wrong answer (the parent's disk) is possible: only the error kind keeps the folder itself.
    std::fs::create_dir(tmp.path().join("locked")).unwrap();
    let denied = |_: &std::path::Path| Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
    let got = super::build_folder_disk_with(&folder, &denied);
    assert_eq!(
        got,
        (folder.clone(), None),
        "PermissionDenied is not NotFound: the folder itself, then `not measured`"
    );
    // The control: the same folder, answered NotFound with its parent there, is judged on the parent.
    let missing = |_: &std::path::Path| Err(std::io::Error::from(std::io::ErrorKind::NotFound));
    let (path, note) = super::build_folder_disk_with(&folder, &missing);
    assert_eq!(path, tmp.path().join("locked"));
    assert!(note.is_some());
}

/// A branch's tool would prune by rules that never landed. In a folder without `origin/main` it is not known whose tool this is, so no
/// prune starts there, however full the disk is.
#[cfg(unix)]
#[test]
fn a_heavy_step_starts_no_prune_when_the_tool_is_not_shown_to_be_mains() {
    let tmp = tempfile::tempdir().unwrap();
    let df = paddock_testkit::StandIn::new(tmp.path(), "df-full")
        .answers(
            paddock_testkit::Actions::new()
                .stdout("Filesystem 1024-blocks Used Available Capacity Mounted on")
                .stdout("/dev/x 3906000000 3600000000 306000000 93% /"),
        )
        .install()
        .unwrap();
    let env = HashMap::from([
        ("PADDOCK_DEV_TARGETS".to_string(), tmp.path().display().to_string()),
        (
            paddock_ci_config::settings::PADDOCK_DF.name.to_string(),
            df.program().display().to_string(),
        ),
    ]);
    let (_, said) = super::on_heavy_step_as(tmp.path(), &env, false).unwrap();
    let said = said.join("\n");
    assert!(said.contains("the prune is not started: only main's tool starts it"), "{said}");
    assert!(!tmp.path().join(super::schedule::LOG_FILE).exists(), "nothing was started: {said}");
}
