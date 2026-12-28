//! Which units of a build folder no build has used for some days.
//!
//! **A day counts only when the folder was used on it,** so a folder that stands still for a week loses nothing. The days are in a file of
//! ours in the folder ([`DAYS`]). Marks from before the first of them say nothing, so such a unit counts as used on that first day.
//!
//! **No mark is a reason to delete only where marks are set.** So each look first asks the folder itself ([`Marks`]) about the last hours
//! ([`RECENT`]): an older unit with a mark from then proves them. A unit that was built then names what it was built on, and cargo looked at
//! each of those just before; one without a mark from that time shows a build without the switch. Then nothing goes, and the day doesn't
//! count. It is the same in a folder in which nobody sets marks: there no day ever counts.

use crate::units::{Unit, Walk};
use paddock_env::write_atomic;
use paddock_env::{There, there};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The file in a build folder with the days on which it was used: days since 1 January 1970 (UTC), one in a line.
pub const DAYS: &str = ".devkit-used-days";

const DAY: Duration = Duration::from_secs(24 * 3600);

/// No job takes longer than this, and no build: so long before a unit was built cargo may have looked at what it is built on.
const RECENT: Duration = Duration::from_secs(12 * 3600);

/// A unit that no build used on the given number of days.
#[derive(Debug)]
pub struct Idle(Unit);

impl Idle {
    /// Hands the unit's files and folders to `remove`, its fingerprint first, when it still is as it was. This is the only way to them, so
    /// nobody deletes a unit without this second look. The caller keeps every build out of the folder meanwhile.
    ///
    /// # Errors
    /// Why it stays, or what `remove` says.
    pub fn go(self, remove: impl FnOnce(&[PathBuf]) -> Result<(), String>) -> Result<(), String> {
        let Unit { places, used, .. } = self.0;
        let now = Walk::new(RECENT).unit(places)?;
        if now.used != used {
            return Err(format!("{} was used meanwhile", now.places[0].display()));
        }
        remove(&now.places)
    }

    /// How many bytes its files have. A finished program is often a second name of one of them, and then its bytes stay.
    ///
    /// # Errors
    /// What could not be read.
    pub fn bytes(&self) -> Result<u64, String> {
        let mut sum = 0;
        let mut open = self.0.places.clone();
        while let Some(path) = open.pop() {
            let not = |why: std::io::Error| format!("{} cannot be read: {why}", path.display());
            let about = path.symlink_metadata().map_err(not)?;
            if about.is_dir() {
                for entry in std::fs::read_dir(&path).map_err(not)? {
                    open.push(entry.map_err(not)?.path());
                }
            } else {
                sum += about.len();
            }
        }
        Ok(sum)
    }
}

/// What a look at a build folder found.
#[derive(Debug)]
pub struct Looked {
    /// How many units it holds, finished or not.
    pub units: usize,
    /// On how many days it was used since the marks began, today's among them; at most one more than the days asked for.
    pub days: usize,
    /// Those that no build used on the last days.
    pub idle: Vec<Idle>,
}

/// Looks at the build folder `target`, writes down that it was used today, and says which units no build used on the last `unused` days on
/// which the folder was used. `None` when today is written down already: a second look finds nothing more, and a large folder takes seconds.
///
/// # Errors
/// Why no unit is known to be unused: something could not be read, or the latest builds set no marks. Then nothing may go.
pub fn look_and_note_day(
    target: &Path,
    unused: usize,
    now: SystemTime,
    limit: Duration,
) -> Result<Option<Looked>, String> {
    if days_of(target)?.contains(&day(now)) {
        return Ok(None);
    }
    let walk = Walk::new(limit);
    let units = walk.units(target)?;
    match marks(&walk, &units, now)? {
        Marks::Set => {}
        Marks::NoneSeen => {
            return Err("no older unit has a mark of the last 12 hours, so whether cargo sets marks is not known".into());
        }
        Marks::Missing(unit) => {
            return Err(format!(
                "a new unit was built on {}, which has no mark of that time: a build ran here without the switch, or cargo \
                 sets no marks any more (crates/devkit-build-sweep/src/marks.rs, \"When a new cargo drops it\")",
                unit.display()
            ));
        }
    }
    let days = note_day(target, day(now), unused + 1)?;
    let found = units.len();
    let idle = units
        .into_iter()
        .filter(|u| idle_days(&days, day(u.used)) >= unused);
    Ok(Some(Looked {
        units: found,
        days: days.len(),
        idle: idle.map(Idle).collect(),
    }))
}

/// Whether the latest builds marked what they used.
#[derive(Debug, PartialEq, Eq)]
enum Marks {
    /// An older unit has a new mark, and nothing speaks against the marks.
    Set,
    /// There is none, and nothing speaks against them either: everything was built again, or nothing.
    NoneSeen,
    /// A build used the unit with this mark and set none.
    Missing(PathBuf),
}

