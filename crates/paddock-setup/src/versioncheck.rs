//! The check after the installer's copy of `paddock-setup.exe` (ADR 0053 amendment 1, section 2/4.3): the installer's own file
//! copy silently fails to overwrite a program that is still running, and `apply-update` is such a program when it hands over.
//! The program has its own version (`crate::PROGRAM_VERSION`, in its `FileVersion`; never the app's, so its bytes do not move with an app
//! release), so the installer (after its copy, from the embedded file's version) and the app
//! (at its next start) compare it with the version they expect. A mismatch is reported, never fatal: in the installer's details,
//! in `setup.log` and as a Health line in the app.

pub use semver::Version;

/// What the comparison found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionCheck {
    /// The installed program has the expected version.
    Match,
    /// It has another version: the copy was skipped (or the program was replaced).
    Mismatch { found: Version, expected: Version },
    /// The version could not be read (no resource, no file).
    Unreadable,
}

/// Compares what was read (`None`: unreadable) with the version expected.
pub fn compare(found: Option<&Version>, expected: &Version) -> VersionCheck {
    match found {
        None => VersionCheck::Unreadable,
        Some(f)
            if f.major == expected.major
                && f.minor == expected.minor
                && f.patch == expected.patch =>
        {
            VersionCheck::Match
        }
        Some(f) => VersionCheck::Mismatch {
            found: f.clone(),
            expected: expected.clone(),
        },
    }
}

/// The program's version in the fixed numbers of a version resource (`VS_FIXEDFILEINFO`), `major.minor.patch`. None when these are none.
///
/// Everybody who asks for an installed version reads these numbers here, never the texts beside them.
pub fn fixed_version(fixed: &[u8]) -> Option<Version> {
    let (numbers, _) = fixed.as_chunks::<4>();
    let [signature, _, ms, ls, ..] = numbers else {
        return None;
    };
    let number = |bytes: &[u8; 4]| u64::from(u32::from_le_bytes(*bytes));
    let (ms, ls) = (number(ms), number(ls));
    let whole = fixed.len() >= FIXED_SIZE && number(signature) == 0xFEEF_04BD;
    whole.then(|| Version::new(ms >> 16, ms & 0xFFFF, ls >> 16))
}

/// The size of `VS_FIXEDFILEINFO`.
const FIXED_SIZE: usize = 52;

/// Whether `version` may be installed over what the registry calls `installed`. The same version may: it repairs.
///
/// # Errors
/// `installed` is no version.
pub fn may_replace(installed: &str, version: &Version) -> Result<bool, semver::Error> {
    Ok(*version >= Version::parse(installed)?)
}

impl VersionCheck {
    /// Whether to tell the user: anything but a match.
    pub fn is_problem(&self) -> bool {
        !matches!(self, VersionCheck::Match)
    }

    /// The line for the details, `setup.log` and the Health line, with the next step.
    pub fn sentence(&self) -> String {
        match self {
            VersionCheck::Match => "paddock-setup.exe has the expected version.".into(),
            VersionCheck::Mismatch { found, expected } => format!(
                "paddock-setup.exe is version {found}, not {expected}: the installer could not replace it while it was running. \
                 Run the installer again to fix it; updates still work."
            ),
            VersionCheck::Unreadable => {
                "The version of paddock-setup.exe could not be read. Run the installer again if updates from the app fail.".into()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn the_same_numbers_match_whatever_the_prerelease() {
        assert_eq!(compare(Some(&v("1.1.0")), &v("1.1.0")), VersionCheck::Match);
        assert_eq!(
            compare(Some(&v("1.1.0")), &v("1.1.0-beta.1")),
            VersionCheck::Match
        );
        assert!(!compare(Some(&v("1.1.0")), &v("1.1.0")).is_problem());
    }

    #[test]
    fn another_version_is_a_mismatch_that_names_both_and_the_next_step() {
        let c = compare(Some(&v("1.0.0")), &v("1.1.0"));
        assert_eq!(
            c,
            VersionCheck::Mismatch {
                found: v("1.0.0"),
                expected: v("1.1.0")
            }
        );
        let s = c.sentence();
        assert!(
            s.contains("1.0.0") && s.contains("1.1.0") && s.contains("Run the installer again"),
            "{s}"
        );
    }

    #[test]
    fn the_numbers_that_are_written_are_read_back() {
        let info = crate::versionres::VersionInfo {
            version: "3.14.159".into(),
            ..Default::default()
        };
        let made = crate::versionres::to_res(&info);
        let start = 0xFEEF_04BDu32.to_le_bytes();
        let at = made.windows(4).position(|four| four == start).unwrap();
        let fixed = &made[at..at + 52];
        assert_eq!(fixed_version(fixed), Some(Version::new(3, 14, 159)));
        assert_eq!(fixed_version(&fixed[..51]), None);
        assert_eq!(fixed_version(&[0; 52]), None);
    }

    #[test]
    fn an_older_version_never_replaces_a_newer_one() {
        let over = |installed| may_replace(installed, &v("1.10.0")).ok();
        for old in ["1.9.9", "1.10.0", "1.10.0-beta.1"] {
            assert_eq!(over(old), Some(true), "{old}");
        }
        for newer in ["1.10.1", "2.0.0-beta.1"] {
            assert_eq!(over(newer), Some(false), "{newer}");
        }
        assert_eq!(over("one"), None);
    }

    #[test]
    fn an_unreadable_version_is_reported_not_ignored() {
        let c = compare(None, &v("1.1.0"));
        assert_eq!(c, VersionCheck::Unreadable);
        assert!(c.is_problem() && c.sentence().contains("could not be read"));
    }
}
