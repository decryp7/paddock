//! The anchor of a Windows pipe name: one shared owner of a pipe name that nobody can connect to.
//!
//! A named pipe exists only while some handle to one of its instances is open. A server that makes one instance per
//! client therefore has moments (between two clients, after a failed create) with no instance of its own, and in such a
//! moment another account can create the name with its own access list. [`PipeName`] closes that gap by ownership: it
//! holds a first instance for as long as it lives, and that instance is disconnected at once, so it takes no client but
//! keeps the name, its first-instance guard and its access list. Every client gets a fresh instance from
//! [`PipeName::next`], which borrows the anchor and so cannot be called when the name is not held. This is what go-winio
//! does (`firstHandle`, used by Docker); the design and its facts are in the decision note of 2026-12-02.
//!
//! Fact 4 of that note (a disconnected instance takes no client but keeps the name) is read from ReactOS, not Microsoft's
//! code; `tests/it/pipe_name.rs` shows it on Windows.
//!
//! One function creates every instance ([`create_instance`]): all instances of a name must agree on type, access, count
//! and time-out, or the create fails with `ERROR_ACCESS_DENIED`.
#![cfg_attr(
    not(test),
    deny(
        clippy::let_underscore_must_use,
        clippy::let_underscore_future,
        clippy::let_underscore_untyped
    )
)]
#![allow(unsafe_code)]

use super::Access;
use super::windows::wide;
use std::io;
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::Pipes::{
    CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};

const BUFFER: u32 = 64 * 1024;

/// A pipe name held for as long as this value lives. The anchor is closed only by `Drop`.
pub struct PipeName {
    name: String,
    access: Access,
    /// The first instance, disconnected: it takes no client and keeps the name.
    _anchor: OwnedHandle,
}

impl PipeName {
    /// Claims `name`: creates its first instance (`FILE_FLAG_FIRST_PIPE_INSTANCE`, so a name that exists already is an
    /// error and not an answer) with `access`, then disconnects it so no client can reach it. A client that opens the
    /// pipe between the two calls is cut off.
    pub fn claim(name: &str, access: &Access) -> io::Result<PipeName> {
        let anchor = create_instance(name, true, &access.sddl)?;
        disconnect(anchor.as_handle())?;
        Ok(PipeName {
            name: name.to_string(),
            access: access.clone(),
            _anchor: anchor,
        })
    }

    /// A fresh instance of the claimed name for one client, made by the same factory as the anchor (same type, access,
    /// count and time-out, remote clients refused). Borrowing `self` means the name is held while it is made.
    pub fn next(&self) -> io::Result<OwnedHandle> {
        create_instance(&self.name, false, &self.access.sddl)
    }

    /// The name clients open.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Ends the connection of the instance `server`: its client end is closed and unread data is dropped. Call it on
    /// every ending of a connection, panics and cancels included: dropping the server handle alone leaves the instance
    /// alive while a client keeps its own handle.
    pub fn disconnect(server: BorrowedHandle<'_>) -> io::Result<()> {
        disconnect(server)
    }
}

fn disconnect(server: BorrowedHandle<'_>) -> io::Result<()> {
    // SAFETY: `server` is a valid pipe server handle for the duration of the call.
    if unsafe { DisconnectNamedPipe(server.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

impl std::fmt::Debug for PipeName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PipeName")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// Creates one instance of the pipe `name`. The first instance is created with `FILE_FLAG_FIRST_PIPE_INSTANCE`, so a
/// squatter that created the name earlier makes it fail; later instances (one per accepted client) rely on the owner-only
/// DACL: nobody else may add an instance to this pipe.
pub(super) fn create_instance(name: &str, first: bool, sddl: &str) -> io::Result<OwnedHandle> {
    let sddl = wide(sddl);
    let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: `sddl` is NUL-terminated and outlives the call; the descriptor is freed below.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let wname = wide(name);
    let open_mode = PIPE_ACCESS_DUPLEX
        | FILE_FLAG_OVERLAPPED
        | if first {
            FILE_FLAG_FIRST_PIPE_INSTANCE
        } else {
            0
        };
    // SAFETY: valid NUL-terminated name and attributes for the duration of the call.
    let h = unsafe {
        CreateNamedPipeW(
            wname.as_ptr(),
            open_mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            BUFFER,
            BUFFER,
            0,
            &attributes,
        )
    };
    let created = io::Error::last_os_error();
    // SAFETY: allocated by the conversion above; the pipe copied it.
    unsafe {
        LocalFree(descriptor);
    }
    if h == INVALID_HANDLE_VALUE {
        return Err(created);
    }
    // SAFETY: a fresh, valid handle nobody else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(h) })
}