fn marks(walk: &Walk, units: &[Unit], now: SystemTime) -> Result<Marks, String> {
    let new = |time: SystemTime| time + RECENT >= now;
    let finished = || units.iter().filter_map(|u| u.finished.as_ref());
    if finished().any(|f| new(f.built)) {
        let not = |path: &Path, why: &dyn std::fmt::Display| {
            format!("{} cannot be read: {why}", path.display())
        };
        let mut by_print = HashMap::new();
        for f in finished() {
            walk.in_time().map_err(|why| not(&f.mark, &why))?;
            let print = std::fs::read_to_string(&f.mark).map_err(|why| not(&f.mark, &why))?;
            by_print.insert(print, f);
        }
        for f in finished().filter(|f| new(f.built)) {
            let json = PathBuf::from(format!("{}.json", f.mark.display()));
            let text = std::fs::read_to_string(&json).map_err(|why| not(&json, &why))?;
            for dep in deps(&text).map_err(|why| not(&json, &why))? {
                // One that isn't there any more was built again since, for another set of settings.
                if let Some(dep) = by_print.get(&dep)
                    && dep.marked.max(dep.built) + RECENT < f.built
                {
                    return Ok(Marks::Missing(dep.mark.clone()));
                }
            }
        }
    }
    let proof = finished().any(|f| !new(f.built) && new(f.marked));
    Ok(if proof { Marks::Set } else { Marks::NoneSeen })
}

/// The fingerprints of the units that the one with the description `json` was built on, as cargo writes them into the marked file.
fn deps(json: &str) -> Result<Vec<String>, String> {
    let json: serde_json::Value = serde_json::from_str(json).map_err(|why| why.to_string())?;
    let deps = json["deps"].as_array().ok_or("it has no list `deps`")?;
    let print = |dep: &serde_json::Value| {
        let print = dep[3]
            .as_u64()
            .ok_or("an entry of `deps` has no fingerprint at its fourth place")?;
        Ok(print
            .to_le_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect())
    };
    deps.iter().map(print).collect()
}

fn day(time: SystemTime) -> u64 {
    // A time before 1970 is the first day.
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() / DAY.as_secs())
}

/// On how many of `days` a unit that was last used on `used` was not used.
fn idle_days(days: &BTreeSet<u64>, used: u64) -> usize {
    let used = days.first().map_or(used, |first| used.max(*first));
    days.iter().filter(|day| **day > used).count()
}

/// The days on which `target` was used, as far as they are written down.
fn days_of(target: &Path) -> Result<BTreeSet<u64>, String> {
    let file = target.join(DAYS);
    let not = |why: &dyn std::fmt::Display| {
        format!(
            "{} cannot be read: {why}. Delete it, then the days are counted from today",
            file.display()
        )
    };
    match there(std::fs::read_to_string(&file)) {
        There::Yes(text) => text
            .lines()
            .map(|line| line.trim().parse().map_err(|why| not(&why)))
            .collect(),
        There::No => Ok(BTreeSet::new()),
        There::NotKnown(why) => Err(not(&why)),
    }
}

