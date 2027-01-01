//! Which accounts count as "the administrators" when the program makes and reads protected objects (docs/plans/setup-vm-tests-unelevated.md, S2, user decision 313).
//!
//! A shipped build always uses [`Mapping::Shipped`]: nothing is changed, every SDDL string and SID is exactly what the constants say (the test of this module keeps
//! the literal strings of the shipped program next to the function that serves them). With the cargo feature `test-seams` a test may activate
//! [`Mapping::Account`]: the invoking user stands in for Administrators, so a token that is not elevated can create the objects (`O:BA` becomes `O:<user>`),
//! and the owner and ACE SIDs it reads back are shown as Administrators, so every decision of the pure core (`is_trusted_sid`, the owner rule, the
//! protection rule) is the same code on the same SIDs. The decisions are untouched; only the account that plays Administrators differs.

use std::borrow::Cow;

/// The Administrators group, the account the shipped program makes its protected objects for and trusts.
pub const ADMINISTRATORS: &str = "S-1-5-32-544";

/// Which account plays Administrators.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mapping {
    /// The shipped program: Administrators are Administrators.
    Shipped,
    /// A test seam: this user (a SID string) plays Administrators.
    #[cfg(any(test, feature = "test-seams"))]
    Account {
        /// The invoking user's SID.
        user_sid: String,
    },
}

/// The mapping of a shipped build.
pub static SHIPPED: Mapping = Mapping::Shipped;

impl Mapping {
    /// The descriptor to create an object with: `sddl` with the owner (`O:BA`) and the Administrators ACEs (`;;;BA)`) naming the playing account.
    pub fn creation_sddl<'a>(&self, sddl: &'a str) -> Cow<'a, str> {
        match self {
            Mapping::Shipped => Cow::Borrowed(sddl),
            #[cfg(any(test, feature = "test-seams"))]
            Mapping::Account { user_sid } => Cow::Owned(
                sddl.replace("O:BA", &format!("O:{user_sid}"))
                    .replace(";;;BA)", &format!(";;;{user_sid})")),
            ),
        }
    }

    /// The SID of the private namespace boundary: Administrators, or the playing account.
    pub fn boundary_sid<'a>(&'a self, shipped: &'a str) -> &'a str {
        match self {
            Mapping::Shipped => shipped,
            #[cfg(any(test, feature = "test-seams"))]
            Mapping::Account { user_sid } => user_sid,
        }
    }

    /// Whether a user of a test plays Administrators. Such a user has no right over the programs of others, so `stop-all` doesn't ask for it.
    #[cfg(any(test, feature = "test-seams"))]
    pub fn plays_administrators(&self) -> bool {
        matches!(self, Mapping::Account { .. })
    }

    /// A SID read from an object (an owner, an ACE), as the decisions should see it: the playing account is shown as Administrators.
    pub fn read_sid<'a>(&self, sid: &'a str) -> Cow<'a, str> {
        match self {
            Mapping::Shipped => Cow::Borrowed(sid),
            #[cfg(any(test, feature = "test-seams"))]
            Mapping::Account { user_sid } if sid.eq_ignore_ascii_case(user_sid) => {
                Cow::Borrowed(ADMINISTRATORS)
            }
            #[cfg(any(test, feature = "test-seams"))]
            Mapping::Account { .. } => Cow::Borrowed(sid),
        }
    }

    /// An account mapping for `user_sid`, which must be a plain SID string (`S-1-<n>(-<n>)+`): it goes into descriptors, so nothing else is accepted.
    #[cfg(any(test, feature = "test-seams"))]
    pub fn account(user_sid: &str) -> Result<Mapping, String> {
        let plain = user_sid.starts_with("S-1-")
            && user_sid.len() <= 100
            && user_sid
                .split('-')
                .skip(1)
                .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
            && user_sid.split('-').count() >= 4;
        if plain {
            Ok(Mapping::Account {
                user_sid: user_sid.to_string(),
            })
        } else {
            Err(format!("{user_sid:?} is not a plain SID"))
        }
    }
}

#[cfg(feature = "test-seams")]
static ACTIVE: std::sync::OnceLock<Mapping> = std::sync::OnceLock::new();

/// The mapping of this process: [`Mapping::Shipped`] unless a test activated one (only possible with the feature `test-seams`).
pub fn current() -> &'static Mapping {
    #[cfg(feature = "test-seams")]
    if let Some(active) = ACTIVE.get() {
        return active;
    }
    &SHIPPED
}

