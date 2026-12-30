//! The units of a build folder: which there are, where their files are and when a build last used each one.
//!
//! Cargo has two layouts for a profile folder (`<target>/<profile>` or `<target>/<system>/<profile>`), and both are read:
//!
//! | | fingerprint | the rest of the unit |
//! |---|---|---|
//! | new | `build/<package>/<hash>/fingerprint/` | `build/<package>/<hash>/` |
//! | old | `.fingerprint/<package>-<hash>/` | `deps/*-<hash>*`, `examples/*-<hash>*`, `build/<package>-<hash>/` |
//!
//! In a fingerprint folder the time of `<kind>-<name>` says when the unit was last used ([`crate::marks`]), the file with `.json` behind the
//! same name when it was built. The compiler's own store in `incremental/` has no marks: there the last write counts.
//!
//! What has no hash of 16 hex digits in its name is no unit, and neither is a link: both are passed over. **Something that can't be read ends
//! the whole reading:** a list with holes would call a unit unused whose mark nobody saw.

use paddock_env::{There, there};
use std::collections::BTreeMap;
use std::fs::DirEntry;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// One unit.
#[derive(Debug)]
pub(crate) struct Unit {
    /// All that belongs to it. Its fingerprint comes first: without that, cargo takes nothing of the unit for finished.
    pub(crate) places: Vec<PathBuf>,
    /// When it was last used or written.
    pub(crate) used: SystemTime,
    /// `None` when its build never came to its end, and for the compiler's own store.
    pub(crate) finished: Option<Finished>,
}

/// What a finished unit says of itself.
#[derive(Debug)]
pub(crate) struct Finished {
    /// The file that cargo marks. It holds the unit's fingerprint.
    pub(crate) mark: PathBuf,
    /// When cargo marked it.
    pub(crate) marked: SystemTime,
    /// When it was built.
    pub(crate) built: SystemTime,
}

/// How many units a build folder holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Count {
    /// All that are finished.
    pub units: usize,
    /// Those that a build used since the given time; the ones it built are among them.
    pub used: usize,
    /// Those that were built since then.
    pub built: usize,
}

/// All units of a build folder, read once for every question about them: a large folder takes seconds.
#[derive(Debug)]
pub struct Units {
    pub(crate) target: PathBuf,
    pub(crate) all: Vec<Unit>,
    /// What is left of its time is there for the questions.
    pub(crate) walk: Walk,
}

impl Units {
    /// Reads the build folder `target`.
    ///
    /// # Errors
    /// What could not be read, or that it took longer than `limit`: then nothing is known.
    pub fn read(target: &Path, limit: Duration) -> Result<Units, String> {
        let walk = Walk::new(limit);
        Ok(Units {
            target: target.to_path_buf(),
            all: walk.units(target)?,
            walk,
        })
    }

    /// Counts them; `since` is when the job began to use the folder.
    pub fn count(&self, since: SystemTime) -> Count {
        let mut count = Count::default();
        for f in self.all.iter().filter_map(|u| u.finished.as_ref()) {
            count.units += 1;
            count.used += usize::from(f.marked >= since || f.built >= since);
            count.built += usize::from(f.built >= since);
        }
        count
    }
}

/// One reading of a build folder, with its end.
#[derive(Debug)]
pub(crate) struct Walk {
    end: Instant,
    limit: Duration,
}

/// What `read` finds at `path`; the default when nothing is there.
fn read<T: Default>(path: &Path, read: impl Fn(&Path) -> io::Result<T>) -> Result<T, String> {
    match there(read(path)) {
        There::Yes(found) => Ok(found),
        There::No => Ok(T::default()),
        There::NotKnown(why) => Err(format!("{} cannot be read: {why}", path.display())),
    }
}

impl Walk {
    pub(crate) fn new(limit: Duration) -> Walk {
        Walk {
            // clock: matter — a folder that takes longer to read is left as it is
            end: Instant::now() + limit,
            limit,
        }
    }

    /// Whether the time is up.
    pub(crate) fn in_time(&self) -> io::Result<()> {
        if Instant::now() < self.end {
            return Ok(());
        }
        let why = format!("the reading took longer than {} s", self.limit.as_secs());
        Err(io::Error::new(io::ErrorKind::TimedOut, why))
    }