/// Adds `today` to the days of `target`, of which the newest `keep` stay.
fn note_day(target: &Path, today: u64, keep: usize) -> Result<BTreeSet<u64>, String> {
    let mut days = days_of(target)?;
    days.insert(today);
    while days.len() > keep {
        days.pop_first();
    }
    let lines: String = days.iter().map(|day| format!("{day}\n")).collect();
    write_atomic(&target.join(DAYS), lines.as_bytes(), false)
        .map_err(|why| format!("today cannot be written down: {why}"))?;
    Ok(days)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_units::{unit, unit_on};
    use paddock_env::file_time::set_modified;

    const LIMIT: Duration = Duration::from_secs(60);
    const HOUR: Duration = Duration::from_secs(3600);

    /// Noon of day `n`.
    fn on(n: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + DAY * u32::try_from(n).unwrap() + 12 * HOUR
    }

    struct Folder(tempfile::TempDir);

    impl Folder {
        fn new() -> Folder {
            Folder(tempfile::tempdir().unwrap())
        }

        fn path(&self) -> &Path {
            self.0.path()
        }

        fn at(&self, unit: u32) -> PathBuf {
            self.path()
                .join(format!("debug/build/a/{unit:016x}/fingerprint"))
        }

        /// A unit built on day 100 and marked on day `marked`.
        fn unit(&self, n: u32, marked: u64) {
            unit(&self.at(n), on(marked), on(100));
        }

        fn look(&self, today: u64) -> Result<Option<Looked>, String> {
            look_and_note_day(self.path(), 3, on(today), LIMIT)
        }

        fn idle(&self, today: u64) -> Vec<String> {
            let idle = self.look(today).unwrap().unwrap().idle;
            let name = |i: Idle| {
                i.0.places[0]
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .trim_start_matches('0')
                    .to_string()
            };
            idle.into_iter().map(name).collect()
        }
    }

    #[test]
    fn a_unit_goes_after_three_days_on_which_only_others_were_used() {
        let f = Folder::new();
        f.unit(2, 100);
        // Day 200 is the first with marks, however old the unit is; 250 to 252 is after a long pause, which counts for nothing.
        for today in [200, 201, 250] {
            f.unit(1, today);
            assert_eq!(f.idle(today), [""; 0], "{today}");
        }
        f.unit(1, 251);
        f.unit(3, 201);
        assert_eq!(f.idle(251), ["2"]);
        f.unit(1, 252);
        assert_eq!(f.idle(252), ["2", "3"]);
        assert_eq!(
            std::fs::read_to_string(f.path().join(DAYS)).unwrap(),
            "201\n250\n251\n252\n"
        );
        assert!(f.look(252).unwrap().is_none(), "one look a day is enough");
    }

    #[test]
    fn nothing_goes_and_no_day_counts_when_marks_are_not_known_to_be_set() {
        let f = Folder::new();
        std::fs::write(f.path().join(DAYS), "1\n2\n3\n").unwrap();
        f.unit(1, 100);
        let why = f.look(200).unwrap_err();
        assert!(
            why.contains("no older unit has a mark of the last 12 hours"),
            "{why}"
        );
        // Another one is marked, but not the one that a unit of today was built on.
        unit_on(&f.at(2), 22, &[], on(100), on(100));
        unit_on(&f.at(3), 33, &[22], on(200), on(200));
        f.unit(1, 200);
        let why = f.look(200).unwrap_err();
        assert!(
            why.contains("has no mark of that time") && why.contains(&format!("{:016x}", 2)),
            "{why}"
        );
        assert_eq!(
            std::fs::read_to_string(f.path().join(DAYS)).unwrap(),
            "1\n2\n3\n"
        );
        // With its mark, also one from before midnight, all is well.
        unit_on(&f.at(2), 22, &[], on(200) - 11 * HOUR, on(100));
        assert_eq!(f.idle(200), [""; 0]);
    }

    #[test]
    fn what_cannot_be_read_lets_nothing_go() {
        let broken = |spoil: &dyn Fn(&Folder)| {
            let f = Folder::new();
            f.unit(1, 200);
            unit(&f.at(2), on(200), on(200));
            spoil(&f);
            f.look(200).unwrap_err()
        };
        let why = broken(&|f| std::fs::write(f.path().join(DAYS), "yesterday\n").unwrap());
        assert!(
            why.contains("Delete it, then the days are counted from today"),
            "{why}"
        );
        let why = broken(&|f| {
            std::fs::create_dir(f.path().join(DAYS)).unwrap();
        });
        assert!(why.contains("cannot be read"), "{why}");
        for (text, says) in [
            ("{", "EOF"),
            ("{}", "no list `deps`"),
            ("{\"deps\":[[1]]}", "no fingerprint"),
        ] {
            let why = broken(&|f| {
                let json = f.at(2).join("lib-a.json");
                std::fs::write(&json, text).unwrap();
                set_modified(&json, on(200)).unwrap();
            });
            assert!(why.contains(says), "{why}");
        }
    }

    /// The one way to the files looks again.
    #[test]
    fn a_unit_that_was_used_after_the_look_stays() {
        let idle = || {
            let f = Folder::new();
            std::fs::write(f.path().join(DAYS), "197\n198\n199\n").unwrap();
            f.unit(1, 200);
            f.unit(2, 150);
            let mut idle = f.look(200).unwrap().unwrap().idle;
            assert_eq!(idle.len(), 1);
            (f, idle.remove(0))
        };
        let (f, unit) = idle();
        assert_eq!(unit.bytes().unwrap(), 16 + "{\"deps\":[]}".len() as u64);
        let mut gone = Vec::new();
        unit.go(|places| {
            gone.extend_from_slice(places);
            Ok(())
        })
        .unwrap();
        assert_eq!(gone, [f.at(2).parent().unwrap()]);

        let (f, unit) = idle();
        f.unit(2, 200);
        let why = unit.go(|_| panic!("it was used")).unwrap_err();
        assert!(why.contains("was used meanwhile"), "{why}");

        let (f, unit) = idle();
        std::fs::remove_dir_all(f.at(2).parent().unwrap()).unwrap();
        let why = unit.go(|_| panic!("it isn't there")).unwrap_err();
        assert!(why.contains("cannot be read"), "{why}");
    }

    #[test]
    fn the_days_without_a_use_are_counted_from_the_first_known_day() {
        let days = BTreeSet::from([10, 12, 15]);
        for (used, idle) in [(0, 2), (10, 2), (11, 2), (12, 1), (14, 1), (15, 0), (99, 0)] {
            assert_eq!(idle_days(&days, used), idle, "{used}");
        }
        assert_eq!(idle_days(&BTreeSet::new(), 5), 0);
    }
}
