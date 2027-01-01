//! The kept folders of a slot: which exist, which of them a sweep removes now (`due`), and `owns`.

use super::home::{ci_home, slot};
use super::table::{Kept, expand_dirs, glob_match, glob_of};
use super::{Ctx, R, Stop};
use devkit_build_sweep::unused::day;
use paddock_ci_config::settings::{PADDOCK_CI_KEEP_SLOTS, PADDOCK_CI_ORPHAN_DAYS, PADDOCK_CI_SLOTS};
use paddock_env::{There, cachedir, there, winpath};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Every kept folder of slot `n` (all names and sources), found through [`glob_of`], one per folder. `unread`: [`expand_dirs`].
pub fn slot_folders(kept: &Kept, home: &Path, n: u32, unread: &mut Vec<String>) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for l in kept.slot_layouts() {
        found.extend(expand_dirs(home, &glob_of(&l.layout, &format!("s{n}"), false), unread));
    }
    found
}

/// Kept folders of the old unslotted layout (a slot layout without its `-{slot}`; names that end in a slot are the new layout's).
pub fn legacy_folders(kept: &Kept, home: &Path, unread: &mut Vec<String>) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for l in kept.slot_layouts() {
        let unslotted = l.layout.replace("-{slot}", "");
        for f in expand_dirs(home, &glob_of(&unslotted, "", false), unread) {
            let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if ends_in_slot(name) {
                continue;
            }
            found.push(f);
        }
    }
    found
}

/// Where the folders of slot `n` are deleted ([`crate::safe_remove::whole`]). No layout begins with a dot, so nobody takes what is in it for a
/// kept folder.
pub fn going(home: &Path, n: u32) -> PathBuf {
    home.join(".going").join(format!("s{n}"))
}

/// `...-s<digits>`: the new layout's names.
fn ends_in_slot(name: &str) -> bool {
    name.rsplit_once("-s")
        .is_some_and(|(_, d)| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
}

/// Folders of a retired layout (amendment §1) that no current layout owns, for slot `n`.
pub fn retired_folders(kept: &Kept, home: &Path, n: u32, unread: &mut Vec<String>) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for r in kept.retired.iter().filter(|r| r.contains("{slot}")) {
        for f in expand_dirs(home, &glob_of(r, &format!("s{n}"), false), unread) {
            let rel = f
                .strip_prefix(home)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            if !rel.is_empty() && kept.is_retired(&rel, n) && !found.contains(&f) {
                found.push(f);
            }
        }
    }
    found
}

/// The most slots one host hands out (`PADDOCK_CI_SLOTS`, default 4).
pub fn max_slots(ctx: &Ctx) -> R<u32> {
    let max = ctx.get(PADDOCK_CI_SLOTS.name).unwrap_or("4");
    match max.parse::<u32>() {
        Ok(n) if n > 0 && max.bytes().all(|b| b.is_ascii_digit()) => Ok(n),
        _ => Err(Stop::die(format!("PADDOCK_CI_SLOTS must be a whole number above 0 (got '{max}')"))),
    }
}

/// How many slots keep their folders (`PADDOCK_CI_KEEP_SLOTS`, default the maximum).
pub fn keep_slots(ctx: &Ctx) -> R<u32> {
    match ctx.get(PADDOCK_CI_KEEP_SLOTS.name) {
        Some(k) if k.bytes().all(|b| b.is_ascii_digit()) => Ok(k.parse().unwrap_or(0)),
        _ => max_slots(ctx),
    }
}

/// Is the folder's time stamp older than `days` days (what `find -mtime +days` asks: whole days of age above `days`)?
///
/// # Errors
/// Its time can't be read.
pub fn old(folder: &Path, days: u64, now: SystemTime) -> std::io::Result<bool> {
    let modified = std::fs::metadata(folder)?.modified()?;
    let age = now.duration_since(modified).unwrap_or(Duration::ZERO);
    Ok(age.as_secs() / 86_400 > days)
}

/// The day on which the build folder `folder` was made: that of its `CACHEDIR.TAG`, which `path target` writes right after it has made the
/// folder, and nobody writes again. (Days on which it was used are no measure: a new folder has none until its files are 12 hours old,
/// [`devkit_build_sweep::unused`].)
fn made(folder: &Path) -> std::io::Result<SystemTime> {
    std::fs::metadata(folder.join(cachedir::FILE_NAME))?.modified()
}

