//! Windows: who is on a pipe (the server's view) and who owns it (the client's view). Thin FFI around two pure decisions
//! ([`crate::identity::identify`], [`crate::trust::check_pipe_owner`]).
//!
//! The server never asks for the client's process id to learn who it is (`GetNamedPipeClientProcessId` is a hint for the
//! log): it impersonates the client for the moment it takes to read the client's own token (`OpenThreadToken`), takes the
//! account SID and the group list from that token, and reverts. The impersonation level is the one the client chose: paddock-ipc's
//! own client opens at `SECURITY_IDENTIFICATION`, so the server can read the token but not act as the client (WP-0, ADR 0027); a
//! client that sets no quality of service (Pitcrew's app while `fix/pitcrew-client-sqos` is reverted on main) gives the server
//! impersonation level.
#![cfg_attr(
    not(test),
    deny(
        clippy::let_underscore_must_use,
        clippy::let_underscore_future,
        clippy::let_underscore_untyped
    )
)]
#![allow(unsafe_code)]

use crate::identity::{AccountId, AdminEvidence, AuditHint, PeerError, RawPeer, TokenAdmin};
use crate::trust::Untrusted;
use std::io::{self, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{
    ERROR_CANNOT_IMPERSONATE, ERROR_INSUFFICIENT_BUFFER, HANDLE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, GetSecurityInfo, SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, RevertToSelf,
    TOKEN_GROUPS, TOKEN_QUERY, TOKEN_USER, TokenGroups, TokenUser,
};
use windows_sys::Win32::System::Pipes::{
    GetNamedPipeClientProcessId, GetNamedPipeServerProcessId, ImpersonateNamedPipeClient,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, OpenProcess, OpenProcessToken, OpenThreadToken,
    PROCESS_QUERY_LIMITED_INFORMATION,
};

/// `SE_GROUP_USE_FOR_DENY_ONLY` (winnt.h): the group is in the token only to deny, as in a UAC-filtered administrator's token.
const SE_GROUP_USE_FOR_DENY_ONLY: u32 = 0x0000_0010;

/// The Administrators group, which also marks a UAC-filtered token (the group is present with "deny only").
const ADMINISTRATORS_SID: &str = "S-1-5-32-544";

fn unreadable(what: &'static str) -> PeerError {
    PeerError::Unreadable {
        what,
        cause: io::Error::last_os_error().to_string(),
    }
}

/// A SID as the string form `S-1-5-...`.
fn sid_string(sid: PSID) -> Option<String> {
    let mut text: *mut u16 = null_mut();
    // SAFETY: `sid` is a valid SID for the call; the allocated string is freed below.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 || text.is_null() {
        return None;
    }
    // SAFETY: `text` is NUL-terminated and valid until `LocalFree`.
    let s = unsafe {
        let mut n = 0;
        while *text.add(n) != 0 {
            n += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(text, n))
    };
    // SAFETY: allocated by `ConvertSidToStringSidW` above.
    unsafe {
        LocalFree(text.cast());
    }
    Some(s)
}

/// Ends the impersonation of the calling thread on every path out. Both calls are fields, so a test can make the revert fail at
/// this very `Drop`: [`Revert::new`] is the production pair (the real `RevertToSelf`, and [`report_and_abort`]).
struct Revert {
    revert: fn() -> bool,
    end: fn(&io::Error),
}

impl Revert {
    fn new() -> Revert {
        Revert {
            revert: real_revert,
            end: report_and_abort,
        }
    }
}

/// `RevertToSelf`; it succeeds even when the thread has nothing to revert, so a failure is a real one.
fn real_revert() -> bool {
    // SAFETY: always valid to call.
    unsafe { RevertToSelf() != 0 }
}

impl Drop for Revert {
    fn drop(&mut self) {
        let reverted = (self.revert)();
        let cause = io::Error::last_os_error();
        end_unless_reverted(reverted, || (self.end)(&cause));
    }
}

/// Where the reason for ending the process is written before it ends (a service's own log; registered once at its start).
static FATAL_REPORTER: std::sync::OnceLock<fn(&str)> = std::sync::OnceLock::new();

/// Registers the sink for the reason a failed `RevertToSelf` ends the process: the service's log (Pitcrew writes the Windows event
/// log, where it already writes why a start was refused). Without one the reason goes to standard error only. The first call wins.
pub fn set_fatal_reporter(reporter: fn(&str)) {
    // The first registration wins; a second is ignored on purpose.
    if FATAL_REPORTER.set(reporter).is_err() {
        log::debug!("a fatal reporter is already registered; the first one stays");
    }
}

/// The line that says why the process ends.
fn fatal_line(cause: &io::Error) -> String {
    format!(
        "RevertToSelf failed after impersonating a client ({cause}): the process ends, as Microsoft says it should"
    )
}

