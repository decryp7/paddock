use super::check::{Failed, Found, Ground, Kept, Outcome, run as run_with};
use super::config::{self, Config};
use super::judge::{Item, Level, judge, worst};
use super::read::{DiskUse, Memory, Reading};
use crate::git_ask::Said;
use crate::local_sccache::Listening;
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
        cores: Ok(14),
        load: Ok((2.0, 3.0)),
        idle_percent: Ok(80.0),
        memory: Ok(Memory {
            available_mb: 16_000,
            total_mb: 32_000,
            swap_used_mb: 0,
            swap_total_mb: 4096,
        }),
        open_files: Ok(Some(10_240)),
        sccache_listening: Listening::Yes,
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
    r.cores = Ok(7);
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
    r.sccache_listening = Listening::No;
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
    run_with(r, &Ok(c.clone()), g, prune, Some(Level::Warn))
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
    /// What stands beside the kept folders and can't be looked at.
    unread: Vec<String>,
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
            unread: Vec::new(),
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
    fn kept(&mut self) -> Result<Found, String> {
        match &self.list_error {
            Some(e) => Err(e.clone()),
            None => Ok(Found {
                kept: self.kept.clone(),
                unread: self.unread.clone(),
            }),
        }
    }
    fn size_of(&mut self, path: &Path) -> Result<u64, String> {
        // The folder name's digit is its size in GiB; one without a digit can't be read.
        let n: u64 = path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .chars()
            .filter(char::is_ascii_digit)
            .collect::<String>()
            .parse()
            .map_err(|_| "shut".to_string())?;
        Ok(n * GIB)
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
        let o = run_with(&reading(used), &Ok(Config::default()), &mut g, false, None);
        assert!(o.biggest.is_empty(), "no folder is walked before the step goes on (disk {used}%)");
    }
    let o = run_with(
        &reading(90),
        &Ok(Config::default()),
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
    r.sccache_listening = Listening::No;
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
fn a_server_that_could_not_be_asked_for_is_not_measured() {
    let mut r = reading(40);
    r.sccache_listening = Listening::NotKnown("connection timed out".into());
    let found = judge(&r, &Config::default());
    let of = found.iter().find(|x| x.item == Item::Sccache).unwrap();
    assert!(of.level != Level::Ok && of.text.contains("connection timed out"), "{of:?}");
}

#[test]
fn sccache_not_listening_and_a_low_open_file_limit_are_not_in_a_jobs_lines() {
    let mut r = reading(40);
    r.sccache_listening = Listening::No;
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

fn git_of(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (format!("paddock.health.{k}"), v.to_string())).collect()
}

#[test]
fn defaults_live_in_code_and_need_no_file_or_git_setting() {
    let c = config::resolve(&git_of(&[]), None).unwrap();
    assert_eq!(c, Config::default());
    assert_eq!((c.disk_warn_percent, c.disk_emergency_percent), (70, 85));
    assert_eq!(c.disk_prune_to_percent, 80, "kubelet's 85 to 80");
}

#[test]
fn git_config_beats_the_machine_file_which_beats_the_default() {
    let file = "disk-warn-percent = 60\ndisk-emergency-percent = 90\nmemory-low-mib = \"512\"\nload-warn = 9.5\n";
    let c = config::resolve(&git_of(&[("disk-warn-percent", "65")]), Some(file)).unwrap();
    assert_eq!(c.disk_warn_percent, 65, "git config wins");
    assert_eq!(c.disk_emergency_percent, 90, "the file beats the default");
    assert_eq!((c.memory_low_mib, c.load_warn), (512, Some(9.5)));
    assert_eq!(c.swap_used_percent, 50, "the rest are the defaults");
    let c = config::resolve(&git_of(&[("disk-prune-to-percent", "75")]), None).unwrap();
    assert_eq!(c.disk_prune_to_percent, 75);
}

/// A person who wrote 95 and mistyped it did not ask for a prune at 85: the reason says what is wrong and what to do.
#[test]
fn a_wrong_setting_makes_the_limits_not_known() {
    for (git, file, wrong) in [
        (&[][..], "this is [not toml", "not valid TOML"),
        (
            &[],
            "disk-emergency-precent = 95\n",
            "health.toml: disk-emergency-precent is no setting",
        ),
        (&[("disk-warn", "95")], "", "git config: disk-warn is no setting"),
        (
            &[],
            "disk-emergency-percent = \"95%\"\n",
            "health.toml: disk-emergency-percent = \"95%\"",
        ),
        (&[], "load-warn = true\n", "load-warn = \"a boolean\" is not a number"),
        (&[("memory-low-mib", "lots")], "", "git config: memory-low-mib = \"lots\""),
        (
            &[("load-warn", "")],
            "load-warn = 9\n",
            "git config: load-warn = \"\" is not a number",
        ),
        (&[], "disk-warn-percent = 90\n", "must satisfy"),
        (&[("disk-prune-to-percent", "90")], "", "must satisfy"),
    ] {
        let why = config::resolve(&git_of(git), Some(file)).unwrap_err();
        assert!(why.contains(wrong) && why.contains("Next: correct"), "{why}");
    }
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
        let out = paddock_proc::run_bounded(cmd, paddock_proc::Limits::hang_guarded().max_output(1 << 14)).unwrap();
        assert!(out.success(), "{}", crate::log_text::describe_output(&out));
    };
    git(&["init", "-q"]);
    git(&["config", "--local", "paddock.health.disk-warn-percent", "55"]);
    let set = config::from_git(dir.path()).unwrap();
    assert_eq!(
        set,
        HashMap::from([("paddock.health.disk-warn-percent".to_string(), "55".to_string())])
    );
}