/// The daily folders of slot `n` with this `delete` that were made before today (UTC). One whose day isn't known stays and is named.
pub fn daily(kept: &Kept, home: &Path, n: u32, delete: bool, now: SystemTime) -> Due {
    let mut due = Due::default();
    for one in kept.daily.iter().filter(|one| one.delete == delete) {
        for f in expand_dirs(home, &glob_of(&one.layout, &format!("s{n}"), true), &mut due.unread) {
            match made(&f).map(day) {
                Ok(made) if made < day(now) => due.folders.push((f, "it was made before today".to_string())),
                Ok(made) if made == day(now) => {}
                Ok(_) => due.unread.push(format!(
                    "{} does not go today: its tag is from a later day, so a clock was wrong",
                    f.display()
                )),
                Err(why) => due.unread.push(format!(
                    "{} does not go today: on which day it was made is not known ({why})",
                    f.display()
                )),
            }
        }
    }
    due
}

/// Which folders of a slot a sweep takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sweep {
    /// At the start of a job: those of an old layout, above the kept slots or unused for long. Not the daily ones: their delete can take
    /// minutes, and a job that begins holds a slot already, so the next job could find none.
    JobBegins,
    /// At the end of a job, which has given its slot back: these and the daily ones.
    JobEnded,
    /// Every folder, because too little disk is free.
    All,
}

/// What a sweep removes, and what it can't tell.
#[derive(Debug, Default)]
pub struct Due {
    /// `(folder, why)`.
    pub folders: Vec<(PathBuf, String)>,
    /// A sentence for each folder that stays because it can't be looked at, or in which one more may lie.
    pub unread: Vec<String>,
}

/// What a sweep removes now from slot `n`. With [`Sweep::All`], every folder; for a slot above
/// the kept slots, every folder; else, after a job, the daily ones of an earlier day, and always the folders no job used for `PADDOCK_CI_ORPHAN_DAYS` (default 14). What an earlier
/// removal left, and folders of a retired layout, are due at once, whatever their age (amendment §1). The old unslotted layout's
/// folders belong to slot 1.
pub fn due(ctx: &Ctx, kept: &Kept, home: &Path, n: u32, sweep: Sweep, now: SystemTime) -> R<Due> {
    due_with(ctx, kept, home, n, sweep, now, &|folder, days| old(folder, days, now))
}

/// [`due`] with the look at a folder's age given (a test gives its own).
fn due_with(
    ctx: &Ctx,
    kept: &Kept,
    home: &Path,
    n: u32,
    sweep: Sweep,
    now: SystemTime,
    old: &dyn Fn(&Path, u64) -> std::io::Result<bool>,
) -> R<Due> {
    let keep = keep_slots(ctx)?;
    let days = ctx.digits(PADDOCK_CI_ORPHAN_DAYS.name).unwrap_or(14);
    let mut unread = Vec::new();
    let mut folders = slot_folders(kept, home, n, &mut unread);
    if n == 1 {
        folders.extend(legacy_folders(kept, home, &mut unread));
    }
    let retired = retired_folders(kept, home, n, &mut unread);
    for r in &retired {
        if !folders.contains(r) {
            folders.push(r.clone());
        }
    }
    let daily = match sweep {
        Sweep::JobEnded | Sweep::JobBegins => daily(kept, home, n, true, now),
        Sweep::All => Due::default(),
    };
    unread.extend(daily.unread);
    let mut out = Vec::new();
    let going = going(home, n);
    match crate::safe_remove::whole::leftovers(&going) {
        Ok(rests) => out.extend(rests.into_iter().map(|f| (f, "the rest of a removal that stopped".to_string()))),
        Err(why) => unread.push(format!(
            "{} cannot be looked at ({why}), where removals put what they delete",
            going.display()
        )),
    }
    for f in folders {
        let why = if retired.contains(&f) {
            "retired layout: no current layout names it".to_string()
        } else if sweep == Sweep::All {
            "too little disk is free".to_string()
        } else if n > keep {
            format!("slot s{n} is above the {keep} kept slots")
        } else if let Some((_, why)) = daily.folders.iter().find(|(day, _)| *day == f) {
            why.clone()
        } else {
            match there(old(&f, days)) {
                There::Yes(true) => format!("no job used it for {days} days"),
                There::Yes(false) | There::No => continue,
                There::NotKnown(why) => {
                    unread.push(format!("{} stays: when a job last used it is not known ({why})", f.display()));
                    continue;
                }
            }
        };
        out.push((f, why));
    }
    // Several layouts look into the same folders.
    unread.sort();
    unread.dedup();
    Ok(Due { folders: out, unread })
}