/// Writes the reason (standard error and the registered sink), then ends the process.
fn report_and_abort(cause: &io::Error) {
    let line = fatal_line(cause);
    drop(writeln!(io::stderr(), "{line}"));
    if let Some(report) = FATAL_REPORTER.get() {
        report(&line);
    }
    std::process::abort()
}

/// A thread that could not leave a client's identity must not run on: "If RevertToSelf fails, your application continues to run in
/// the context of the client, which is not appropriate. You should shut down the process if RevertToSelf fails" (Microsoft,
/// RevertToSelf function, Remarks, page of 2025-07-01). A service's worker would otherwise serve its next task as that client.
/// `end` is what ends the process (a test gives its own).
fn end_unless_reverted(reverted: bool, end: impl FnOnce()) {
    if !reverted {
        end();
    }
}

/// `GetTokenInformation` into an aligned buffer of the size the OS asks for.
fn token_info(token: HANDLE, class: i32, what: &'static str) -> Result<Vec<u64>, PeerError> {
    let mut needed = 0u32;
    // SAFETY: a size query with no buffer.
    unsafe {
        GetTokenInformation(token, class, std::ptr::null_mut(), 0, &mut needed);
    }
    if needed == 0
        || io::Error::last_os_error().raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32)
    {
        return Err(unreadable(what));
    }
    let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
    // SAFETY: `buf` holds at least `needed` bytes and is 8-byte aligned.
    if unsafe { GetTokenInformation(token, class, buf.as_mut_ptr().cast(), needed, &mut needed) }
        == 0
    {
        return Err(unreadable(what));
    }
    Ok(buf)
}

/// The facts of the client on `pipe`. The documentation asks for one read first; the OS may answer `ERROR_CANNOT_IMPERSONATE`
/// before it, which is [`PeerError::NotReady`].
pub(super) fn raw_peer(pipe: HANDLE) -> Result<RawPeer, PeerError> {
    let mut pid = 0u32;
    // SAFETY: a connected pipe server handle and a valid out pointer. A hint for the log only.
    let pid = (unsafe { GetNamedPipeClientProcessId(pipe, &mut pid) } != 0).then_some(pid);
    // SAFETY: a connected pipe server handle.
    if unsafe { ImpersonateNamedPipeClient(pipe) } == 0 {
        return Err(match io::Error::last_os_error().raw_os_error() {
            Some(code) if code as u32 == ERROR_CANNOT_IMPERSONATE => PeerError::NotReady,
            _ => unreadable("ImpersonateNamedPipeClient"),
        });
    }
    let _revert = Revert::new();
    let mut token: HANDLE = null_mut();
    // SAFETY: opens the impersonation token of the calling thread as the process (`open as self`).
    if unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token) } == 0 {
        return Err(unreadable("OpenThreadToken"));
    }
    // SAFETY: a fresh handle from the call above, closed when the wrapper drops.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let raw = token.as_raw_handle();

    let user = token_info(raw, TokenUser, "GetTokenInformation(TokenUser)")?;
    // SAFETY: the buffer holds a TOKEN_USER written by the call above.
    let account = sid_string(unsafe { (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid })
        .ok_or_else(|| unreadable("ConvertSidToStringSid(user)"))?;

    let groups = token_info(raw, TokenGroups, "GetTokenInformation(TokenGroups)")?;
    // SAFETY: the buffer holds a TOKEN_GROUPS followed by `GroupCount` entries, written by the call above.
    let admin = unsafe {
        let groups = groups.as_ptr().cast::<TOKEN_GROUPS>();
        let entries =
            std::slice::from_raw_parts((*groups).Groups.as_ptr(), (*groups).GroupCount as usize);
        entries
            .iter()
            .find(|g| sid_string(g.Sid).is_some_and(|sid| sid == ADMINISTRATORS_SID))
            .map_or(TokenAdmin::NotAdmin, |g| TokenAdmin::Admin {
                // A UAC-filtered administrator's token carries the group as "deny only".
                elevated: g.Attributes & SE_GROUP_USE_FOR_DENY_ONLY == 0,
            })
    };
    Ok(RawPeer {
        account: AccountId::Sid(account),
        admin: AdminEvidence::Token(admin),
        audit: AuditHint::new(pid, None),
    })
}

/// The owner SID of the kernel object `handle`.
fn owner_sid_of(handle: HANDLE) -> Result<String, Untrusted> {
    let mut owner: PSID = null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: a valid handle; out pointers valid; the descriptor is freed below.
    let rc = unsafe {
        GetSecurityInfo(
            handle,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        )
    };
    if rc != 0 {
        return Err(Untrusted::Unreadable {
            what: "GetSecurityInfo",
            cause: io::Error::from_raw_os_error(rc as i32).to_string(),
        });
    }
    let sid = sid_string(owner);
    // SAFETY: the owner SID points into `descriptor`, allocated by `GetSecurityInfo`; `sid` is already copied out.
    unsafe {
        LocalFree(descriptor);
    }
    sid.ok_or_else(|| Untrusted::Unreadable {
        what: "ConvertSidToStringSid(owner)",
        cause: io::Error::last_os_error().to_string(),
    })
}

