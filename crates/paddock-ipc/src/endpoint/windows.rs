//! Windows: an owner-only, local-only named pipe with overlapped I/O, one pipe instance per client.
//!
//! Every operation is started overlapped and waited for at once (`GetOverlappedResult(.., wait = TRUE)` on every
//! path), so the `OVERLAPPED` and the buffer outlive the operation. Overlapped handles let one thread read while
//! another writes; a synchronous pipe handle would serialise them and deadlock a peer. A shared "shutdown" event ends
//! blocked operations from any thread.
#![cfg_attr(
    not(test),
    deny(
        clippy::let_underscore_must_use,
        clippy::let_underscore_future,
        clippy::let_underscore_untyped
    )
)]
#![allow(unsafe_code)]

use crate::token::random_hex;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_OPERATION_ABORTED,
    ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, GENERIC_READ, GENERIC_WRITE, GetLastError,
    HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, OPEN_EXISTING, ReadFile, SECURITY_IDENTIFICATION,
    SECURITY_SQOS_PRESENT, WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, GetNamedPipeClientProcessId, WaitNamedPipeW,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects,
};

pub(super) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn last_error() -> u32 {
    // SAFETY: reads the calling thread's last-error value.
    unsafe { GetLastError() }
}

/// A manual-reset event.
struct Event(OwnedHandle);

impl Event {
    fn new() -> io::Result<Event> {
        // SAFETY: no security attributes, no name; the returned handle is owned below.
        let h = unsafe { CreateEventW(null(), 1, 0, null()) };
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `h` is a fresh, valid handle nobody else owns.
        Ok(Event(unsafe { OwnedHandle::from_raw_handle(h) }))
    }

    fn raw(&self) -> HANDLE {
        self.0.as_raw_handle()
    }

    fn set(&self) {
        // SAFETY: the event handle is valid while `self` lives.
        unsafe {
            SetEvent(self.raw());
        }
    }
}

/// How a wait ended.
#[derive(PartialEq, Eq)]
enum Ended {
    Done(u32),
    TimedOut,
    Shutdown,
}

/// Starts an overlapped operation with `start` and waits until it completes, `timeout` passes or `shutdown` is set
/// (then the operation is cancelled and waited for, so it never outlives this call).
fn overlapped(
    pipe: HANDLE,
    event: &Event,
    shutdown: Option<&Event>,
    timeout: Option<Duration>,
    start: impl FnOnce(*mut OVERLAPPED) -> i32,
) -> io::Result<Ended> {
    let mut ov = OVERLAPPED {
        hEvent: event.raw(),
        ..Default::default()
    };
    if start(&mut ov) == 0 {
        let err = last_error();
        if err != ERROR_IO_PENDING {
            // Not started: nothing refers to `ov`.
            return Err(io::Error::from_raw_os_error(err as i32));
        }
    }
    let ms = timeout.map_or(INFINITE, |t| {
        u32::try_from(t.as_millis())
            .unwrap_or(INFINITE - 1)
            .clamp(1, INFINITE - 1)
    });
    let handles = [event.raw(), shutdown.map_or(event.raw(), Event::raw)];
    let count = if shutdown.is_some() { 2 } else { 1 };
    // SAFETY: `handles` holds `count` valid, distinct handles.
    let woke = unsafe { WaitForMultipleObjects(count, handles.as_ptr(), 0, ms) };
    let mut why = Ended::Done(0);
    if woke != WAIT_OBJECT_0 {
        why = if woke == WAIT_OBJECT_0 + 1 {
            Ended::Shutdown
        } else {
            Ended::TimedOut
        };
        // SAFETY: cancels only this operation; `ov` is still alive.
        unsafe {
            CancelIoEx(pipe, &ov);
        }
    }
    let mut n = 0u32;
    // SAFETY: waits (bWait = TRUE) until the operation using `ov` has completed or been cancelled.
    if unsafe { GetOverlappedResult(pipe, &ov, &mut n, 1) } != 0 {
        // Completed, possibly despite a late cancel: keep the data.
        return Ok(Ended::Done(n));
    }
    match last_error() {
        ERROR_OPERATION_ABORTED if why != Ended::Done(0) => Ok(why),
        err => Err(io::Error::from_raw_os_error(err as i32)),
    }
}

