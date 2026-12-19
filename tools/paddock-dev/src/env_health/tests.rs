use super::check::{Ground, Kept, Outcome, run};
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
    for item in [Item::Memory, Item::Swap, Item::OpenFiles, Item::Sccache] {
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

/// A machine made by hand: kept folders with their sizes, the disk's use falling as things are removed.
struct Fake {
    kept: Vec<Kept>,
    used: u8,
    /// Points of disk use each removal gives back.
    per_removal: u8,
    removed: Vec<(PathBuf, &'static str)>,
    fail: bool,
}

impl Fake {
    fn new(used: u8, kept: Vec<Kept>) -> Fake {
        Fake {
            kept,
            used,
            per_removal: 5,
            removed: Vec::new(),
            fail: false,
        }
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
        Ok(self.used)
    }
    fn remove_incremental(&mut self, k: &Kept) -> Result<u64, String> {
        if self.fail {
            return Err("busy".into());
        }
        self.removed.push((k.path.clone(), "incremental"));
        self.used = self.used.saturating_sub(self.per_removal);
        Ok(GIB)
    }
    fn remove_folder(&mut self, k: &Kept) -> Result<u64, String> {
        if self.fail {
            return Err("busy".into());
        }
        self.removed.push((k.path.clone(), "folder"));
        self.used = self.used.saturating_sub(self.per_removal);
        Ok(2 * GIB)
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

#[test]
fn a_warning_names_the_biggest_kept_folders_and_deletes_nothing() {
    let mut g = Fake::new(75, four());
    let o = run(&reading(75), &Config::default(), &mut g, true);
    assert!(g.removed.is_empty(), "{:?}", g.removed);
    assert!(o.removed.is_empty());
    let names: Vec<_> = o
        .biggest
        .iter()
        .map(|(p, _)| p.file_name().unwrap().to_string_lossy().to_string())
        .collect();
    assert_eq!(names, ["old-22", "mid-9", "busy-7", "new-3"], "biggest first");
    assert_eq!(o.biggest[0].1, 22 * GIB);
}

#[test]
fn an_ok_disk_measures_no_folder_and_removes_nothing() {
    let mut g = Fake::new(40, four());
    let o = run(&reading(40), &Config::default(), &mut g, true);
    assert!(g.removed.is_empty() && o.biggest.is_empty() && o.removed.is_empty());
}

#[test]
fn only_the_emergency_level_prunes_oldest_first_and_stops_below_the_warning_level() {
    let mut g = Fake::new(85, four());
    g.per_removal = 6;
    let o = run(&reading(85), &Config::default(), &mut g, true);
    // 85 -> 79 -> 73 -> 67 (below 70): three removals, each the oldest folder that is not in use; the busy one is never touched.
    let order: Vec<_> = g
        .removed
        .iter()
        .map(|(p, w)| (p.file_name().unwrap().to_string_lossy().to_string(), *w))
        .collect();
    assert_eq!(
        order,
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
fn whole_folders_go_only_after_every_incremental_cache_and_never_the_jobs_own_or_one_in_use() {
    let mut folders = four();
    folders.push(kept("own-30", 10, true, true));
    let mut g = Fake::new(99, folders);
    g.per_removal = 1;
    let o = run(&reading(99), &Config::default(), &mut g, true);
    let w: Vec<_> = g
        .removed
        .iter()
        .map(|(p, w)| (p.file_name().unwrap().to_string_lossy().to_string(), *w))
        .collect();
    let firsts: Vec<_> = w.iter().take(4).cloned().collect();
    assert_eq!(
        firsts,
        [
            ("old-22".to_string(), "incremental"),
            ("mid-9".to_string(), "incremental"),
            ("new-3".to_string(), "incremental"),
            ("own-30".to_string(), "incremental")
        ],
        "the job's own folder is the last of the first round"
    );
    let whole: Vec<_> = w.iter().skip(4).collect();
    assert!(
        whole.iter().all(|(n, what)| *what == "folder" && n != "own-30" && n != "busy-7"),
        "{w:?}"
    );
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
fn the_summary_line_is_one_line_ok_or_naming_what_is_wrong() {
    let o = run(&reading(40), &Config::default(), &mut Fake::new(40, vec![]), false);
    let ok = super::summary_line(&o);
    assert!(ok.starts_with("health: ok") && !ok.contains('\n'), "{ok}");
    let mut r = reading(75);
    r.sccache_listening = false;
    let o = run(&r, &Config::default(), &mut Fake::new(75, vec![]), false);
    let bad = super::summary_line(&o);
    assert!(bad.starts_with("health: WARN disk, sccache") && !bad.contains('\n'), "{bad}");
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
}

#[test]
fn git_config_beats_the_machine_file_which_beats_the_default() {
    let file = "disk-warn-percent = 60\ndisk-emergency-percent = 80\nmemory-low-mib = 512\nload-warn = 9.5\n";
    let r = config::resolve(&git_of(&[("paddock.health.disk-warn-percent", "65")]), Some(file));
    assert_eq!(r.config.disk_warn_percent, 65, "git config wins");
    assert_eq!(r.config.disk_emergency_percent, 80, "the file beats the default");
    assert_eq!(r.config.memory_low_mib, 512);
    assert_eq!(r.config.load_warn, Some(9.5));
    assert_eq!(r.config.swap_used_percent, 50, "the rest are the defaults");
    assert!(r.notes.is_empty(), "{:?}", r.notes);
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

mod real {
    use super::super::check::Ground;
    use super::super::folders::{IN_USE_SECS, RealGround};
    use crate::disk::record::{self, Kind, Record};
    use std::collections::HashMap;

    fn build_folder(dt: &std::path::Path, name: &str, last_used: u64) -> std::path::PathBuf {
        let dir = dt.join(name);
        std::fs::create_dir_all(dir.join("debug/incremental/x")).unwrap();
        std::fs::write(dir.join("debug/incremental/x/blob"), vec![0u8; 4096]).unwrap();
        std::fs::write(dir.join("debug/keep.rlib"), b"keep").unwrap();
        let mut r = Record::new(Kind::Build, "builder:test");
        r.last_used = last_used;
        record::write(&dir, &r).unwrap();
        dir
    }

    #[test]
    fn kept_folders_are_the_build_records_of_the_dev_targets_folder_and_recent_ones_are_in_use() {
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let now = 1_000_000;
        let old = build_folder(&dt, "old-crates", now - 10 * IN_USE_SECS);
        let recent = build_folder(&dt, "recent-crates", now - 60);
        std::fs::create_dir_all(dt.join("not-a-build/target")).unwrap();
        let env = HashMap::new();
        let mut g = RealGround {
            env: &env,
            dev_targets: Some(dt.clone()),
            now,
            disk_path: dt.clone(),
            df: "df".into(),
        };
        let mut kept = g.kept();
        kept.sort_by(|a, b| a.path.cmp(&b.path));
        assert_eq!(
            kept.iter().map(|k| k.path.clone()).collect::<Vec<_>>(),
            [old.clone(), recent.clone()]
        );
        assert_eq!(kept.iter().map(|k| k.in_use).collect::<Vec<_>>(), [false, true]);
        assert!(g.size_of(&old) >= 4096);
    }

    #[test]
    fn pruning_removes_incremental_data_then_the_folder_under_its_root_and_refuses_one_in_use() {
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let now = 1_000_000;
        let old = build_folder(&dt, "old-crates", now - 10 * IN_USE_SECS);
        let recent = build_folder(&dt, "recent-crates", now - 60);
        let env = HashMap::new();
        let mut g = RealGround {
            env: &env,
            dev_targets: Some(dt.clone()),
            now,
            disk_path: dt.clone(),
            df: "df".into(),
        };
        let kept = g.kept();
        let k_old = kept.iter().find(|k| k.path == old).unwrap().clone();
        let k_recent = kept.iter().find(|k| k.path == recent).unwrap().clone();
        assert!(g.remove_incremental(&k_recent).is_err(), "in use");
        assert!(recent.join("debug/incremental/x/blob").exists());
        assert!(g.remove_incremental(&k_old).unwrap() >= 4096);
        assert!(!old.join("debug/incremental").exists());
        assert!(old.join("debug/keep.rlib").exists(), "only the incremental caches go first");
        assert!(g.remove_folder(&k_recent).is_err());
        assert!(g.remove_folder(&k_old).unwrap() > 0);
        assert!(!old.exists() && recent.exists() && dt.exists());
        let own = super::kept("own-1", 1, true, true);
        assert!(g.remove_folder(&own).unwrap_err().contains("never removed whole"));
    }
}