/// Exit 1 says that nothing is set. Every other end but a whole answer leaves the limits unknown, and then the fullest disk is pruned by no
/// default: nothing is removed, every resource with a limit is not measured, and the reason is said.
#[test]
fn limits_that_git_could_not_say_are_not_known_and_nothing_is_pruned() {
    use paddock_proc::{Outcome, Output};
    let set = "paddock.health.disk-emergency-percent 99\npaddock.health.disk-prune-to-percent 98\n";
    let ran = |code: u8, out: &str| Output::fake(Outcome::fake_exit(code), out, if code > 1 { "fatal: bad config" } else { "" });
    let ended = Output::fake(Outcome::TimedOut, "", "").cut_stdout().cut_stderr();
    for (what, ran, known, pruned) in [
        ("nothing set: the defaults", ran(1, ""), true, true),
        ("a limit above the disk's use", ran(0, set), true, false),
        (
            "a setting without a value",
            ran(0, &format!("{set}paddock.health.load-warn\n")),
            false,
            false,
        ),
        ("a cut answer", ran(0, set).cut_stdout(), false, false),
        ("a cut `nothing`", ran(1, "").cut_stderr(), false, false),
        ("a time-out", ended, false, false),
        ("git failed", ran(128, ""), false, false),
        ("a line git could not read", ran(3, set), false, false),
    ] {
        let set = config::git_values(&mut |_| Said::of(&ran).map_err(|cut| cut.to_string()));
        let limits = set.and_then(|found| config::resolve(&found, None));
        assert_eq!(limits.is_ok(), known, "{what}: {limits:?}");
        let mut g = Fake::new(96, four());
        let o = run_with(&reading(96), &limits, &mut g, true, Some(Level::Warn));
        assert_eq!(!g.removed.is_empty(), pruned, "{what}: {:?}", g.removed);
        for f in o.findings.iter().filter(|f| !matches!(f.item, Item::Cpu | Item::Sccache)) {
            assert_eq!(f.level != Level::NotMeasured, known, "{what}: {f:?}");
            assert!(
                f.item != Item::Disk || f.text.starts_with("96% used"),
                "{what}: the figure is shown: {f:?}"
            );
        }
        assert_eq!(
            o.notes
                .iter()
                .any(|n| n.contains("are not known") && n.contains("nothing is pruned")),
            !known,
            "{what}: {:?}",
            o.notes
        );
    }
}