fn is_disconnect(e: &io::Error) -> bool {
    matches!(
        e.raw_os_error().map(|c| c as u32),
        Some(ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED | ERROR_NO_DATA)
    )
}

pub(super) struct Listener {
    /// The anchor: holds the pipe name for as long as this listener lives, so the name is never free between two clients
    /// (a squatter cannot create it, and a client that opens and closes cannot take it away).
    anchor: super::pipe_name::PipeName,
    /// The instance waiting for the next client. `None` after a failed [`PipeName::next`](super::PipeName::next): asked
    /// again by the next accept.
    pipe: Option<OwnedHandle>,
}

impl Listener {
    /// A fresh owner-only pipe with a random name (pipes live in their own namespace, so `_dir` is not used).
    pub(super) fn bind(_dir: Option<&std::path::Path>) -> io::Result<Listener> {
        let name = format!(r"\\.\pipe\paddock-{}", random_hex(12)?);
        Listener::claim(&name, &super::Access::owner_only())
    }

    /// A pipe with a fixed `name` and the access list `sddl` (a service's endpoint).
    pub(super) fn bind_fixed(name: &str, access: &super::Access) -> io::Result<Listener> {
        Listener::claim(name, access)
    }

    fn claim(name: &str, access: &super::Access) -> io::Result<Listener> {
        let anchor = super::pipe_name::PipeName::claim(name, access)?;
        // An access list that lets the creator make the first instance only (no `FILE_CREATE_PIPE_INSTANCE`) cannot make
        // this one: the listener is still bound, and every accept asks again and reports why.
        let pipe = match anchor.next() {
            Ok(next) => Some(next),
            Err(e) => {
                paddock_proc::cleanup::report(
                    "making the first waiting pipe instance (accept asks again)",
                    &e,
                );
                None
            }
        };
        Ok(Listener { anchor, pipe })
    }

    pub(super) fn name(&self) -> &str {
        self.anchor.name()
    }

    /// Windows has no per-process descriptor table to run out of: nothing is held in reserve.
    pub(super) fn accept_on_spare(&mut self) -> Option<Stream> {
        None
    }

    /// Replaces the waiting instance with a fresh one (the old one is dropped first).
    fn replace_instance(&mut self) -> io::Result<()> {
        self.pipe = None;
        self.pipe = Some(self.anchor.next()?);
        Ok(())
    }

    /// Waits up to `timeout` for a client. A connect that fails (most often `ERROR_NO_DATA`, "the pipe is being closed": the
    /// client opened and closed before the wait) leaves a dead instance that would answer the same for ever, so it is replaced
    /// by a fresh one before the error is returned: the caller sees the failure once (a client that left before its hello is
    /// reported as closed) and the next call waits on a live instance.
    pub(super) fn accept(&mut self, timeout: Duration) -> io::Result<(Stream, Option<u32>)> {
        let pipe = match &self.pipe {
            Some(p) => p.as_raw_handle(),
            None => {
                let next = self.anchor.next()?;
                self.pipe.insert(next).as_raw_handle()
            }
        };
        let event = Event::new()?;
        // SAFETY (inside `overlapped`): `pipe` is valid while `self.pipe` lives.
        match overlapped(pipe, &event, None, Some(timeout), |ov| unsafe {
            ConnectNamedPipe(pipe, ov)
        }) {
            Ok(Ended::Done(_)) => {}
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "nobody connected in time",
                ));
            }
            // The client connected between creating the pipe and this call.
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32) => {}
            Err(e) => {
                if let Err(again) = self.replace_instance() {
                    paddock_proc::cleanup::report(
                        "making the next pipe instance after a failed connect (later accepts report it)",
                        &again,
                    );
                }
                return Err(e);
            }
        }
        let mut pid = 0u32;
        // SAFETY: a connected pipe server handle and a valid out pointer.
        let pid = (unsafe { GetNamedPipeClientProcessId(pipe, &mut pid) } != 0).then_some(pid);
        let connected = self
            .pipe
            .take()
            .ok_or_else(|| io::Error::other("the endpoint already has its connection"))?;
        // The next client needs a fresh instance of the same pipe; until it exists a connecting client sees "busy" and
        // waits. The anchor keeps the name meanwhile. If it cannot be made, the next accept tries again and reports.
        self.pipe = match self.anchor.next() {
            Ok(next) => Some(next),
            Err(e) => {
                paddock_proc::cleanup::report(
                    "making the next pipe instance (later accepts report it)",
                    &e,
                );
                None
            }
        };
        Ok((Stream::new(connected)?, pid))
    }
}

