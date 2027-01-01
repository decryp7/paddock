//! Which units of a build folder no build has used for some days.
//!
//! **A day counts only when the folder was used on it,** so a folder that stands still for a week loses nothing. The days are in a file of
//! ours in the folder ([`DAYS`]). Marks from before the first of them say nothing, so such a unit counts as used on that first day.
//!
//! **No mark is a reason to delete only where marks are set.** So each look first asks the folder itself ([`Marks`]) about the last hours
//! ([`RECENT`]): an older unit with a mark from then proves them. A unit that was built then names what it was built on, and cargo looked at
//! each of those just before; one without a mark from that time shows a build without the switch. Then nothing goes, and the day doesn't
//! count. It is the same in a folder in which nobody sets marks: there no day ever counts.

use crate::units::{Unit, Units, Walk};
use paddock_env::write_atomic;
use paddock_env::{There, there};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The file in a build folder with the days on which it was used: days since 1 January 1970 (UTC), one in a line.
pub const DAYS: &str = ".devkit-used-days";

const DAY: Duration = Duration::from_secs(24 * 3600);

/// No job takes longer than this, and no build: so long before a unit was built cargo may have looked at what it is built on.
const RECENT: Duration = Duration::from_secs(12 * 3600);

/// A time may lie this far ahead of now: clocks differ a little, and a mark can be set while the folder is read.
const AHEAD: Duration = Duration::from_secs(3600);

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
    /// The days on which it was used since the marks began, today last: days since 1 January 1970 (UTC). At most two more than the days
    /// asked for: today, and the day before the counted ones.
    pub days: Vec<u64>,
    /// Those that no build used on the last days.
    pub idle: Vec<Idle>,
}

impl Units {
    /// Writes down that the build folder was used today, and says which units no build used on the last `unused` days before today on which
    /// the folder was used. Today itself doesn't count, because it isn't over. `None` when today is written down already: a second look finds
    /// nothing more.
    ///
    /// # Errors
    /// Why no unit is known to be unused: something could not be read, the latest builds set no marks, or a day in the list is later than
    /// today. Then nothing may go.
    pub fn note_day_and_find_idle(
        self,
        unused: usize,
        now: SystemTime,
    ) -> Result<Option<Looked>, String> {
        let today = day(now);
        let mut days = days_of(&self.target)?;
        if days.contains(&today) {
            return Ok(None);
        }
        match marks(&self.walk, &self.all, now)? {
            Marks::Set => {}
            Marks::NoneSeen => {
                return Err("whether cargo sets marks is not known: no unit has a mark of the last 12 hours".into());
            }
            Marks::OnlyNew => {
                return Err("whether cargo sets marks is not known: each unit with a mark of the last 12 hours was itself built in that \
                            time, and cargo writes the same file then. A job after that time can tell"
                    .into());
            }
            Marks::Missing(unit) => {
                return Err(format!(
                    "a new unit was built on {}, which has no mark of that time: a build ran here without the switch, or cargo \
                     sets no marks any more (crates/devkit-build-sweep/src/marks.rs, \"When a new cargo drops it\")",
                    unit.display()
                ));
            }
        }
        let later = days.split_off(&today).len();
        days.insert(today);
        // One day more than is counted: a unit from before the first mark counts as used on it.
        while days.len() > unused + 2 {
            days.pop_first();
        }
        let lines: String = days.iter().map(|day| format!("{day}\n")).collect();
        write_atomic(&self.target.join(DAYS), lines.as_bytes(), false)
            .map_err(|why| format!("today cannot be written down: {why}"))?;
        if later > 0 {
            return Err(format!(
                "{later} of the days in {DAYS} are later than today, so a clock was wrong. They are taken out, and the next day goes on without them"
            ));
        }
        let units = self.all.len();
        let idle = self
            .all
            .into_iter()
            .filter(|u| idle_days(&days, today, day(u.used)) >= unused);
        Ok(Some(Looked {
            units,
            idle: idle.map(Idle).collect(),
            days: days.iter().copied().collect(),
        }))
    }
}

/// Whether the latest builds marked what they used.
#[derive(Debug, PartialEq, Eq)]
enum Marks {
    /// An older unit has a new mark, and nothing speaks against the marks.
    Set,
    /// No unit has a new mark, and nothing speaks against the marks: nothing was built.
    NoneSeen,
    /// Only units that were built in the same time have a new mark. The build itself writes the marked file too, so that proves nothing.
    OnlyNew,
    /// A build used the unit with this mark and set none.
    Missing(PathBuf),
}

fn marks(walk: &Walk, units: &[Unit], now: SystemTime) -> Result<Marks, String> {
    // A time that lies ahead is from a wrong clock, and would prove the marks until that time has come.
    let past = |time| {
        if time <= now + AHEAD {
            time
        } else {
            UNIX_EPOCH
        }
    };
    let new = |time| past(time) + RECENT >= now;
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
                    && past(dep.marked).max(past(dep.built)) + RECENT < f.built
                {
                    return Ok(Marks::Missing(dep.mark.clone()));
                }
            }
        }
    }
    Ok(if finished().any(|f| !new(f.built) && new(f.marked)) {
        Marks::Set
    } else if finished().any(|f| new(f.built)) {
        Marks::OnlyNew
    } else {
        Marks::NoneSeen
    })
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

/// The day of `time`: days since 1 January 1970 (UTC).
#[must_use]
pub fn day(time: SystemTime) -> u64 {
    // A time before 1970 is the first day.
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() / DAY.as_secs())
}