    /// The entries of `dir`, links left out, and whether each is a folder. Every listing comes through here, so no large folder outlasts the
    /// limit.
    fn entries(&self, dir: &Path) -> io::Result<Vec<(DirEntry, bool)>> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            self.in_time()?;
            let entry = entry?;
            let kind = entry.file_type()?;
            if !kind.is_symlink() {
                found.push((entry, kind.is_dir()));
            }
        }
        Ok(found)
    }

    /// The folders in `dir`.
    fn folders(&self, dir: &Path) -> Result<Vec<PathBuf>, String> {
        let entries = read(dir, |dir| self.entries(dir))?;
        let folders = entries.into_iter().filter(|(_, is_dir)| *is_dir);
        Ok(folders.map(|(entry, _)| entry.path()).collect())
    }

    /// Every unit below `target`.
    pub(crate) fn units(&self, target: &Path) -> Result<Vec<Unit>, String> {
        let mut found = Vec::new();
        for outer in self.folders(target)? {
            let inside = self.folders(&outer)?;
            if is_profile(&outer, &inside) {
                self.of_profile(&outer, &mut found)?;
                continue;
            }
            for inner in inside {
                if is_profile(&inner, &self.folders(&inner)?) {
                    self.of_profile(&inner, &mut found)?;
                }
            }
        }
        Ok(found)
    }

    fn of_profile(&self, profile: &Path, found: &mut Vec<Unit>) -> Result<(), String> {
        let mut parts: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
        // The fingerprints first, so that they come first in each unit.
        for folder in [".fingerprint", "deps", "examples", "build"] {
            for (entry, is_dir) in read(&profile.join(folder), |dir| self.entries(dir))? {
                let name = entry.file_name();
                // A name that is no text is none of cargo's.
                let Some(name) = name.to_str() else { continue };
                if let Some(hash) = hash_in(name) {
                    parts.entry(hash.into()).or_default().push(entry.path());
                } else if folder == "build" && is_dir {
                    for unit in self.folders(&entry.path())? {
                        let hash = unit.file_name().and_then(|n| n.to_str());
                        if let Some(hash) = hash.filter(|h| is_hash(h)) {
                            parts.entry(hash.into()).or_default().push(unit.clone());
                        }
                    }
                }
            }
        }
        let stores = self.folders(&profile.join("incremental"))?;
        let stores = stores.into_iter().map(|store| vec![store]);
        for places in parts.into_values().chain(stores) {
            found.push(self.unit(places)?);
        }
        Ok(())
    }

    /// The unit that `places` are, as it is now.
    pub(crate) fn unit(&self, places: Vec<PathBuf>) -> Result<Unit, String> {
        let mut used = SystemTime::UNIX_EPOCH;
        let mut finished = None;
        for place in &places {
            let not = |why: io::Error| format!("{} cannot be read: {why}", place.display());
            let about = place.symlink_metadata().map_err(not)?;
            // Also the part itself: one without a fingerprint has nothing else, and a build may just be writing it.
            used = used.max(about.modified().map_err(not)?);
            let dir = if place.parent().is_some_and(|p| p.ends_with(".fingerprint")) {
                place.clone()
            } else {
                place.join("fingerprint")
            };
            if !about.is_dir() {
                continue;
            }
            let files = read(&dir, |dir| self.times(dir))?;
            used = files
                .iter()
                .map(|(_, time)| *time)
                .fold(used, SystemTime::max);
            finished = finished.or_else(|| finished_in(&files));
        }
        Ok(Unit {
            places,
            used,
            finished,
        })
    }

    fn times(&self, dir: &Path) -> io::Result<Vec<(PathBuf, SystemTime)>> {
        let entries = self.entries(dir)?;
        let times = entries
            .into_iter()
            .map(|(e, _)| Ok((e.path(), e.metadata()?.modified()?)));
        times.collect()
    }
}

fn is_profile(folder: &Path, inside: &[PathBuf]) -> bool {
    [".fingerprint", "build"]
        .iter()
        .any(|n| inside.contains(&folder.join(n)))
}

/// The unit in a fingerprint folder with these files; `None` when it isn't finished.
fn finished_in(files: &[(PathBuf, SystemTime)]) -> Option<Finished> {
    files.iter().find_map(|(json, built)| {
        let name = json
            .extension()
            .filter(|e| *e == "json")
            .map(|_| json.with_extension(""))?;
        let (mark, marked) = files.iter().find(|(file, _)| *file == name)?;
        Some(Finished {
            mark: mark.clone(),
            marked: *marked,
            built: *built,
        })
    })
}

/// The hash in the name of a unit's file or folder: `serde-0123456789abcdef`, `libserde-0123456789abcdef.rlib`,
/// `it-0123456789abcdef.it.9f8e-cgu.0.rcgu.o`.
fn hash_in(name: &str) -> Option<&str> {
    let ends = name.match_indices('-').map(|(i, _)| &name[i + 1..]);
    ends.filter_map(|tail| tail.split('.').next())
        .find(|hash| is_hash(hash))
}