/// The owner SID of the kernel object `handle` (a pipe the client opened), checked to be SYSTEM.
pub(super) fn check_owner_is_system(handle: HANDLE) -> Result<(), Untrusted> {
    crate::trust::check_pipe_owner(&owner_sid_of(handle)?)
}

/// The account SID of the process whose token is `token`.
fn token_user_sid(token: HANDLE, what: &'static str) -> Result<String, Untrusted> {
    let unreadable = |e: PeerError| Untrusted::Unreadable {
        what,
        cause: format!("{e:?}"),
    };
    let user = token_info(token, TokenUser, what).map_err(unreadable)?;
    // SAFETY: the buffer holds a TOKEN_USER written by the call above.
    sid_string(unsafe { (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid }).ok_or_else(|| {
        Untrusted::Unreadable {
            what,
            cause: io::Error::last_os_error().to_string(),
        }
    })
}

/// The account of the process serving `pipe` (a client handle) must be this process's own account: read from the server process's
/// token, not from the pipe's access list (ADR 0092 DF-3; the twin of Unix's peer-uid check before the token is sent).
pub(super) fn check_server_is_me(pipe: HANDLE) -> Result<(), Untrusted> {
    let mut pid = 0u32;
    // SAFETY: a connected pipe client handle and a valid out pointer.
    if unsafe { GetNamedPipeServerProcessId(pipe, &mut pid) } == 0 {
        return Err(Untrusted::Unreadable {
            what: "GetNamedPipeServerProcessId",
            cause: io::Error::last_os_error().to_string(),
        });
    }
    // SAFETY: a plain query right on the server process; the handle is closed when the wrapper drops.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(Untrusted::Unreadable {
            what: "OpenProcess(server)",
            cause: io::Error::last_os_error().to_string(),
        });
    }
    // SAFETY: a fresh handle from the call above.
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    let server = process_user_sid(process.as_raw_handle(), "the server process")?;
    // SAFETY: always valid; the pseudo handle needs no closing.
    let own = process_user_sid(unsafe { GetCurrentProcess() }, "this process")?;
    crate::trust::check_server_sid(&server, &own)?;
    // The pipe object's owner too, closing the window in which the server's process id is reused by another account's process after
    // it served the pipe: a pipe made by our own account is owned by it (or by Administrators when an elevated process made it).
    crate::trust::check_pipe_owner_is(&owner_sid_of(pipe)?, &own)
}

/// The account SID of `process` (a handle with query rights).
fn process_user_sid(process: HANDLE, what: &'static str) -> Result<String, Untrusted> {
    let mut token: HANDLE = null_mut();
    // SAFETY: a valid process handle and a valid out pointer.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return Err(Untrusted::Unreadable {
            what: "OpenProcessToken",
            cause: format!("{what}: {}", io::Error::last_os_error()),
        });
    }
    // SAFETY: a fresh handle from the call above, closed when the wrapper drops.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    token_user_sid(token.as_raw_handle(), "GetTokenInformation(TokenUser)")
}

#[cfg(test)]
mod revert_tests {
    use super::{Revert, end_unless_reverted, fatal_line};
    use std::cell::Cell;
    use std::io;

    thread_local! {
        static ENDED: Cell<bool> = const { Cell::new(false) };
    }

    #[test]
    fn a_failed_revert_ends_the_process() {
        let mut ended = false;
        end_unless_reverted(false, || ended = true);
        assert!(ended, "a thread that kept the client's identity went on");
    }

    #[test]
    fn a_revert_that_worked_ends_nothing() {
        let mut ended = false;
        end_unless_reverted(true, || ended = true);
        assert!(!ended);
    }

    /// The call site: the real `Drop` of `Revert` ends the process when its revert fails (here `end` only records), and not when it
    /// worked. Mutant: `Drop` calls `end_unless_reverted(true, ..)`.
    #[test]
    fn dropping_a_revert_that_failed_calls_its_end() {
        ENDED.with(|e| e.set(false));
        drop(Revert {
            revert: || false,
            end: |_| ENDED.with(|e| e.set(true)),
        });
        assert!(
            ENDED.with(Cell::get),
            "the Drop of Revert did not end the process after a failed revert"
        );
        ENDED.with(|e| e.set(false));
        drop(Revert {
            revert: || true,
            end: |_| ENDED.with(|e| e.set(true)),
        });
        assert!(!ENDED.with(Cell::get));
    }

    #[test]
    fn the_reason_names_the_os_error() {
        let line = fatal_line(&io::Error::from_raw_os_error(5));
        assert!(
            line.contains("RevertToSelf") && line.contains("Access is denied"),
            "{line}"
        );
    }
}
