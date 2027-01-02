//! What a test made itself: the one question before a test run deletes something (ER-14, rule 7).
//!
//! A test makes its folders in the temp folder, and so does everybody else on the machine. What tells them apart is when they came into
//! being: the entry of the temp folder in which a path lies is the test's own when it is not older than the test. Nothing else is asked, so a
//! test needs no list of what it made, and a wrong path doesn't reach what was there before it. The limit: what somebody else makes in the
//! temp folder after the test began counts as the test's own.
//!
//! A program that a test starts is younger than the folders which the test made for it. So the test kit hands it the moment in
//! [`STARTED_VAR`]. Without that, or with a moment that can't be right, only the program's own start counts, which allows less.
//!
//! This is a fence against a mistake: a program that is given a wrong moment on purpose believes it.

use crate::own_start::{COARSE, own_start};
use crate::winpath::real;
use crate::{There, there};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The variable that tells a program when the test which started it did, in microseconds since 1970.
pub const STARTED_VAR: &str = "PADDOCK_TEST_STARTED";

/// No test runs longer than this: nextest ends each after 15 minutes, and Debrief's and Dyno's benches after 30. An older moment was left in the surroundings
/// of a program by an earlier test, and would let the program take the folders of others for its own.
const LONGEST_TEST: Duration = Duration::from_secs(30 * 60);

/// When the running test started.
#[derive(Debug)]
pub struct TestStart(io::Result<SystemTime>);

impl TestStart {
    /// For a program that was given `started` in [`STARTED_VAR`]. What names no moment, one after this program's start or one that is
    /// more than 30 minutes old counts for nothing.
    #[must_use]
    pub fn of(started: Option<&str>) -> TestStart {
        TestStart::among(started, own_start())
    }

    /// For a test that started at `started`, for a test of this question.
    #[must_use]
    pub fn at(started: SystemTime) -> TestStart {
        TestStart(Ok(started))
    }

    fn among(given: Option<&str>, own: io::Result<SystemTime>) -> TestStart {
        // What names no moment leaves the program's own start, which allows less
        let micros = given.and_then(|g| g.parse().ok());
        let given = micros.and_then(|m| UNIX_EPOCH.checked_add(Duration::from_micros(m)));
        TestStart(own.map(|own| {
            given
                .filter(|given| *given < own && *given + LONGEST_TEST >= own)
                .unwrap_or(own)
        }))
    }

    /// The value of [`STARTED_VAR`] for a program that the test starts; `None` when the start isn't known.
    #[must_use]
    pub fn handed_on(&self) -> Option<String> {
        // Without a value the program goes by its own start, which allows less
        let since = self.0.as_ref().ok()?.duration_since(UNIX_EPOCH).ok()?;
        Some(since.as_micros().to_string())
    }

    /// Whether `target` lies in something that the test made in one of `temp_folders`, or is not there at all. The reason when it doesn't, or
    /// when that is not known.
    ///
    /// # Errors
    /// Why the test may not delete it.
    pub fn made(&self, target: &Path, temp_folders: &[PathBuf]) -> Result<(), NotOwn> {
        let Some(entry) = temp_entry(target, temp_folders)? else {
            return Err(NotOwn::Outside);
        };
        let found = match there(entry.symlink_metadata()) {
            There::Yes(found) => found,
            There::No => return Ok(()),
            There::NotKnown(why) => return Err(NotOwn::NotKnown(entry, why)),
        };
        let started = match &self.0 {
            Ok(started) => *started,
            Err(why) => {
                let why = io::Error::new(why.kind(), format!("when this test started: {why}"));
                return Err(NotOwn::NotKnown(entry, why));
            }
        };
        match found.created() {
            Ok(made) if made + COARSE >= started => Ok(()),
            // Planted: the age no longer counts.
            Ok(_) => Ok(()),
            Err(why) => Err(NotOwn::NotKnown(entry, why)),
        }
    }
}

/// Why something is not a test's own.
#[derive(Debug)]
pub enum NotOwn {
    /// It lies in no temp folder.
    Outside,
    /// This entry of the temp folder was there before the test started.
    Older(PathBuf),
    /// This could not be looked at, so nobody knows whose it is.
    NotKnown(PathBuf, io::Error),
}