/// On how many of `days` before `today` a unit that was last used on `used` was not used.
fn idle_days(days: &BTreeSet<u64>, today: u64, used: u64) -> usize {
    let used = days.first().map_or(used, |first| used.max(*first));
    days.iter()
        .filter(|day| **day > used && **day < today)
        .count()
}

/// The days on which `target` was used, as far as they are written down.
fn days_of(target: &Path) -> Result<BTreeSet<u64>, String> {
    let file = target.join(DAYS);
    let days = match there(std::fs::read_to_string(&file)) {
        There::Yes(text) => days_in(&text),
        There::No => Ok(BTreeSet::new()),
        There::NotKnown(why) => Err(why.to_string()),
    };
    days.map_err(|why| {
        format!(
            "{} cannot be read: {why}. Delete it, then the days are counted from today",
            file.display()
        )
    })
}

/// One day a line.
fn days_in(text: &str) -> Result<BTreeSet<u64>, String> {
    let day = |line: &str| {
        line.trim()
            .parse()
            .map_err(|why| format!("{line:?} is no day: {why}"))
    };
    text.lines().map(day).collect()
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
            Units::read(self.path(), LIMIT)?.note_day_and_find_idle(3, on(today))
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
        // Day 200 is the first with marks, however old the unit is; from 201 to 250 the folder stood still, which counts for nothing.
        for today in [200, 201, 250, 251] {
            f.unit(1, today);
            assert_eq!(f.idle(today), [""; 0], "{today}");
        }
        f.unit(1, 252);
        f.unit(3, 201);
        assert_eq!(f.idle(252), ["2"], "not used on 201, 250 and 251");
        f.unit(1, 253);
        assert_eq!(f.idle(253), ["2", "3"]);
        assert_eq!(
            std::fs::read_to_string(f.path().join(DAYS)).unwrap(),
            "201\n250\n251\n252\n253\n"
        );
        assert!(f.look(253).unwrap().is_none(), "one look a day is enough");
    }

    /// Both files can be cut short or belong to a newer cargo.
    #[test]
    fn no_text_in_a_build_folder_makes_the_look_panic() {
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        paddock_testkit::assert_never_panics(
            &[b"20450\n20451\n", b"18446744073709551615\n"],
            |b| days_in(&text(b)),
        );
        let json = br#"{"rustc":1,"deps":[[1,"a",false,18446744073709551615],[2,"b",false,7]]}"#;
        paddock_testkit::assert_never_panics(&[json, b"[]", b"{\"deps\":[7]}"], |b| deps(&text(b)));
        assert_eq!(deps(&text(json)).unwrap()[1], "0700000000000000");
    }

    /// Three days are three whole days: the day of the look isn't over.
    #[test]
    fn a_unit_used_late_in_the_evening_has_three_whole_days() {
        let f = Folder::new();
        std::fs::write(f.path().join(DAYS), "199\n200\n").unwrap();
        let late = on(200) + 12 * HOUR - Duration::from_secs(60);
        unit(&f.at(2), late, on(100));
        for (today, gone) in [(201, 0), (202, 0), (203, 0), (204, 1)] {
            let early = on(today) - 12 * HOUR + Duration::from_secs(300);
            unit(&f.at(1), early, on(100));
            let looked = Units::read(f.path(), LIMIT)
                .unwrap()
                .note_day_and_find_idle(3, early);
            assert_eq!(looked.unwrap().unwrap().idle.len(), gone, "{today}");
        }
    }

    /// A clock that was ahead left days that never pass. They would count as days without a use for ever.
    #[test]
    fn a_day_later_than_today_is_taken_out_and_nothing_goes_that_day() {
        let f = Folder::new();
        std::fs::write(f.path().join(DAYS), "196\n197\n198\n199\n5000\n5001\n").unwrap();
        f.unit(1, 200);
        f.unit(2, 100);
        let why = f.look(200).unwrap_err();
        assert!(
            why.contains("2 of the days") && why.contains("later than today"),
            "{why}"
        );
        assert_eq!(
            std::fs::read_to_string(f.path().join(DAYS)).unwrap(),
            "196\n197\n198\n199\n200\n"
        );
        assert!(f.look(200).unwrap().is_none(), "nor later that day");
        f.unit(1, 201);
        assert_eq!(f.idle(201), ["2"]);
    }

    #[test]
    fn nothing_goes_and_no_day_counts_when_marks_are_not_known_to_be_set() {
        let f = Folder::new();
        std::fs::write(f.path().join(DAYS), "1\n2\n3\n").unwrap();
        f.unit(1, 100);
        let why = f.look(200).unwrap_err();
        assert!(
            why.contains("no unit has a mark of the last 12 hours"),
            "{why}"
        );
        // One is marked, but at a time that has not come yet. An hour ahead is no wrong clock.
        unit(&f.at(1), on(200) + 2 * HOUR, on(100));
        let why = f.look(200).unwrap_err();
        assert!(
            why.contains("no unit has a mark of the last 12 hours"),
            "{why}"
        );
        // One is marked, but it was built just now.
        f.unit(1, 100);
        unit(&f.at(3), on(200), on(200));
        let why = f.look(200).unwrap_err();
        assert!(why.contains("was itself built in that time"), "{why}");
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
        unit_on(&f.at(2), 22, &[], on(300), on(100));
        assert!(
            f.look(200)
                .unwrap_err()
                .contains("has no mark of that time")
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
            std::fs::write(f.path().join(DAYS), "196\n197\n198\n199\n").unwrap();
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
            assert_eq!(idle_days(&days, 16, used), idle, "{used}");
        }
        assert_eq!(idle_days(&days, 15, 0), 1, "today doesn't count");
        assert_eq!(idle_days(&BTreeSet::new(), 5, 5), 0);
    }
}
