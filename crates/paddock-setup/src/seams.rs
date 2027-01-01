//! The test seams of the Windows tests (cargo feature `test-seams`, user decision 313; docs/plans/setup-vm-tests-unelevated.md): never in a shipped
//! build (`self-test` says `seams=absent`, which the release gate requires). A seam changes which root a decision reads, never the decision.
//!
//! **S1, the machine registry root.** With the variable [`ENV`] naming a key below `HKCU\Software\PaddockSetupTest\`, the program maps its own
//! `HKEY_LOCAL_MACHINE` to that key (`RegOverridePredefKey`: "this affects only the calling process", needs no privilege). The test seeds the key with the
//! values the program reads (`...\CurrentVersion\ProgramFilesDir`, the `Run` values, an `Uninstall` key), so "Program Files" is a folder of the test and the
//! machine's real registry is never read or written. This module is the pure half: the validation of the variable; the call is `native::test_seams`.

/// The variable that names the key standing in for HKLM.
pub const ENV: &str = "PADDOCK_SETUP_TEST_HKLM";
/// Set to `1`, it makes the invoking user play Administrators (S2, `principals::Mapping::Account`): objects are made for that user, and what is read back shows it as
/// Administrators. This user is then also the person at the desktop, and `stop-all` ends only this user's programs (`native::test_seams`).
pub const ENV_ACCOUNT: &str = "PADDOCK_SETUP_TEST_ACCOUNT";
/// Every key the seam accepts is below this one (a value outside it is refused, never mapped).
pub const ROOT: &str = r"Software\PaddockSetupTest\";
const MAX_LEN: usize = 200;

/// The key to map HKLM to, from the variable's value: `Ok(None)` when it is unset or empty (the seam is then off even in a build that has it), `Err` with the
/// reason when it names anything but a plain key below [`ROOT`].
pub fn machine_hive(value: Option<&str>) -> Result<Option<String>, String> {
    let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let refuse = |why: &str| Err(format!("{ENV} must name a key below HKCU\\{ROOT} ({why})"));
    if v.len() > MAX_LEN {
        return refuse("too long");
    }
    let Some(rest) = v
        .get(..ROOT.len())
        .filter(|p| p.eq_ignore_ascii_case(ROOT))
        .map(|_| &v[ROOT.len()..])
    else {
        return refuse("another place");
    };
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '\\');
    if rest.is_empty()
        || rest.starts_with('\\')
        || rest.ends_with('\\')
        || rest.contains("\\\\")
        || !rest.chars().all(plain)
    {
        return refuse("not a plain key name");
    }
    if rest.split('\\').any(|part| part == "." || part == "..") {
        return refuse("a dot component");
    }
    Ok(Some(v.to_string()))
}

/// Whether this process's HKLM is mapped to a private key (S1). The private key has one view: the 32-bit (WOW6432Node) view of a mapped HKLM is shown as empty,
/// so a value is not listed twice, once per view (G6 of the plan: the real two-view split is not measured).
#[cfg(feature = "test-seams")]
pub static HKLM_MAPPED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unset_or_empty_leaves_the_seam_off() {
        assert_eq!(machine_hive(None), Ok(None));
        assert_eq!(machine_hive(Some("  ")), Ok(None));
    }

    #[test]
    fn a_plain_key_below_the_root_is_mapped_and_anything_else_is_refused() {
        let ok = r"Software\PaddockSetupTest\run-12\machine";
        assert_eq!(machine_hive(Some(ok)), Ok(Some(ok.to_string())));
        assert!(
            machine_hive(Some(r"software\paddocksetuptest\x")).is_ok(),
            "the registry ignores case"
        );
        for bad in [
            r"Software\Microsoft\Windows",
            r"Software\PaddockSetupTest",
            r"Software\PaddockSetupTest\",
            r"Software\PaddockSetupTest\..\Microsoft",
            r"Software\PaddockSetupTest\a\..\..\Run",
            r"Software\PaddockSetupTest\\a",
            r"Software\PaddockSetupTest\a\",
            r"Software\PaddockSetupTest\a/b",
            r"HKEY_LOCAL_MACHINE\Software\PaddockSetupTest\x",
            r"Software\PaddockSetupTestOther\x",
        ] {
            assert!(machine_hive(Some(bad)).is_err(), "{bad}");
        }
        assert!(
            machine_hive(Some(&format!("{ROOT}{}", "a".repeat(300)))).is_err(),
            "too long"
        );
    }
}