/// Through [`super::setup`]: the machine's own file is there and can't be read, so its limits are not known.
#[test]
fn a_limits_file_that_cannot_be_read_is_not_an_absent_one() {
    let tmp = tempfile::tempdir().unwrap();
    let env = HashMap::from([("XDG_CONFIG_HOME".to_string(), tmp.path().display().to_string())]);
    assert!(super::setup(env.clone(), tmp.path(), None).limits.is_ok(), "no file: the defaults");
    // A folder in the file's place: there, and no text on any system.
    std::fs::create_dir_all(tmp.path().join("paddock").join("health.toml")).unwrap();
    let limits = super::setup(env, tmp.path(), None).limits;
    let o = run_with(&reading(96), &limits, &mut Fake::new(96, four()), true, None);
    let said = o.notes.join("\n");
    assert!(said.contains("cannot be read") && said.contains("the right to read it"), "{said}");
    assert!(!said.contains("--get-regexp"), "git is not the one to ask: {said}");
}

// ---- the real ground ----

#[cfg(unix)]
mod real {
    use super::super::check::{Failed, Found, Ground, Kept, run};
    use super::super::config::Config;
    use super::super::folders::{IN_USE_SECS, LOCK_FILES, RealGround, in_use_with};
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
        for lock in LOCK_FILES {
            std::fs::write(dir.join("debug").join(lock), b"").unwrap();
        }
        let mut r = Record::new(Kind::Build, "builder:test");
        r.last_used = now() - idle;
        record::write(&dir, &r).unwrap();
        age(&dir, idle);
        dir
    }

    fn ground<'a>(env: &'a HashMap<String, String>, dt: &Path) -> RealGround<'a> {
        RealGround {
            env,
            dev_targets: Ok(Some(dt.to_path_buf())),
            now: now(),
            disk_path: dt.to_path_buf(),
            df: "df".into(),
        }
    }

    fn no_processes() -> Result<Vec<PathBuf>, String> {
        Ok(Vec::new())
    }

    fn kept_of(g: &mut RealGround<'_>, dir: &Path) -> Kept {
        g.kept().unwrap().kept.into_iter().find(|k| k.path == dir).unwrap()
    }

    /// `prune` meets a folder with another volume in its incremental cache; everything stays, and the message says where the volume is.
    fn another_volume_keeps_it(prune: fn(&mut RealGround<'_>, &Kept) -> Result<u64, Failed>) {
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let dir = build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
        let theirs = dir
            .join("debug/incremental/x")
            .join(crate::safe_remove::leftover::MOUNTED)
            .join("f");
        std::fs::create_dir_all(theirs.parent().unwrap()).unwrap();
        std::fs::write(&theirs, "theirs").unwrap();
        let env = HashMap::new();
        let mut g = ground(&env, &dt);
        let k = kept_of(&mut g, &dir);
        let e = prune(&mut g, &k).unwrap_err();
        assert!(e.why.contains("another volume is mounted at") && e.freed == 0, "{e:?}");
        assert!(theirs.try_exists().unwrap() && dir.join("debug/keep.rlib").try_exists().unwrap());
        assert!(!dt.join("tt").try_exists().unwrap(), "nothing was moved");
    }

    #[test]
    fn an_incremental_cache_with_another_volume_in_it_is_not_pruned() {
        another_volume_keeps_it(|g, k| g.remove_incremental(k));
    }

    #[test]
    fn a_folder_with_another_volume_in_it_is_not_pruned() {
        another_volume_keeps_it(|g, k| g.remove_folder(k));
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
        let mut kept = g.kept().unwrap().kept;
        kept.sort_by(|a, b| a.path.cmp(&b.path));
        assert_eq!(kept.iter().map(|k| k.path.clone()).collect::<Vec<_>>(), [old.clone(), recent]);
        assert_eq!(kept.iter().map(|k| k.in_use).collect::<Vec<_>>(), [false, true]);
        assert!(g.size_of(&old).unwrap() >= 4096);
    }

    /// A record that can't be read (a folder in its place, for root too) may be a build folder's: it is named, and the others are listed.
    #[test]
    fn a_folder_whose_record_cannot_be_read_is_named_beside_the_others() {
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let old = build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
        let bad = dt.join("bad-crates");
        std::fs::create_dir_all(record::path_of(&bad)).unwrap();
        assert!(record::read(&bad).is_err(), "the look fails here");
        let env = HashMap::new();
        let found = ground(&env, &dt).kept().unwrap();
        assert_eq!(found.kept.iter().map(|k| &k.path).collect::<Vec<_>>(), [&old]);
        let [said] = &found.unread[..] else { panic!("{:?}", found.unread) };
        assert!(said.contains("bad-crates") && said.contains("delete the folder by hand"), "{said}");
    }

    /// Whose the job's own folder is can't be asked with a name that nobody can look at. The others are listed all the same.
    #[test]
    fn a_job_folder_that_nobody_can_look_at_is_named_beside_the_others() {
        let tmp = tempfile::tempdir().unwrap();
        let other = build_folder(tmp.path(), "other", 2 * IN_USE_SECS);
        let env = HashMap::from([(
            paddock_ci_config::settings::PADDOCK_BUILD_FOLDER.name.to_string(),
            "a\0b".to_string(),
        )]);
        let mut g = ground(&env, tmp.path());
        assert!(g.own().unwrap_err().contains("is not known"));
        let found = g.kept().unwrap();
        assert_eq!(found.kept.iter().map(|k| k.path.clone()).collect::<Vec<_>>(), [other]);
        assert!(
            found
                .unread
                .iter()
                .any(|why| why.contains("is this job's own build folder is not known")),
            "{:?}",
            found.unread
        );
    }

    /// A folder deep in the output that can't be listed may hold one more cache: what is known goes, and the rest is said.
    #[test]
    fn an_output_folder_that_cannot_be_listed_is_said_when_the_caches_go() {
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
        }
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let dir = build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
        let deep = dir.join("debug/build/x");
        std::fs::create_dir_all(&deep).unwrap();
        age(&dir, 10 * IN_USE_SECS);
        let env = HashMap::new();
        let mut g = ground(&env, &dt);
        let k = kept_of(&mut g, &dir);
        let shut = paddock_testkit::shut_folder(&deep, 0o000);
        let r = g.remove_incremental(&k);
        drop(shut);
        let Err(Failed { freed, why }) = r else {
            panic!("a folder that cannot be listed is said")
        };
        assert!(freed >= 4096 && why.contains("debug/build/x cannot be read"), "{freed}: {why}");
        assert!(!dir.join("debug/incremental").try_exists().unwrap());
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
        assert_eq!(s.dev_targets, Ok(None));
    }

    /// A whole folder goes the way the daily clean's do: cargo's lock files stay, and nothing is left below `tt`.
    #[test]
    fn pruning_removes_incremental_data_then_everything_but_cargos_locks_and_the_record() {
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let old = build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
        let env = HashMap::new();
        let mut g = ground(&env, &dt);
        let k = kept_of(&mut g, &old);
        assert!(g.remove_incremental(&k).unwrap() >= 4096);
        assert!(!old.join("debug/incremental").try_exists().unwrap());
        assert!(
            old.join("debug/keep.rlib").try_exists().unwrap(),
            "only the incremental caches go first"
        );
        age(&old, 10 * IN_USE_SECS);
        assert!(g.remove_folder(&k).unwrap() > 0);
        let names = |d: &Path| {
            let mut v: Vec<_> = std::fs::read_dir(d)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            v.sort();
            v
        };
        assert_eq!(names(&old), [record::FILE, "debug"]);
        assert_eq!(names(&old.join("debug")).len(), LOCK_FILES.len());
        assert!(names(&dt.join("tt")).is_empty());
        assert_eq!(g.remove_folder(&k), Ok(0), "there is nothing left to do");
    }

    #[test]
    fn a_whole_folder_that_cannot_be_moved_is_as_it_was() {
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
        }
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let dir = build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
        let shut = paddock_testkit::shut_folder(&dir.join("debug"), 0o555);
        let env = HashMap::new();
        let mut g = ground(&env, &dt);
        let k = kept_of(&mut g, &dir);
        let r = g.remove_folder(&k);
        drop(shut);
        let e = r.unwrap_err();
        assert!(e.why.contains("cannot be moved") && e.freed == 0, "{e:?}");
        assert!(dir.join("debug/keep.rlib").try_exists().unwrap() && dir.join("debug/incremental/x/blob").try_exists().unwrap());
        assert!(std::fs::read_dir(dt.join("tt")).unwrap().next().is_none());
    }

    #[test]
    fn a_second_scheduled_prune_does_not_run_while_one_holds_the_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        std::fs::create_dir_all(&dt).unwrap();
        let s = super::super::setup(HashMap::new(), tmp.path(), Some(&dt));
        let s = super::super::Setup {
            dev_targets: Ok(Some(dt.clone())),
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

    #[test]
    fn a_removal_that_fails_half_way_reports_what_it_removed() {
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
        }
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let dir = build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
        // `debug/incremental` goes first (sorted); `release/` is read-only, so its `incremental` cannot be removed.
        std::fs::create_dir_all(dir.join("release/incremental/y")).unwrap();
        std::fs::write(dir.join("release/incremental/y/blob"), b"x").unwrap();
        let shut = paddock_testkit::shut_folder(&dir.join("release"), 0o555);
        age(&dir, 10 * IN_USE_SECS);
        let env = HashMap::new();
        let mut g = ground(&env, &dt);
        let k = kept_of(&mut g, &dir);
        let r = g.remove_incremental(&k);
        drop(shut);
        let Err(Failed { freed, why }) = r else {
            panic!("a cache that cannot be removed is said")
        };
        assert!(freed >= 4096, "the first folder went and is reported: {freed}");
        assert!(!why.is_empty());
        assert!(!dir.join("debug/incremental").try_exists().unwrap());
    }

    #[test]
    fn a_folder_that_cannot_be_read_holds_its_locks_unproven() {
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let dir = build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
        let shut = paddock_testkit::shut_folder(&dir.join("debug"), 0o000);
        let readable = std::fs::read_dir(dir.join("debug")).is_ok();
        let held = super::super::folders::hold_locks(&dir);
        drop(shut);
        if readable {
            paddock_testkit::not_measured!("this user may read every folder");
        }
        let Err(p) = held else {
            panic!("a folder that cannot be read is not proved free")
        };
        assert!(p.contains("debug cannot be read") && p.contains("not known"), "{p}");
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
        age(&dir, 10 * IN_USE_SECS);
        let env = HashMap::new();
        let mut g = ground(&env, &dt);
        let k = kept_of(&mut g, &dir);
        let e = g.remove_incremental(&k).unwrap_err();
        assert!(e.why.contains("git does not say what is in"), "{}", e.why);
        assert!(dir.join("debug/incremental/x/blob").try_exists().unwrap());
        // A link to a folder that is gone is a build folder with no worktree: nothing to lose, so it may go.
        let mut r = record::read(&dir).unwrap().unwrap();
        r.link = tmp.path().join("gone").display().to_string();
        record::write(&dir, &r).unwrap();
        age(&dir, 10 * IN_USE_SECS);
        assert!(g.remove_incremental(&k).is_ok());
    }

    /// A look that failed is not "gone": the build folder of a worktree that nobody can look at (a name with a zero byte, for root too) stays.
    #[test]
    fn a_folder_whose_worktree_cannot_be_looked_at_is_in_use() {
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let dir = build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
        let mut r = record::read(&dir).unwrap().unwrap();
        r.link = "a\0b".into();
        record::write(&dir, &r).unwrap();
        age(&dir, 10 * IN_USE_SECS);
        let env = HashMap::new();
        let mut g = ground(&env, &dt);
        let k = kept_of(&mut g, &dir);
        for done in [g.remove_incremental(&k), g.remove_folder(&k)] {
            let e = done.unwrap_err();
            assert!(e.why.contains("could not be looked at"), "{}", e.why);
        }
        assert!(dir.join("debug/incremental/x/blob").try_exists().unwrap());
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
        assert!(dir.join("debug/incremental/x/blob").try_exists().unwrap() && dir.join("debug/keep.rlib").try_exists().unwrap());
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
        assert!(record::touch(&dir).unwrap());
        let e = g.remove_incremental(&k).unwrap_err();
        assert!(e.why.contains("was used"), "{}", e.why);
        assert!(dir.join("debug/incremental/x/blob").try_exists().unwrap());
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

    /// The record was there when the folder was listed, and can't be read right before the delete.
    #[test]
    fn a_folder_whose_record_cannot_be_read_any_more_is_not_idle() {
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let dir = build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
        let env = HashMap::new();
        let mut g = ground(&env, &dt);
        let k = kept_of(&mut g, &dir);
        std::fs::write(record::path_of(&dir), "= = =").unwrap();
        let e = super::super::folders::judge(&k, &[&dir], g.now, Ok(0), &no_processes).unwrap_err();
        assert!(e.contains("its owner record cannot be read"), "{e}");
    }

    /// Without its lock a build could start in the folder unseen while it goes.
    #[cfg(unix)]
    #[test]
    fn a_folder_in_which_cargos_lock_cannot_be_made_stays() {
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
        }
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let dir = build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
        std::fs::remove_file(dir.join("debug").join(LOCK_FILES[2])).unwrap();
        age(&dir, 10 * IN_USE_SECS);
        let shut = paddock_testkit::shut_folder(&dir.join("debug"), 0o555);
        let env = HashMap::new();
        let mut g = ground(&env, &dt);
        let k = kept_of(&mut g, &dir);
        let r = g.remove_folder(&k);
        drop(shut);
        let e = r.unwrap_err();
        assert!(
            e.why.contains(LOCK_FILES[2]) && e.why.contains("cannot be opened") && e.freed == 0,
            "{e:?}"
        );
        assert!(dir.join("debug/keep.rlib").try_exists().unwrap());
    }

    #[test]
    fn a_folder_whose_last_write_cannot_be_read_is_not_idle() {
        let tmp = tempfile::tempdir().unwrap();
        let dt = tmp.path().join("dev-targets");
        let dir = build_folder(&dt, "old-crates", 10 * IN_USE_SECS);
        let env = HashMap::new();
        let mut g = ground(&env, &dt);
        let k = kept_of(&mut g, &dir);
        let asked = |written| super::super::folders::judge(&k, &[&dir], g.now, written, &no_processes);
        assert_eq!(asked(Ok(0)), Ok(()), "the same folder with a time is idle");
        let e = asked(Err(std::io::Error::other("no time here"))).unwrap_err();
        assert!(e.contains("last written to cannot be read") && e.contains("no time here"), "{e}");
    }

    fn git(dir: &Path, args: &[&str]) {
        let mut cmd = crate::git_env::git();
        cmd.arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args);
        let out = paddock_proc::run_bounded(cmd, paddock_proc::Limits::hang_guarded().max_output(1 << 16)).unwrap();
        assert!(out.success(), "{args:?}: {}", crate::log_text::describe_output(&out));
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
        assert!(e.why.contains("worktree it serves is live"), "{}", e.why);
        assert!(dir.join("debug/incremental/x/blob").try_exists().unwrap());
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
        assert!(
            ground(&mine, tmp.path()).own().unwrap().is_some(),
            "this slot's folder is the job's own"
        );
        let theirs = env_for(&ci.join("target-app-app-s2"));
        assert!(
            ground(&theirs, tmp.path()).own().unwrap().is_none(),
            "another slot's folder belongs to a job that may be running"
        );
        let outside = env_for(&home);
        assert!(ground(&outside, tmp.path()).own().unwrap().is_none());
    }

    /// A ground over a real folder whose disk use is how many bytes the folder holds.
    struct Sim<'a> {
        inner: RealGround<'a>,
        total: u64,
        folder: PathBuf,
    }

    impl Ground for Sim<'_> {
        fn kept(&mut self) -> Result<Found, String> {
            self.inner.kept()
        }
        fn size_of(&mut self, p: &Path) -> Result<u64, String> {
            self.inner.size_of(p)
        }
        fn used_percent(&mut self) -> Result<u8, String> {
            Ok((self.inner.size_of(&self.folder)? * 100 / self.total) as u8)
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
        // The runner's folders are bounded by the slot acquire (its 14-day sweep, the idle eviction and the refusal under 50 GiB
        // free). Health deletes no file by age: an old file of a build script's OUT_DIR that cargo thinks fresh must stay, and so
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
            dev_targets: Ok(None),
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
            sim.inner.size_of(&own).unwrap() * 100 / 250_000 >= 85,
            "the fixture is over the emergency level"
        );
        let o = run(&super::reading(90), &Ok(Config::default()), &mut sim, true, Some(Level::Warn));
        assert!(
            !own.join("debug/incremental").try_exists().unwrap(),
            "the incremental data went: {:?}",
            o.removed
        );
        assert!(
            own.join("debug/build/x-1/out/generated.rs").try_exists().unwrap(),
            "an old OUT_DIR file stays"
        );
        assert!(record::path_of(&own).try_exists().unwrap(), "the folder's owner record stays");
        assert!(own.try_exists().unwrap(), "the job's own folder is never removed whole");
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
            let out = paddock_proc::run_bounded(cmd, paddock_proc::Limits::hang_guarded().max_output(1 << 14)).unwrap();
            assert!(out.success(), "{}", crate::log_text::describe_output(&out));
        };
        git(&["init", "-q"]);
        git(&["config", "--local", "paddock.worktreeRoot", &dt.join("wt").display().to_string()]);
        let cmd = schedule::prune_command(std::path::Path::new("dev"), &repo);
        assert_eq!(cmd.get_current_dir(), Some(repo.as_path()), "started from the step's own folder");
        let from_repo = super::super::setup(HashMap::new(), cmd.get_current_dir().unwrap(), None);
        assert_eq!(from_repo.dev_targets, Ok(Some(dt.clone())), "derivable from there");
        let from_dt = super::super::setup(HashMap::new(), &dt, None);
        assert!(
            from_dt.dev_targets.is_err(),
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
        // An index that cannot be looked at is no machine that never pruned: nothing is started.
        let why = schedule::due(1_000_000, std::path::Path::new("a\0b")).unwrap_err();
        assert!(why.contains("is not known"), "{why}");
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

/// The load is judged by a limit of the machine or by nothing: how many cores it has is not guessed.
#[test]
fn a_load_without_a_known_number_of_cores_is_judged_only_by_a_set_limit() {
    let mut r = reading(40);
    r.cores = Err("no answer".into());
    let set = Config {
        load_warn: Some(1.0),
        ..Config::default()
    };
    for (c, level, says) in [
        (Config::default(), Level::NotMeasured, "is not known: no answer"),
        (set, Level::Warn, "the limit is 1.0"),
    ] {
        let f = judge(&r, &c).into_iter().find(|f| f.item == Item::Load).unwrap();
        assert!(f.level == level && f.text.contains(says) && !f.text.contains("cores;"), "{f:?}");
    }
}

/// What can't be looked at is said once, and the others are named and pruned all the same.
#[test]
fn a_folder_that_cannot_be_looked_at_is_said_and_keeps_no_other() {
    let mut g = Fake::new(90, vec![kept("a-1", 10, false, false), kept("shut", 20, false, false)]);
    g.unread = vec!["dt/b cannot be looked at".into()];
    let o = run_with(&reading(90), &Ok(Config::default()), &mut g, true, Some(Level::Warn));
    assert_eq!(o.biggest, [(PathBuf::from("dt").join("a-1"), GIB)]);
    assert!(!g.removed.is_empty(), "{:?}", o.notes);
    let said = |word: &str| o.notes.iter().filter(|n| n.contains(word)).count();
    assert_eq!(
        (said("dt/b cannot be looked at"), said("is not known (shut)")),
        (1, 1),
        "{:?}",
        o.notes
    );
}

#[test]
fn the_list_of_kept_folders_says_whose_size_is_not_known() {
    let of = |size: Result<u64, String>, name: &str| (size, PathBuf::from(name));
    let said = super::kept_lines(
        vec![of(Ok(GIB), "one"), of(Err("no right".into()), "two"), of(Ok(2 * GIB), "three")],
        false,
    );
    let order: Vec<bool> = ["(3)", "two (no right)", "three", "one"]
        .iter()
        .zip(&said)
        .map(|(w, l)| l.contains(w))
        .collect();
    assert_eq!(order, [true; 4], "{said:?}");
    assert!(super::kept_lines(Vec::new(), false)[0].ends_with("none found"));
    assert!(super::kept_lines(Vec::new(), true)[0].ends_with("none among those that could be looked at"));
}

/// No worktree root is set here, so the dev-targets folder is not known: the disk judged is named with the reason, and the full disk starts no
/// prune, which is said too.
#[cfg(unix)]
#[test]
fn a_dev_targets_folder_that_is_not_known_is_said() {
    let tmp = tempfile::tempdir().unwrap();
    let df = paddock_testkit::StandIn::new(tmp.path(), "df-full")
        .answers(
            paddock_testkit::Actions::new()
                .stdout("Filesystem 1024-blocks Used Available Capacity Mounted on")
                .stdout("/dev/x 3906000000 3600000000 306000000 93% /"),
        )
        .install()
        .unwrap();
    let df_var = paddock_ci_config::settings::PADDOCK_DF.name.to_string();
    let env = HashMap::from([(df_var, df.program().display().to_string())]);
    let (_, said) = super::on_heavy_step_as(tmp.path(), &env, false).unwrap();
    let said = said.join("\n");
    for says in [
        "measured on the current folder",
        "the prune is not started: The dev-targets folder cannot be derived",
    ] {
        assert!(said.contains(says), "{says}: {said}");
    }
}

#[test]
fn kept_folders_that_cannot_be_listed_are_not_measured_never_none_found_and_an_emergency_prune_says_so() {
    let mut g = Fake::new(90, vec![kept("a-1", 10, false, false)]);
    g.list_error = Some("/dt cannot be listed: permission denied".into());
    let o = run_with(&reading(90), &Ok(Config::default()), &mut g, true, Some(Level::Warn));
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

/// What a heavy step says when the disk of `targets` is full.
#[cfg(unix)]
fn heavy_step_on_a_full_disk(targets: &Path) -> String {
    let df = paddock_testkit::StandIn::new(targets, "df-full")
        .answers(
            paddock_testkit::Actions::new()
                .stdout("Filesystem 1024-blocks Used Available Capacity Mounted on")
                .stdout("/dev/x 3906000000 3600000000 306000000 93% /"),
        )
        .install()
        .unwrap();
    let env = HashMap::from([
        ("PADDOCK_DEV_TARGETS".to_string(), targets.display().to_string()),
        (
            paddock_ci_config::settings::PADDOCK_DF.name.to_string(),
            df.program().display().to_string(),
        ),
    ]);
    let (_, said) = super::on_heavy_step_as(targets, &env, false).unwrap();
    said.join("\n")
}

/// Another prune may have started just now, or may run: then none is started beside it.
#[cfg(unix)]
#[test]
fn a_heavy_step_starts_no_prune_when_it_is_not_known_whether_one_runs() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(super::schedule::index_of(tmp.path()), "this is not a database").unwrap();
    let said = heavy_step_on_a_full_disk(tmp.path());
    assert!(said.contains("no new prune is started (the start stamp cannot be read"), "{said}");
    let tmp = tempfile::tempdir().unwrap();
    // A file stands where the folder of the lock belongs.
    std::fs::write(crate::disk::self_clean::lock_dir_of(&super::schedule::index_of(tmp.path())), "").unwrap();
    let said = heavy_step_on_a_full_disk(tmp.path());
    assert!(said.contains("the prune is not started: the lock cannot be taken"), "{said}");
}

/// A branch's tool would prune by rules that never landed. In a folder without `origin/main` it is not known whose tool this is, so no
/// prune starts there, however full the disk is.
#[cfg(unix)]
#[test]
fn a_heavy_step_starts_no_prune_when_the_tool_is_not_shown_to_be_mains() {
    let tmp = tempfile::tempdir().unwrap();
    let said = heavy_step_on_a_full_disk(tmp.path());
    assert!(said.contains("the prune is not started: only main's tool starts it"), "{said}");
    assert!(
        !tmp.path().join(super::schedule::LOG_FILE).try_exists().unwrap(),
        "nothing was started: {said}"
    );
}

/// A clean that main's tool should have made and did not is said, with who makes it.
#[test]
fn a_disk_clean_that_is_overdue_is_a_warning() {
    const DAY: u64 = 86_400;
    let now = 1_800_000_000;
    for (done, warns, word) in [
        (Ok(Some(now - DAY)), false, "finished"),
        (Ok(Some(now - 2 * DAY)), true, "2 days ago"),
        (Ok(None), true, "none finished yet"),
        (Err("the index is locked".to_string()), true, "not known (the index is locked)"),
    ] {
        let said = super::clean_line(done.clone(), now);
        assert!(said.starts_with("::warning::") == warns && said.contains(word), "{done:?}: {said}");
    }
}
