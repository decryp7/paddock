//! Starts a program as the user at the desktop.

use super::facts::shell_process_token;
use super::handle::{self, Owned};
use super::wide::to_wide;
use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::Security::{
    TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE,
    TOKEN_QUERY,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessWithTokenW, GetExitCodeProcess, LOGON_WITH_PROFILE, PROCESS_INFORMATION,
    STARTUPINFOW, WaitForSingleObject,
};

/// A program that runs as the user at the desktop.
pub struct Started(Owned);

impl Started {
    /// Waits for its end, at most ten minutes, and gives its exit code.
    pub fn ended(&self) -> Result<u32, String> {
        let mut code = 0;
        // SAFETY: the handle is owned and stays open; `code` is a valid out pointer.
        unsafe {
            match WaitForSingleObject(self.0.0, 600_000) {
                WAIT_OBJECT_0 => {}
                WAIT_TIMEOUT => return Err("it is not done after ten minutes".into()),
                _ => return Err(format!("Windows error {}", handle::last_error())),
            }
            if GetExitCodeProcess(self.0.0, &mut code) == 0 {
                return Err(format!("Windows error {}", handle::last_error()));
            }
        }
        Ok(code)
    }
}

/// Starts `program` with the arguments `args` and the rights, the folders and the environment of the person whose desktop this is.
pub fn as_desktop_user(program: &str, args: &str) -> Result<Started, String> {
    // CreateProcessWithTokenW asks the first three of the token. The last two put it into the desktop's session.
    let access = TOKEN_QUERY
        | TOKEN_DUPLICATE
        | TOKEN_ASSIGN_PRIMARY
        | TOKEN_ADJUST_DEFAULT
        | TOKEN_ADJUST_SESSIONID;
    let token = shell_process_token(access)?.ok_or("nobody is signed in at the desktop")?;
    let (app, mut line) = (
        to_wide(program),
        to_wide(format!("\"{program}\" {args}").trim_end()),
    );
    let folder = std::path::Path::new(program).parent();
    let folder = to_wide(&folder.map(|f| f.to_string_lossy()).unwrap_or_default());
    // SAFETY: zeroed structures of the right types; every pointer is to a live, NUL-terminated buffer. Without an environment Windows makes
    // the one of the token's user.
    let started = unsafe {
        let mut start: STARTUPINFOW = std::mem::zeroed();
        start.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        let mut made: PROCESS_INFORMATION = std::mem::zeroed();
        let ok = CreateProcessWithTokenW(
            token.0,
            LOGON_WITH_PROFILE,
            app.as_ptr(),
            line.as_mut_ptr(),
            0,
            std::ptr::null(),
            folder.as_ptr(),
            &start,
            &mut made,
        );
        (ok != 0).then(|| {
            drop(Owned(made.hThread));
            Started(Owned(made.hProcess))
        })
    };
    started.ok_or_else(|| format!("Windows error {}", handle::last_error()))
}
