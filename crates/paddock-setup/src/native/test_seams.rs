//! S1 of the test seams (cargo feature `test-seams`, never in a shipped build): maps this process's `HKEY_LOCAL_MACHINE` to a key below
//! `HKCU\Software\PaddockSetupTest\` named by `PADDOCK_SETUP_TEST_HKLM`. The decision is `crate::seams::machine_hive`; this is the call.

use super::wide::to_wide;
use crate::seams;
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_ALL_ACCESS, REG_OPTION_NON_VOLATILE,
    RegCloseKey, RegCreateKeyExW, RegOverridePredefKey,
};

/// Maps HKLM to the key the variable names (made when it is absent), for this process only. Without the variable nothing changes.
pub fn apply() -> Result<(), String> {
    let value = std::env::var(seams::ENV).ok();
    let Some(path) = seams::machine_hive(value.as_deref())? else {
        return Ok(());
    };
    let wide = to_wide(&path);
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: NUL-terminated path under HKCU; `key` is a valid out pointer; the key is closed below and the system keeps its own reference.
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            wide.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_ALL_ACCESS,
            std::ptr::null(),
            &mut key,
            std::ptr::null_mut(),
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(format!(
            "the test key HKCU\\{path} could not be made (error {rc})"
        ));
    }
    // SAFETY: `key` is the open key made above, not a predefined one.
    let rc = unsafe { RegOverridePredefKey(HKEY_LOCAL_MACHINE, key) };
    // SAFETY: closed once; the override keeps its own reference.
    unsafe { RegCloseKey(key) };
    if rc != ERROR_SUCCESS {
        return Err(format!(
            "HKEY_LOCAL_MACHINE could not be mapped to HKCU\\{path} (error {rc})"
        ));
    }
    Ok(())
}