pub(super) struct Stream {
    pipe: Arc<OwnedHandle>,
    shutdown: Arc<Event>,
    /// This handle's own event: each concurrent operation needs its own.
    event: Event,
    read_timeout: Option<Duration>,
}

impl Stream {
    fn new(pipe: OwnedHandle) -> io::Result<Stream> {
        Ok(Stream {
            pipe: Arc::new(pipe),
            shutdown: Arc::new(Event::new()?),
            event: Event::new()?,
            read_timeout: None,
        })
    }

    /// This side's pipe handle, for the endings harness's probe (ADR 0122). Test only (rule 99).
    #[cfg(feature = "test-support")]
    pub(super) fn queue_handle(&self) -> crate::testing::endings::QueueHandle {
        crate::testing::endings::QueueHandle::Pipe(self.pipe.as_raw_handle() as usize)
    }

    /// The facts of the client, after the first read (the OS refuses to impersonate before).
    pub(super) fn raw_peer(&self) -> Result<crate::identity::RawPeer, crate::identity::PeerError> {
        super::windows_peer::raw_peer(self.pipe.as_raw_handle())
    }

    /// Connects at identification level and trusts the pipe only when SYSTEM owns it; see
    /// [`super::Stream::connect_system`].
    pub(super) fn connect_system(
        name: &str,
        timeout: Duration,
    ) -> Result<Stream, super::SystemConnectError> {
        let pipe = open_pipe(name, timeout).map_err(super::SystemConnectError::Connect)?;
        super::windows_peer::check_owner_is_system(pipe.as_raw_handle())
            .map_err(super::SystemConnectError::Untrusted)?;
        Stream::new(pipe).map_err(super::SystemConnectError::Connect)
    }

    /// The account of the process serving this pipe must be our own (the client's check before it sends a token).
    pub(super) fn check_server_is_me(&self) -> Result<(), crate::trust::Untrusted> {
        super::windows_peer::check_server_is_me(self.pipe.as_raw_handle())
    }

    pub(super) fn connect(name: &str, timeout: Duration) -> io::Result<Stream> {
        Stream::new(open_pipe(name, timeout)?)
    }
}

