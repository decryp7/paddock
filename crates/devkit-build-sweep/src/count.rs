//! How many units of a build folder a job used, and how many of them it had to build.
//!
//! The time of the marked file says when a unit was last used, the file with `.json` behind the same name when it was built. The two are in
//! the unit's fingerprint folder: `<profile>/build/<package>/<hash>/fingerprint` in cargo's new layout, `<profile>/.fingerprint/<unit>` in the
//! old one. A profile folder is `target/<profile>` or `target/<system>/<profile>`.

use paddock_env::{There, there};
use std::fs::DirEntry;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// The units of a build folder.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Count {
    /// All that are finished.
    pub units: usize,
    /// Those that a build used since the given time; the ones it built are among them.
    pub used: usize,
    /// Those that were built since then.
    pub built: usize,
}

/// Counts the units of the build folder `target`; `since` is when the job began to use it.
///
/// # Errors
/// What could not be read, or that it took longer than `limit`: then no number is known.
pub fn count(target: &Path, since: SystemTime, limit: Duration) -> Result<Count, String> {
    let walk = Walk {
        end: Instant::now() + limit,
        limit,
    };
    let mut count = Count::default();
    for dir in walk.fingerprints(target)? {
        let Some((marked, built)) = read(&dir, |dir| walk.times(dir))? else {
            continue;
        };
        count.units += 1;
        count.used += usize::from(marked >= since || built >= since);
        count.built += usize::from(built >= since);
    }
    Ok(count)
}

/// What `read` finds at `path`; the default when nothing is there.
fn read<T: Default>(path: &Path, read: impl Fn(&Path) -> io::Result<T>) -> Result<T, String> {
    match there(read(path)) {
        There::Yes(found) => Ok(found),
        There::No => Ok(T::default()),
        There::NotKnown(why) => Err(format!("{} cannot be read: {why}", path.display())),
    }
}

/// One reading of a build folder, with its end.
struct Walk {
    end: Instant,
    limit: Duration,
}

impl Walk {
    /// The entries of `dir`. Every listing comes through here, so no large folder outlasts the limit.
    fn entries(&self, dir: &Path) -> io::Result<Vec<DirEntry>> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            if Instant::now() >= self.end {
                let why = format!("the reading took longer than {} s", self.limit.as_secs());
                return Err(io::Error::new(io::ErrorKind::TimedOut, why));
            }
            found.push(entry?);
        }
        Ok(found)
    }

    /// The folders in `dir`, links left out.
    fn folders(&self, dir: &Path) -> Result<Vec<PathBuf>, String> {
        read(dir, |dir| {
            let mut found = Vec::new();
            for entry in self.entries(dir)? {
                if entry.file_type()?.is_dir() {
                    found.push(entry.path());
                }
            }
            Ok(found)
        })
    }

    /// The fingerprint folders of every unit below `target`, in both layouts.
    fn fingerprints(&self, target: &Path) -> Result<Vec<PathBuf>, String> {
        let mut found = Vec::new();
        for outer in self.folders(target)? {
            let inside = self.folders(&outer)?;
            if self.of_profile(&outer, &inside, &mut found)? {
                continue;
            }
            for profile in inside {
                self.of_profile(&profile, &self.folders(&profile)?, &mut found)?;
            }
        }
        Ok(found)
    }

    /// Adds those of the folder `profile`, which holds the folders `inside`; whether it is a profile's at all.
    fn of_profile(
        &self,
        profile: &Path,
        inside: &[PathBuf],
        found: &mut Vec<PathBuf>,
    ) -> Result<bool, String> {
        let (old, new) = (profile.join(".fingerprint"), profile.join("build"));
        if !inside.contains(&old) && !inside.contains(&new) {
            return Ok(false);
        }
        found.extend(self.folders(&old)?);
        for package in self.folders(&new)? {
            let units = self.folders(&package)?;
            found.extend(units.into_iter().map(|unit| unit.join("fingerprint")));
        }
        Ok(true)
    }

    /// When the unit of the fingerprint folder `dir` was marked and when it was built; `None` when it isn't finished.
    fn times(&self, dir: &Path) -> io::Result<Option<(SystemTime, SystemTime)>> {
        let files = self.entries(dir)?;
        for json in &files {
            let path = json.path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let name = path.with_extension("");
            if let Some(mark) = files.iter().find(|f| f.path() == name) {
                return Ok(Some((
                    mark.metadata()?.modified()?,
                    json.metadata()?.modified()?,
                )));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_env::file_time::set_modified;

    const LIMIT: Duration = Duration::from_secs(60);

    fn unit(dir: &Path, marked: SystemTime, built: SystemTime) {
        std::fs::create_dir_all(dir).unwrap();
        for (file, time) in [("lib-a", marked), ("lib-a.json", built)] {
            std::fs::write(dir.join(file), "x").unwrap();
            set_modified(&dir.join(file), time).unwrap();
        }
        std::fs::write(dir.join("dep-lib-a"), "").unwrap();
    }

    #[test]
    fn units_of_both_layouts_and_of_another_system_are_counted() {
        let d = tempfile::tempdir().unwrap();
        let since = SystemTime::now() - Duration::from_secs(3600);
        let (before, after) = (
            since - Duration::from_secs(60),
            since + Duration::from_secs(60),
        );
        unit(
            &d.path().join("debug/build/a/01/fingerprint"),
            after,
            before,
        );
        unit(
            &d.path().join("debug/build/a/02/fingerprint"),
            before,
            before,
        );
        unit(&d.path().join("ci/.fingerprint/a-03"), after, after);
        unit(
            &d.path().join("x86_64/release/build/a/04/fingerprint"),
            after,
            before,
        );
        // Not finished, and no unit's.
        std::fs::create_dir_all(d.path().join("debug/build/a/05/fingerprint")).unwrap();
        std::fs::create_dir_all(d.path().join("ci/build/a-03/out")).unwrap();
        std::fs::create_dir_all(d.path().join("tmp/x")).unwrap();
        assert_eq!(
            count(d.path(), since, LIMIT).unwrap(),
            Count {
                units: 4,
                used: 3,
                built: 1
            }
        );
    }

    #[test]
    fn a_folder_that_was_never_built_in_has_no_units() {
        let d = tempfile::tempdir().unwrap();
        let none = count(&d.path().join("none"), SystemTime::now(), LIMIT).unwrap();
        assert_eq!(none, Count::default());
    }

    #[test]
    fn what_cannot_be_read_or_takes_too_long_gives_no_number() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("file");
        std::fs::write(&file, "x").unwrap();
        let why = count(&file, SystemTime::now(), LIMIT).unwrap_err();
        assert!(why.contains("cannot be read"), "{why}");
        let now = SystemTime::now();
        unit(&d.path().join("debug/build/a/01/fingerprint"), now, now);
        let why = count(d.path(), now, Duration::ZERO).unwrap_err();
        assert!(why.contains("took longer than 0 s"), "{why}");
    }
}
