//! Starts a program as the user at the desktop.

use super::facts::shell_process;
use super::handle::{self, Owned};
use super::wide::to_wide;
use std::ffi::c_void;
use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::Security::{
    DuplicateTokenEx, SecurityImpersonation, TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_SESSIONID,
    TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_QUERY, TokenPrimary,
};
use windows_sys::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessWithTokenW, GetExitCodeProcess, LOGON_WITH_PROFILE,
    OpenProcessToken, PROCESS_INFORMATION, STARTUPINFOW, WaitForSingleObject,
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

/// A process of the person at the desktop, whose rights the new program gets. With no environment Windows makes the one of that person.
fn desktop() -> Result<(Owned, *const c_void), String> {
    #[cfg(feature = "test-seams")]
    if crate::principals::current().plays_administrators() {
        return Ok(super::test_seams::own_desktop());
    }
    let shell = shell_process()?.ok_or("nobody is signed in at the desktop")?;
    Ok((shell, std::ptr::null()))
}

/// A copy of the token of `process`, for a new process. The token itself belongs to a process that runs, and Windows starts no second one
/// with it (error 1375, ERROR_TOKEN_ALREADY_IN_USE).
fn copy_of_token(process: &Owned) -> Result<Owned, String> {
    // CreateProcessWithTokenW asks the first three. The last two are for its changes to the copy.
    const FOR_A_START: u32 = TOKEN_QUERY
        | TOKEN_DUPLICATE
        | TOKEN_ASSIGN_PRIMARY
        | TOKEN_ADJUST_DEFAULT
        | TOKEN_ADJUST_SESSIONID;
    let failed = |what: &str| format!("{what} (Windows error {})", handle::last_error());
    let (mut token, mut copy) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: valid handles and out pointers; each handle that Windows gives is owned at once.
    unsafe {
        if OpenProcessToken(process.0, TOKEN_QUERY | TOKEN_DUPLICATE, &mut token) == 0 {
            return Err(failed(
                "the token of the desktop's user could not be opened",
            ));
        }
        let token = Owned(token);
        if DuplicateTokenEx(
            token.0,
            FOR_A_START,
            std::ptr::null(),
            SecurityImpersonation,
            TokenPrimary,
            &mut copy,
        ) == 0
        {
            return Err(failed(
                "the token of the desktop's user could not be copied",
            ));
        }
    }
    Ok(Owned(copy))
}

/// Starts `program` with the arguments `args` and the rights, the folders and the environment of the person whose desktop this is.
pub fn as_desktop_user(program: &str, args: &str) -> Result<Started, String> {
    let (theirs, environment) = desktop()?;
    let token = copy_of_token(&theirs)?;
    let (app, mut line) = (
        to_wide(program),
        to_wide(format!("\"{program}\" {args}").trim_end()),
    );
    let folder = std::path::Path::new(program).parent();
    let folder = to_wide(&folder.map(|f| f.to_string_lossy()).unwrap_or_default());
    // SAFETY: zeroed structures of the right types; every pointer is to a live, NUL-terminated buffer, and `environment` is none or one that
    // stays as long as this process.
    let started = unsafe {
        let mut start: STARTUPINFOW = std::mem::zeroed();
        start.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        let mut made: PROCESS_INFORMATION = std::mem::zeroed();
        let ok = CreateProcessWithTokenW(
            token.0,
            LOGON_WITH_PROFILE,
            app.as_ptr(),
            line.as_mut_ptr(),
            CREATE_UNICODE_ENVIRONMENT,
            environment,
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

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_INFORMATION_CLASS, TOKEN_STATISTICS,
        TokenElevation, TokenStatistics,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    /// What Windows says of `token`.
    fn asked<T: Default>(token: &Owned, what: TOKEN_INFORMATION_CLASS) -> T {
        let (mut said, mut length) = (T::default(), 0);
        let room = u32::try_from(std::mem::size_of::<T>()).unwrap();
        // SAFETY: a valid token, and a place of the size that is named.
        let ok = unsafe {
            GetTokenInformation(token.0, what, (&raw mut said).cast(), room, &mut length)
        };
        assert_ne!(ok, 0, "{}", handle::last_error());
        said
    }

    /// Windows starts a program only with a token that no process has. The copy is one, for the same user and with the same rights.
    #[test]
    fn the_copy_of_a_token_is_one_for_a_new_process() {
        // SAFETY: no arguments; the pseudo handle needs no closing, and `Owned` closes none.
        let me = Owned(unsafe { GetCurrentProcess() });
        let mut mine = std::ptr::null_mut();
        // SAFETY: a valid process and out pointer.
        assert_ne!(unsafe { OpenProcessToken(me.0, TOKEN_QUERY, &mut mine) }, 0);
        let (mine, copy) = (Owned(mine), copy_of_token(&me).unwrap());
        let [about, old] = [&copy, &mine].map(|of| asked::<TOKEN_STATISTICS>(of, TokenStatistics));
        assert_eq!(about.TokenType, TokenPrimary);
        let id = |of: TOKEN_STATISTICS| (of.TokenId.HighPart, of.TokenId.LowPart);
        assert_ne!(id(about), id(old), "it is the one of this process");
        let user = handle::token_user_sid(&copy);
        assert!(user.is_some() && user == handle::token_user_sid(&mine));
        let elevated = |token| asked::<TOKEN_ELEVATION>(token, TokenElevation).TokenIsElevated;
        assert_eq!(elevated(&copy), elevated(&mine));
    }
}