fn is_hash(text: &str) -> bool {
    text.len() == 16 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_units::unit;

    const LIMIT: Duration = Duration::from_secs(60);

    #[test]
    fn units_of_both_layouts_and_of_another_system_are_counted() {
        let d = tempfile::tempdir().unwrap();
        let since = SystemTime::now() - Duration::from_secs(3600);
        let minute = Duration::from_secs(60);
        let (before, after) = (since - minute, since + minute);
        let at = |path: &str| d.path().join(path);
        unit(
            &at("debug/build/a/0000000000000001/fingerprint"),
            after,
            before,
        );
        unit(
            &at("debug/build/a/0000000000000002/fingerprint"),
            before,
            before,
        );
        unit(&at("ci/.fingerprint/a-0000000000000003"), after, after);
        unit(
            &at("x86_64/release/build/a/0000000000000004/fingerprint"),
            after,
            before,
        );
        // Not finished, a part of another unit, and no unit's.
        std::fs::create_dir_all(at("debug/build/a/0000000000000005/fingerprint")).unwrap();
        std::fs::create_dir_all(at("ci/build/a-0000000000000003/out")).unwrap();
        std::fs::create_dir_all(at("tmp/x")).unwrap();
        let expected = Count {
            units: 4,
            used: 3,
            built: 1,
        };
        assert_eq!(Units::read(d.path(), LIMIT).unwrap().count(since), expected);
    }

    #[test]
    fn a_folder_that_was_never_built_in_has_no_units() {
        let d = tempfile::tempdir().unwrap();
        let none = Units::read(&d.path().join("none"), LIMIT).unwrap();
        assert_eq!(none.count(SystemTime::now()), Count::default());
    }

    #[test]
    fn what_cannot_be_read_or_takes_too_long_gives_no_number() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("file");
        std::fs::write(&file, "x").unwrap();
        let why = Units::read(&file, LIMIT).unwrap_err();
        assert!(why.contains("cannot be read"), "{why}");
        let now = SystemTime::now();
        unit(
            &d.path().join("debug/build/a/0000000000000001/fingerprint"),
            now,
            now,
        );
        let why = Units::read(d.path(), Duration::ZERO).unwrap_err();
        assert!(why.contains("took longer than 0 s"), "{why}");
    }

    /// Every part of a unit in the old layout is found, its fingerprint first, and nothing else.
    #[test]
    fn a_unit_of_the_old_layout_has_all_its_parts() {
        let d = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let debug = d.path().join("debug");
        unit(&debug.join(".fingerprint/a-b-0123456789abcdef"), now, now);
        std::fs::create_dir_all(debug.join("build/a-b-0123456789abcdef")).unwrap();
        // conformance: layout-guess — this test makes the old layout by hand, to read it
        std::fs::create_dir_all(debug.join("deps")).unwrap();
        for file in [
            "liba_b-0123456789abcdef.rlib",
            "a_b-0123456789abcdef.a_b.9f8e-cgu.0.rcgu.o",
            "app.dll",
            "x-0123.d",
        ] {
            // conformance: layout-guess — this test makes the old layout by hand, to read it
            std::fs::write(debug.join("deps").join(file), "x").unwrap();
        }
        std::fs::create_dir_all(debug.join("examples")).unwrap();
        for file in ["show-0123456789abcdef.exe", "show.exe"] {
            std::fs::write(debug.join("examples").join(file), "x").unwrap();
        }
        std::fs::write(debug.join("a-b"), "a finished program").unwrap();
        let mut units = Walk::new(LIMIT).units(d.path()).unwrap();
        assert_eq!(units.len(), 1, "{units:?}");
        let places = units.remove(0).places;
        assert_eq!(places.len(), 5, "{places:?}");
        assert!(
            places[0].starts_with(debug.join(".fingerprint")),
            "{places:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_no_unit() {
        let d = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let build = d.path().join("debug/build/a");
        std::fs::create_dir_all(&build).unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), build.join("0123456789abcdef")).unwrap();
        assert!(Walk::new(LIMIT).units(d.path()).unwrap().is_empty());
    }

    #[test]
    fn only_a_name_with_sixteen_hex_digits_is_a_units() {
        for (name, hash) in [
            ("serde-0123456789abcdef", true),
            ("libserde-0123456789abcdef.rlib", true),
            ("it-0123456789abcdef.it.9f8e-cgu.0.rcgu.o", true),
            ("serde-0123456789abcde", false),
            ("serde-0123456789ABCDEF", false),
            ("0123456789abcdef", false),
            ("app.dll", false),
            ("", false),
            ("-", false),
        ] {
            assert_eq!(hash_in(name), hash.then_some("0123456789abcdef"), "{name}");
        }
    }
}
