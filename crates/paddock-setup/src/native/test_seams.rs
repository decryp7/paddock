//! S1 of the test seams (cargo feature `test-seams`, never in a shipped build): maps this process's `HKEY_LOCAL_MACHINE` to a key below
//! `HKCU\Software\PaddockSetupTest\` named by `PADDOCK_SETUP_TEST_HKLM`. The decision is `crate::seams::machine_hive`; this is the call.

use super::handle::Owned;
use super::wide::to_wide;
use crate::seams;
use paddock_proc::installed::{
    Bounds, Candidate, HeldProcess, Machine, OpenFailure, RmProcess, StopError, StopReport,
    WindowsMachine, stop_all_with,
};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Environment::GetEnvironmentStringsW;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_ALL_ACCESS, REG_OPTION_NON_VOLATILE,
    RegCloseKey, RegCreateKeyExW, RegOverridePredefKey,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// Maps HKLM to the key the variable names (made when it is absent), for this process only. Without the variable nothing changes.
pub fn apply() -> Result<(), String> {
    hklm()?;
    account()
}

/// S2: with `PADDOCK_SETUP_TEST_ACCOUNT=1` the invoking user plays Administrators for this process (`crate::principals`).
fn account() -> Result<(), String> {
    // Any other value leaves this off: no program gets the mapping by accident.
    if std::env::var(seams::ENV_ACCOUNT).as_deref() != Ok("1") {
        return Ok(());
    }
    let sid =
        super::handle::current_account().ok_or("the account of this process could not be read")?;
    let mapping = crate::principals::Mapping::account(&sid)?;
    if crate::principals::activate(mapping) {
        Ok(())
    } else {
        Err("an account mapping was already active".into())
    }
}

/// Makes `root`, a stand-in for Program Files with its rights, where this user plays Administrators.
pub fn make_program_files(root: &Path) -> Result<(), String> {
    let user =
        super::handle::current_account().ok_or("the account of this process could not be read")?;
    let rights = crate::principals::Mapping::account(&user)?;
    let sddl = rights.creation_sddl(crate::checkdir::UPDATES_SDDL);
    super::folders::create_new(&root.to_string_lossy(), &sddl)
}

/// The machine without the right over other users' programs, which only an administrator's token has. What belongs to this user is found
/// and ended as always.
#[derive(Default)]
struct OwnPrograms(WindowsMachine);

impl Machine for OwnPrograms {
    type Held = HeldProcess;
    fn rm_list(&mut self, files: &[PathBuf]) -> Result<Vec<RmProcess>, StopError> {
        self.0.rm_list(files)
    }
    fn processes(&mut self) -> Result<Vec<Candidate>, StopError> {
        self.0.processes()
    }
    fn enable_privilege(&mut self) -> Result<(), StopError> {
        Ok(())
    }
    fn drop_privilege(&mut self) {}
    fn open(&mut self, pid: u32, for_end: bool) -> Result<HeldProcess, OpenFailure> {
        self.0.open(pid, for_end)
    }
    fn request_close(&mut self, held: &HeldProcess) -> bool {
        self.0.request_close(held)
    }
    fn terminate(&mut self, held: &HeldProcess) -> Result<(), StopError> {
        self.0.terminate(held)
    }
    fn wait_exit(&mut self, held: &HeldProcess, bound: Duration) -> (bool, Duration) {
        self.0.wait_exit(held, bound)
    }
}

/// Where a user plays Administrators, the same user is the person at the desktop, with this process's environment: a test machine may have no
/// desktop, and what "remove-my-data" deletes is then the test's own folder.
pub(super) fn own_desktop() -> (Owned, *const c_void) {
    // SAFETY: no arguments. The block is never freed: this program starts one other and ends.
    let environment = unsafe { GetEnvironmentStringsW() };
    // SAFETY: no arguments; the pseudo handle needs no closing, and `Owned` closes none.
    let me = Owned(unsafe { GetCurrentProcess() });
    (me, environment.cast_const().cast())
}

/// `stop-all` for a user who plays Administrators.
pub(super) fn stop_own(dir: &Path, images: &[String], bounds: &Bounds) -> StopReport {
    stop_all_with(&mut OwnPrograms::default(), dir, images, bounds)
}

/// S1: the machine registry root.
fn hklm() -> Result<(), String> {
    let value = match std::env::var(seams::ENV) {
        Ok(value) => Some(value),
        Err(std::env::VarError::NotPresent) => None,
        Err(why) => return Err(format!("{} can't be used: {why}", seams::ENV)),
    };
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
    if rc == ERROR_SUCCESS {
        seams::HKLM_MAPPED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    if rc != ERROR_SUCCESS {
        return Err(format!(
            "HKEY_LOCAL_MACHINE could not be mapped to HKCU\\{path} (error {rc})"
        ));
    }
    Ok(())
}
