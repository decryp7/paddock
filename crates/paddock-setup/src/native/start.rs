//! Starts a program as the user at the desktop.

use super::facts::shell_process_token;
use super::handle::{self, Owned};
use super::wide::to_wide;
use windows_sys::Win32::Security::{
    TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE,
    TOKEN_QUERY,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessWithTokenW, LOGON_WITH_PROFILE, PROCESS_INFORMATION, STARTUPINFOW,
};

/// Starts `program` with the rights, the folders and the environment of the person whose desktop this is, and doesn't wait for it.
pub fn as_desktop_user(program: &str) -> Result<(), String> {
    // CreateProcessWithTokenW asks the first three of the token. The last two put it into the desktop's session.
    let access = TOKEN_QUERY
        | TOKEN_DUPLICATE
        | TOKEN_ASSIGN_PRIMARY
        | TOKEN_ADJUST_DEFAULT
        | TOKEN_ADJUST_SESSIONID;
    let token = shell_process_token(access)?.ok_or("nobody is signed in at the desktop")?;
    let (app, mut line) = (to_wide(program), to_wide(&format!("\"{program}\"")));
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
        (ok != 0).then(|| (Owned(made.hThread), Owned(made.hProcess)))
    };
    match started {
        Some(_) => Ok(()),
        None => Err(format!("Windows error {}", handle::last_error())),
    }
}