/// Opens the pipe `name`, asking again while [`super::ask_again`] says so. Identification-level impersonation only: whoever serves the pipe
/// cannot act as us.
fn open_pipe(name: &str, timeout: Duration) -> io::Result<OwnedHandle> {
    {
        let wname = wide(name);
        let asked = Instant::now();
        loop {
            // SAFETY: a valid NUL-terminated name. Identification-level impersonation only: whoever serves the pipe
            // cannot act as us.
            let h = unsafe {
                CreateFileW(
                    wname.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    null_mut(),
                )
            };
            if h != INVALID_HANDLE_VALUE {
                // SAFETY: a fresh, valid handle nobody else owns.
                return Ok(unsafe { OwnedHandle::from_raw_handle(h) });
            }
            let err = io::Error::last_os_error();
            let waited = asked.elapsed();
            if waited >= timeout || !super::ask_again(&err, waited) {
                return Err(err);
            }
            if err.kind() == io::ErrorKind::PermissionDenied {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            // SAFETY: a valid NUL-terminated name.
            unsafe {
                WaitNamedPipeW(wname.as_ptr(), 50);
            }
        }
    }
}

impl Stream {
    pub(super) fn into_os(self) -> io::Result<OwnedHandle> {
        // A closer holds the pipe weakly, a copy strongly.
        if Arc::weak_count(&self.pipe) > 0 || Arc::strong_count(&self.pipe) > 1 {
            return Err(io::Error::new(
                io::ErrorKind::ResourceBusy,
                "another copy of this stream still lives",
            ));
        }
        Arc::into_inner(self.pipe).ok_or_else(|| io::Error::from(io::ErrorKind::ResourceBusy))
    }

    pub(super) fn try_clone(&self) -> io::Result<Stream> {
        Ok(Stream {
            pipe: self.pipe.clone(),
            shutdown: self.shutdown.clone(),
            event: Event::new()?,
            read_timeout: self.read_timeout,
        })
    }

    pub(super) fn set_read_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.read_timeout = timeout;
        Ok(())
    }

    pub(super) fn closer(&self) -> io::Result<Closer> {
        Ok(Closer {
            shutdown: self.shutdown.clone(),
            pipe: Arc::downgrade(&self.pipe),
        })
    }

    pub(super) fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let pipe = self.pipe.as_raw_handle();
        let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        let ptr = buf.as_mut_ptr();
        // SAFETY (inside `overlapped`): `buf` outlives the operation, which `overlapped` waits for.
        match overlapped(
            pipe,
            &self.event,
            Some(&self.shutdown),
            self.read_timeout,
            |ov| unsafe { ReadFile(pipe, ptr, len, null_mut(), ov) },
        ) {
            Ok(Ended::Done(n)) => Ok(n as usize),
            Ok(Ended::Shutdown) => Ok(0),
            Ok(Ended::TimedOut) => Err(io::Error::new(io::ErrorKind::TimedOut, "no data in time")),
            Err(e) if is_disconnect(&e) => Ok(0),
            Err(e) => Err(e),
        }
    }

    pub(super) fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let pipe = self.pipe.as_raw_handle();
        let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        let ptr = buf.as_ptr();
        // SAFETY (inside `overlapped`): `buf` outlives the operation, which `overlapped` waits for.
        match overlapped(pipe, &self.event, Some(&self.shutdown), None, |ov| unsafe {
            WriteFile(pipe, ptr, len, null_mut(), ov)
        }) {
            Ok(Ended::Done(n)) => Ok(n as usize),
            Ok(_) => Err(io::Error::from(io::ErrorKind::BrokenPipe)),
            Err(e) if is_disconnect(&e) => Err(io::Error::from(io::ErrorKind::BrokenPipe)),
            Err(e) => Err(e),
        }
    }
}

pub(super) struct Closer {
    shutdown: Arc<Event>,
    /// Never keeps the pipe open: the other side sees the end once every handle of it is gone.
    pipe: Weak<OwnedHandle>,
}

impl Closer {
    pub(super) fn close(&self) {
        self.shutdown.set();
    }

    /// The facts of the client; not readable once the connection is gone.
    pub(super) fn raw_peer(&self) -> Result<crate::identity::RawPeer, crate::identity::PeerError> {
        let Some(pipe) = self.pipe.upgrade() else {
            return Err(crate::identity::PeerError::Unreadable {
                what: "the pipe",
                cause: "the connection has ended".into(),
            });
        };
        super::windows_peer::raw_peer(pipe.as_raw_handle())
    }
}