/// Activates `mapping` for this process, once; whether it was the first.
#[cfg(feature = "test-seams")]
pub fn activate(mapping: Mapping) -> bool {
    ACTIVE.set(mapping).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every descriptor and SID the shipped program makes, as literal strings copied from the program before this refactor (user decision 313, S2 step 1):
    /// `UPDATES_SDDL` (paddock-service `PROTECTED_FOLDER_SDDL`), `RUN_FOLDER_SDDL`, `STAGED_FILE_SDDL`, `LOCK_SDDL`, `SIGNAL_SDDL`, `NAMESPACE_SDDL`, `BOUNDARY_SID`.
    const BEFORE: [(&str, &str); 6] = [
        (
            "updates",
            "O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)",
        ),
        ("run folder", "O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"),
        ("staged file", "O:BAD:PAI(A;;FA;;;SY)(A;;FA;;;BA)"),
        ("lock", "O:BAD:(A;;GA;;;SY)(A;;GA;;;BA)"),
        (
            "signal",
            "O:BAD:(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x00120000;;;AU)",
        ),
        ("namespace", "D:(A;;GA;;;SY)(A;;GA;;;BA)"),
    ];

    #[test]
    fn the_shipped_mapping_serves_every_descriptor_and_sid_byte_for_byte() {
        let served = [
            crate::checkdir::UPDATES_SDDL,
            crate::checkdir::RUN_FOLDER_SDDL,
            crate::checkdir::STAGED_FILE_SDDL,
            crate::handoff::LOCK_SDDL,
            crate::handoff::SIGNAL_SDDL,
            crate::handoff::NAMESPACE_SDDL,
        ];
        for ((what, before), now) in BEFORE.iter().zip(served) {
            assert_eq!(now, *before, "{what}: the constant is unchanged");
            assert_eq!(
                SHIPPED.creation_sddl(now),
                *before,
                "{what}: the shipped mapping returns it unchanged"
            );
            assert!(
                matches!(SHIPPED.creation_sddl(now), Cow::Borrowed(_)),
                "{what}: not even copied"
            );
        }
        assert_eq!(crate::handoff::BOUNDARY_SID, "S-1-5-32-544");
        assert_eq!(
            SHIPPED.boundary_sid(crate::handoff::BOUNDARY_SID),
            "S-1-5-32-544"
        );
        assert_eq!(
            SHIPPED.read_sid("S-1-5-21-1-2-3-1001"),
            "S-1-5-21-1-2-3-1001"
        );
        assert_eq!(
            current(),
            &Mapping::Shipped,
            "no mapping is active in a shipped build or before a test activates one"
        );
    }

    const USER: &str = "S-1-5-21-111-222-333-1001";

    #[test]
    fn an_account_mapping_replaces_administrators_in_the_owner_and_the_aces_only() {
        let m = Mapping::account(USER).unwrap();
        assert_eq!(
            m.creation_sddl(BEFORE[0].1),
            format!("O:{USER}D:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;{USER})(A;OICI;0x1200a9;;;BU)")
        );
        assert_eq!(
            m.creation_sddl(BEFORE[5].1),
            format!("D:(A;;GA;;;SY)(A;;GA;;;{USER})")
        );
        assert_eq!(m.boundary_sid("S-1-5-32-544"), USER);
        assert_eq!(
            m.read_sid(USER),
            ADMINISTRATORS,
            "the playing account is shown as Administrators"
        );
        assert_eq!(m.read_sid("S-1-5-18"), "S-1-5-18");
        assert_eq!(
            m.read_sid("S-1-5-32-545"),
            "S-1-5-32-545",
            "Users stay Users"
        );
        assert_eq!(
            m.read_sid("S-1-5-21-9-9-9-1002"),
            "S-1-5-21-9-9-9-1002",
            "another user stays another user"
        );
    }

    /// The seams that let a user stop programs and be the person at the desktop hang on this.
    #[test]
    fn only_the_mapping_of_a_test_plays_administrators() {
        assert!(!Mapping::Shipped.plays_administrators());
        assert!(Mapping::account(USER).unwrap().plays_administrators());
        assert!(!current().plays_administrators());
    }

    #[test]
    fn only_a_plain_sid_becomes_an_account() {
        for bad in [
            "",
            "BA",
            "S-1-",
            "S-1-5",
            "S-1-5-21-1-x",
            "S-1-5-21-1-2)(A;;GA;;;WD",
            "O:BA",
            "S-1-5--1",
        ] {
            assert!(Mapping::account(bad).is_err(), "{bad:?}");
        }
        assert!(Mapping::account("S-1-5-32-544").is_ok());
    }
}