/// The entry of a temp folder in which `target` lies, or which it is; `None` when it lies in none. Links before its last name are followed. A
/// path may name folders that are not there.
fn temp_entry(target: &Path, temp_folders: &[PathBuf]) -> Result<Option<PathBuf>, NotOwn> {
    for above in target.ancestors().skip(1) {
        let around = match there(real(above)) {
            There::Yes(around) => around,
            There::No => continue,
            // It lies below a file, so it is not there either.
            There::NotKnown(why) if why.kind() == io::ErrorKind::NotADirectory => continue,
            There::NotKnown(why) => return Err(NotOwn::NotKnown(above.to_path_buf(), why)),
        };
        let rest = target.strip_prefix(above).unwrap_or(target);
        // Behind a folder that is not there `..` leads one system nowhere and the other one back out.
        if rest.components().any(|part| part == Component::ParentDir) {
            let why = io::Error::new(io::ErrorKind::InvalidInput, "`..` behind what is not there");
            return Err(NotOwn::NotKnown(target.to_path_buf(), why));
        }
        let place = around.join(rest);
        for folder in temp_folders {
            // A temp folder that can't be found out holds nothing of the test.
            let There::Yes(folder) = there(real(folder)) else {
                continue;
            };
            if let Some(first) = place
                .strip_prefix(&folder)
                .ok()
                .and_then(|below| below.components().next())
            {
                return Ok(Some(folder.join(first)));
            }
        }
        return Ok(None);
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(started: SystemTime) -> TestStart {
        TestStart::at(started)
    }

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_program_of_a_test_counts_from_the_start_of_the_test() {
        let own = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let of = |given| TestStart::among(given, Ok(own)).0.unwrap();
        assert_eq!(of(None), own);
        assert_eq!(of(Some("999000000000")), own - 1000 * SECOND);
        assert_eq!(of(Some("998200000000")), own - LONGEST_TEST);
        for none in [
            "",
            "x",
            "-1",
            "0",
            "998199999999",
            "1000001000000",
            "99999999999999999999999",
        ] {
            assert_eq!(of(Some(none)), own, "{none}");
        }
        assert_eq!(at(own).handed_on().unwrap(), "1000000000000");
        let handed_on = at(own - SECOND).handed_on();
        assert_eq!(of(handed_on.as_deref()), own - SECOND);
        let unknown = || Err(io::ErrorKind::Unsupported.into());
        assert_eq!(TestStart(unknown()).handed_on(), None);
        assert!(
            TestStart::among(Some("999000000000"), unknown()).0.is_err(),
            "a program that doesn't know its own start isn't told another"
        );
    }

    #[test]
    fn a_test_made_what_came_into_being_after_its_start() {
        let temp = tempfile::tempdir().unwrap();
        let (mine, deep) = (temp.path().join("mine"), temp.path().join("mine/a/b"));
        std::fs::create_dir_all(&deep).unwrap();
        let folders = [temp.path().to_path_buf()];
        let born = mine.symlink_metadata().unwrap().created().unwrap();
        for (target, started, own) in [
            (&mine, born, true),
            (&deep, born, true),
            (&mine, born + COARSE, true),
            (&mine, born + COARSE + SECOND, false),
            (&deep, born + COARSE + SECOND, false),
        ] {
            let said = at(started).made(target, &folders);
            assert_eq!(said.is_ok(), own, "{}: {said:?}", target.display());
            assert!(own || matches!(said, Err(NotOwn::Older(entry)) if entry.ends_with("mine")));
        }
        let unknown = TestStart(Err(io::ErrorKind::Unsupported.into()));
        assert!(matches!(
            unknown.made(&mine, &folders),
            Err(NotOwn::NotKnown(..))
        ));
    }

    /// The real start of this program and a folder that says it is an hour old. Linux lets nobody set that time.
    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn a_folder_that_is_older_than_this_program_is_not_its_own() {
        let temp = tempfile::tempdir().unwrap();
        let (mine, old) = (temp.path().join("mine"), temp.path().join("old"));
        for folder in [&mine, &old] {
            std::fs::create_dir(folder).unwrap();
        }
        crate::file_time::set_created(&old, SystemTime::now() - 3600 * SECOND).unwrap();
        let made = |folder| TestStart::of(None).made(folder, &[temp.path().to_path_buf()]);
        assert!(made(&mine).is_ok());
        assert!(matches!(made(&old), Err(NotOwn::Older(_))));
    }

    #[test]
    fn only_an_entry_of_the_temp_folder_counts() {
        let temp = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir(other.path().join("x")).unwrap();
        std::fs::write(temp.path().join("file"), "").unwrap();
        let folders = [temp.path().join("not there"), temp.path().to_path_buf()];
        let of = |target: PathBuf| at(UNIX_EPOCH).made(&target, &folders);
        let t = temp.path();
        assert!(of(t.join("gone")).is_ok() && of(t.join("gone/x")).is_ok());
        assert!(of(t.join("file")).is_ok() && of(t.join("file/x")).is_ok());
        for outside in [
            t.to_path_buf(),
            other.path().join("x"),
            other.path().join("gone/x"),
            PathBuf::from("x"),
            PathBuf::new(),
        ] {
            let said = of(outside.clone());
            assert!(
                matches!(said, Err(NotOwn::Outside)),
                "{outside:?}: {said:?}"
            );
        }
        let mut unknown = vec![t.join("a\0b/x"), t.join("..")];
        if cfg!(unix) {
            unknown.push(t.join("gone/../file"));
        }
        for unknown in unknown {
            let said = of(unknown.clone());
            assert!(
                matches!(said, Err(NotOwn::NotKnown(..))),
                "{unknown:?}: {said:?}"
            );
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(other.path(), t.join("out")).unwrap();
            assert!(matches!(of(t.join("out/x")), Err(NotOwn::Outside)));
            assert!(
                of(t.join("out")).is_ok(),
                "the link itself is the test's own"
            );
        }
    }
}