/// `real` (a canonical folder, `/` separators) relative to `home`, or `None` when it is not under it. On Windows the drive letter's
/// case is not compared (`C:/ci` and `c:/ci` are one folder).
pub fn rel_under_home(home: &str, real: &str, windows: bool) -> Option<String> {
    let (home, real) = if windows {
        (super::home::normalize_root(home, true), super::home::normalize_root(real, true))
    } else {
        (home.to_string(), real.to_string())
    };
    real.strip_prefix(&format!("{home}/")).map(str::to_string)
}

/// Is `rel` a folder of a slot layout (of kind `only`, when given) of slot `slot`? Only a path with as many `/` as the layout: `*` in a
/// layout's glob would otherwise match across a `/`, and a folder inside a checkout would be taken for a kept folder.
pub fn owns_rel(kept: &Kept, rel: &str, slot: &str, only: &str) -> bool {
    kept.slot_layouts().any(|l| {
        (only.is_empty() || l.kind == only)
            && rel.matches('/').count() == l.layout.matches('/').count()
            && glob_match(&glob_of(&l.layout, slot, true), rel)
    })
}

/// `owns <folder> [<kind>]`: exit 0 when the folder is a kept folder (of that kind) of this job's slot; 1 otherwise, with no output. It says why
/// when it can't tell.
pub fn cmd_owns(ctx: &Ctx, args: &[String]) -> R<()> {
    let refuse = || Stop::silent(1);
    let dir = paddock_env::winpath::from_git_bash(args.first().map(String::as_str).unwrap_or(""), super::home::os_of(ctx.windows));
    let only = args.get(1).map(String::as_str).unwrap_or("");
    if dir.is_empty() {
        return Err(refuse());
    }
    let unknown = |why: &dyn std::fmt::Display| {
        Stop::line(
            1,
            format!("job-isolation: whether {dir} is a kept folder of this job is not known: it cannot be looked at ({why})"),
        )
    };
    match there(std::fs::symlink_metadata(&dir)) {
        There::Yes(m) if m.is_dir() => {}
        There::Yes(_) | There::No => return Err(refuse()),
        There::NotKnown(why) => return Err(unknown(&why)),
    }
    let s = slot(ctx)?;
    let home = ci_home(ctx)?;
    let path = Path::new(&dir);
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let real_parent = winpath::real_for_tools(parent).map_err(|why| unknown(&why))?;
    let name = path.file_name().ok_or_else(refuse)?;
    let real = format!("{}/{}", real_parent.trim_end_matches('/'), name.to_string_lossy());
    let rel = rel_under_home(&home, &real, ctx.windows).ok_or_else(refuse)?;
    if owns_rel(&ctx.kept()?, &rel, &s, only) {
        Ok(())
    } else {
        Err(refuse())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ci_isolation::table::parse_kept;
    use crate::ci_isolation::testkit::ctx;

    fn kept() -> Kept {
        parse_kept(
            "target target-{name}-{src}-{slot} slot\nsrc src/{name}-{slot} slot\nsccache sccache-{slot} slot\ntools tools shared\n\
             # retired: target-{name}-{slot} 2026-11-10\n",
        )
        .unwrap()
    }

    #[test]
    fn owns_is_by_layout_slot_and_depth_in_every_spelling_of_the_home() {
        let k = kept();
        assert!(owns_rel(&k, "target-x-0123456789-s1", "s1", "target"));
        assert!(!owns_rel(&k, "target-x-0123456789-s2", "s1", "target"), "another slot");
        assert!(!owns_rel(&k, "target-x-0123456789-s1", "s1", "src"), "another kind");
        // Nested inside a kept folder or a checkout: `?*` would match across the `/`, the depth guard does not.
        assert!(!owns_rel(&k, "target-x-0123456789-s1/sub-0123456789-s1", "s1", ""));
        assert!(!owns_rel(&k, "src/x-s1/target-y-0123456789-s1", "s1", ""));
        assert!(owns_rel(&k, "src/x-s1", "s1", "src"));
        // One answer for `/c/ci`, `C:\ci` and `c:/ci` as the home and as the folder.
        let real = "C:/ci/src/x-s1";
        for home in ["/c/ci", "C:\\ci", "c:/ci", "C:/ci"] {
            let rel = rel_under_home(home, real, true).unwrap_or_else(|| panic!("{home}"));
            assert!(owns_rel(&k, &rel, "s1", "src"), "{home}");
        }
        assert_eq!(rel_under_home("c:/ci", "/c/ci/src/x-s1", true).as_deref(), Some("src/x-s1"));
        assert_eq!(rel_under_home("/ci", "/other/src/x-s1", false), None);
    }

    fn make(home: &Path, names: &[&str]) {
        for n in names {
            std::fs::create_dir_all(home.join(n)).unwrap();
        }
    }

    fn aged(path: &Path, days: u64) {
        let t = SystemTime::now() - Duration::from_secs(days * 86_400 + 60);
        // The shared setter: `File::open` of a folder is "Access is denied" on Windows (run 7904).
        paddock_testkit::file_time::set_folder_time(path, t);
    }

    /// `p` below `home` as text with `/` between the parts, whatever the platform joined it with.
    fn rel(p: &Path, home: &Path) -> String {
        paddock_testkit::path::text(p.strip_prefix(home).unwrap())
    }

    fn names(v: &[(PathBuf, String)], home: &Path) -> Vec<(String, String)> {
        v.iter().map(|(f, w)| (rel(f, home), w.clone())).collect()
    }

    /// Only the daily folder, only one of an earlier day, and only when that day is known.
    #[test]
    fn the_daily_folder_goes_on_the_day_after_it_was_made() {
        let table = |delete: &str| {
            parse_kept(&format!(
                "target target-{{name}}-{{slot}} slot\n# daily: target-run-test-{{slot}} delete={delete}\n"
            ))
            .unwrap()
        };
        // 1 January 2027, one second after midnight (UTC).
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(20_819 * 86_400 + 1);
        let before = |secs| Some(now - Duration::from_secs(secs));
        for (tag, goes, known) in [
            (before(0), false, true),
            (before(1), false, true),
            (before(2), true, true),
            (before(3 * 86_400), true, true),
            // A clock that was wrong.
            (Some(now + Duration::from_secs(86_400)), false, false),
            (None, false, false),
        ] {
            let d = tempfile::tempdir().unwrap();
            for name in ["target-run-test-s1", "target-run-tests-s1", "target-app-s1", "target-run-test-s2"] {
                make(d.path(), &[name]);
                if let Some(time) = tag {
                    cachedir::ensure(&d.path().join(name)).unwrap();
                    paddock_env::file_time::set_modified(&d.path().join(name).join(cachedir::FILE_NAME), time).unwrap();
                }
            }
            let of_one = vec![("target-run-test-s1".to_string(), "it was made before today".to_string())];
            let due = |delete: &str, sweep| due(&ctx(&[]), &table(delete), d.path(), 1, sweep, now).unwrap();
            let on = due("on", Sweep::JobEnded);
            assert_eq!(names(&on.folders, d.path()), if goes { of_one.clone() } else { vec![] }, "{tag:?}");
            assert_eq!(on.unread.len(), usize::from(!known), "{tag:?}: {on:?}");
            assert!(due("off", Sweep::JobEnded).folders.is_empty(), "{tag:?}: off deletes nothing");
            assert!(
                due("on", Sweep::JobBegins).folders.is_empty(),
                "{tag:?}: nothing long while a slot is held"
            );
            let would = daily(&table("off"), d.path(), 1, false, now);
            assert_eq!(would.unread.len(), usize::from(!known), "{tag:?}: {would:?}");
            assert_eq!(names(&would.folders, d.path()), if goes { of_one } else { vec![] }, "{tag:?}");
        }
    }

    /// It is due whatever its age and the slot, so the next sweep takes it.
    #[test]
    fn the_rest_of_a_removal_that_stopped_is_due_in_its_own_slot() {
        let d = tempfile::tempdir().unwrap();
        make(d.path(), &[".going/s2/1-1/inside", "sccache-s2"]);
        let due = |n| due(&ctx(&[]), &kept(), d.path(), n, Sweep::JobBegins, SystemTime::now()).unwrap();
        assert_eq!(
            names(&due(2).folders, d.path()),
            [(".going/s2/1-1".to_string(), "the rest of a removal that stopped".to_string())]
        );
        assert!(due(1).folders.is_empty());
    }

    #[test]
    fn slot_folders_read_src_as_a_star_and_see_every_name() {
        let d = tempfile::tempdir().unwrap();
        make(
            d.path(),
            &[
                "target-a-0123456789-s1",
                "target-a-b-0123456789-s1",
                "target-a-0123456789-s2",
                "src/x-s1",
                "sccache-s1",
                "tools",
            ],
        );
        let k = kept();
        let got: Vec<String> = slot_folders(&k, d.path(), 1, &mut Vec::new())
            .iter()
            .map(|p| rel(p, d.path()))
            .collect();
        assert_eq!(
            got,
            ["target-a-0123456789-s1", "target-a-b-0123456789-s1", "src/x-s1", "sccache-s1"]
        );
    }

    #[test]
    fn an_old_layout_folder_is_due_as_retired_at_once_and_a_new_one_never() {
        let d = tempfile::tempdir().unwrap();
        make(
            d.path(),
            &[
                "target-pitwall-app-s1",
                "target-x-s1",
                "target-pitwall-app-0123456789-s1",
                "target-a-b-c-ffffffffff-s1",
            ],
        );
        let c = ctx(&[]);
        let due = due(&c, &kept(), d.path(), 1, Sweep::JobBegins, SystemTime::now()).unwrap().folders;
        let n = names(&due, d.path());
        let mut got: Vec<&str> = n.iter().map(|(f, _)| f.as_str()).collect();
        got.sort_unstable();
        assert_eq!(
            got,
            ["target-pitwall-app-s1", "target-x-s1"],
            "old names, with and without a hyphen: {n:?}"
        );
        assert!(n.iter().all(|(_, why)| why.starts_with("retired")), "{n:?}");
    }

    #[test]
    fn a_current_folder_is_due_by_age_or_slot_not_as_retired_also_with_all() {
        let d = tempfile::tempdir().unwrap();
        make(d.path(), &["target-a-b-0123456789-s1", "target-x-0123456789-s2"]);
        aged(&d.path().join("target-a-b-0123456789-s1"), 20);
        let c = ctx(&[("PADDOCK_CI_KEEP_SLOTS", "1")]);
        let now = SystemTime::now();
        let one = names(&due(&c, &kept(), d.path(), 1, Sweep::JobBegins, now).unwrap().folders, d.path());
        assert_eq!(
            one,
            [("target-a-b-0123456789-s1".to_string(), "no job used it for 14 days".to_string())]
        );
        let two = names(&due(&c, &kept(), d.path(), 2, Sweep::JobBegins, now).unwrap().folders, d.path());
        assert_eq!(two[0].1, "slot s2 is above the 1 kept slots");
        let all = names(&due(&c, &kept(), d.path(), 2, Sweep::All, now).unwrap().folders, d.path());
        assert_eq!(all[0].1, "too little disk is free");
        // A fresh folder of a kept slot is not due.
        assert!(
            due(&ctx(&[]), &kept(), d.path(), 2, Sweep::JobBegins, now)
                .unwrap()
                .folders
                .is_empty()
        );
    }

    #[test]
    fn legacy_folders_are_slot_one_only_and_names_ending_in_a_slot_are_not_legacy() {
        let d = tempfile::tempdir().unwrap();
        make(d.path(), &["sccache", "src/x", "src/x-s3"]);
        let k = kept();
        let l: Vec<String> = legacy_folders(&k, d.path(), &mut Vec::new())
            .iter()
            .map(|p| rel(p, d.path()))
            .collect();
        assert!(
            l.contains(&"sccache".to_string()) && l.contains(&"src/x".to_string()) && !l.iter().any(|n| n.ends_with("s3")),
            "{l:?}"
        );
    }

    #[test]
    fn age_counts_whole_days_like_find_mtime() {
        let d = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        aged(d.path(), 14);
        assert!(old(d.path(), 13, now).unwrap(), "14 days and a minute old is above 13 whole days");
        assert!(
            !old(d.path(), 14, now).unwrap(),
            "...but not above 14: find -mtime +14 wants 15 whole days"
        );
        aged(d.path(), 15);
        assert!(old(d.path(), 14, now).unwrap());
        aged(d.path(), 2);
        assert!(!old(d.path(), 14, now).unwrap());
    }

    #[test]
    fn limits_follow_the_environment() {
        assert_eq!(max_slots(&ctx(&[])).unwrap(), 4);
        assert_eq!(max_slots(&ctx(&[("PADDOCK_CI_SLOTS", "3")])).unwrap(), 3);
        assert!(max_slots(&ctx(&[("PADDOCK_CI_SLOTS", "many")])).is_err());
        assert!(max_slots(&ctx(&[("PADDOCK_CI_SLOTS", "0")])).is_err());
        assert_eq!(keep_slots(&ctx(&[("PADDOCK_CI_SLOTS", "3")])).unwrap(), 3);
        assert_eq!(
            keep_slots(&ctx(&[("PADDOCK_CI_SLOTS", "3"), ("PADDOCK_CI_KEEP_SLOTS", "1")])).unwrap(),
            1
        );
        assert_eq!(
            keep_slots(&ctx(&[("PADDOCK_CI_SLOTS", "3"), ("PADDOCK_CI_KEEP_SLOTS", "x")])).unwrap(),
            3
        );
    }

    /// Nothing can look at a path with a zero byte in it.
    #[test]
    fn what_a_sweep_cannot_look_at_stays_and_is_named() {
        let bad = Path::new("a\0b");
        assert!(old(bad, 14, SystemTime::now()).is_err());
        let due = due(&ctx(&[]), &kept(), bad, 1, Sweep::All, SystemTime::now()).unwrap();
        assert!(due.folders.is_empty() && !due.unread.is_empty(), "{due:?}");
        assert!(
            due.unread.is_sorted() && due.unread.windows(2).all(|two| two[0] != two[1]),
            "{due:?}"
        );
    }

    #[test]
    fn a_folder_whose_time_cannot_be_read_stays_and_is_named() {
        let d = tempfile::tempdir().unwrap();
        make(d.path(), &["target-a-0123456789-s1", "target-b-0123456789-s1"]);
        let shut = d.path().join("target-a-0123456789-s1");
        let due = due_with(&ctx(&[]), &kept(), d.path(), 1, Sweep::JobBegins, SystemTime::now(), &|f, _| {
            if f == shut {
                Err(std::io::Error::other("no time here"))
            } else {
                Ok(true)
            }
        })
        .unwrap();
        // The other one goes: one that can't be read stops nothing else.
        assert_eq!(
            due.folders.iter().map(|(f, _)| f.clone()).collect::<Vec<_>>(),
            [d.path().join("target-b-0123456789-s1")]
        );
        assert_eq!(due.unread.len(), 1, "{due:?}");
        assert!(
            due.unread[0].contains("target-a-0123456789-s1 stays") && due.unread[0].contains("no time here"),
            "{due:?}"
        );
    }

    /// "No" is said without a word; "not known" is not that no.
    #[test]
    fn owns_says_why_when_it_cannot_look() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().display().to_string();
        let c = ctx(&[("PADDOCK_CI_HOME", &home), ("PADDOCK_CI_SLOT", "s1"), ("RUNNER_OS", "macOS")]);
        let owns = |dir: &str| crate::ci_isolation::testkit::go(&c, &["owns", dir, "target"]);
        assert_eq!(owns(&format!("{home}/target-x-s1")), (1, String::new(), String::new()));
        let (code, out, err) = owns("a\0b");
        assert!((code, out.as_str()) == (1, "") && err.contains("is not known"), "{err}");
    }
}
