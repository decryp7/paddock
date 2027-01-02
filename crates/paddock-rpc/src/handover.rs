//! Our pipe or socket goes to tokio, for good: a Windows pipe can be tied to one async runtime only, and nothing unties it.

use paddock_ipc::Caller;
use paddock_ipc::endpoint::Stream;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Waker};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::oneshot;
use tonic::transport::server::Connected;

/// What tokio makes of a pipe or a socket.
pub trait Both: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Both for T {}

/// Which end of the endpoint this is. Tokio has a type for each end of a Windows pipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Accepted,
    Opened,
}

/// Hands `stream` to the runtime that this thread has entered.
///
/// # Errors
/// A copy of the stream still lives, or (Windows) the pipe was made without overlapped work or belongs to another runtime.
#[cfg(unix)]
pub fn to_async(stream: Stream, _: End) -> io::Result<Box<dyn Both>> {
    socket_to_async(stream.into_os()?)
}

/// [`to_async`] for the bare socket, whatever mode it is in. One read of a socket that waits inside the system stops a whole thread of the
/// runtime, and tokio refuses such a socket only in builds with debug checks. So the mode is set and read back here, always.
///
/// # Errors
/// The mode can't be set or read, or tokio can't take the socket.
#[cfg(unix)]
#[allow(unsafe_code)]
pub fn socket_to_async(socket: std::os::unix::net::UnixStream) -> io::Result<Box<dyn Both>> {
    use std::os::fd::AsRawFd;
    socket.set_nonblocking(true)?;
    // SAFETY: asks for the flags of a socket that lives here, and writes nothing.
    let flags = unsafe { libc::fcntl(socket.as_raw_fd(), libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    if flags & libc::O_NONBLOCK == 0 {
        return Err(io::Error::other("the socket still waits inside the system"));
    }
    Ok(Box::new(tokio::net::UnixStream::from_std(socket)?))
}

/// Hands `stream` to the runtime that this thread has entered.
///
/// # Errors
/// A copy of the stream still lives, or (Windows) the pipe was made without overlapped work or belongs to another runtime.
#[cfg(windows)]
pub fn to_async(stream: Stream, end: End) -> io::Result<Box<dyn Both>> {
    pipe_to_async(stream.into_os()?, end)
}

/// [`to_async`] for the bare handle of a pipe.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn pipe_to_async(
    pipe: std::os::windows::io::OwnedHandle,
    end: End,
) -> io::Result<Box<dyn Both>> {
    use std::os::windows::io::IntoRawHandle;
    use tokio::net::windows::named_pipe::{NamedPipeClient, NamedPipeServer};
    let raw = pipe.into_raw_handle();
    Ok(match end {
        // SAFETY: a valid handle that nobody else owns; tokio closes it, also when it refuses it.
        End::Accepted => Box::new(unsafe { NamedPipeServer::from_raw_handle(raw) }?),
        // SAFETY: as above.
        End::Opened => Box::new(unsafe { NamedPipeClient::from_raw_handle(raw) }?),
    })
}

/// [`to_async`], for a connection that is cut when it is let go: what still runs on it is called off, and the other side hears the end at once.
/// It loses what was not delivered, so a connection that ends in good order has to have said so first.
///
/// # Errors
/// As [`to_async`].
#[cfg(unix)]
pub fn cut_to_async(stream: Stream, end: End) -> io::Result<Box<dyn Both>> {
    // A socket is closed with its last handle, whatever still waits.
    to_async(stream, end)
}

/// [`to_async`], for a connection that is cut when it is let go: what still runs on it is called off, and the other side hears the end at once.
/// It loses what was not delivered, so a connection that ends in good order has to have said so first.
///
/// # Errors
/// As [`to_async`].
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn cut_to_async(stream: Stream, end: End) -> io::Result<Box<dyn Both>> {
    use std::os::windows::io::{AsRawHandle, IntoRawHandle};
    use tokio::net::windows::named_pipe::{NamedPipeClient, NamedPipeServer};
    let raw = stream.into_os()?.into_raw_handle();
    Ok(match end {
        End::Accepted => {
            // SAFETY: a valid handle that nobody else owns; tokio closes it, also when it refuses it.
            let pipe = unsafe { NamedPipeServer::from_raw_handle(raw) }?;
            Box::new(Cut(pipe, AsRawHandle::as_raw_handle))
        }
        End::Opened => {
            // SAFETY: as above.
            let pipe = unsafe { NamedPipeClient::from_raw_handle(raw) }?;
            Box::new(Cut(pipe, AsRawHandle::as_raw_handle))
        }
    })
}

/// A pipe of tokio's that calls off its running reads and writes before it goes. Tokio leaves the write, and that holds the pipe open.
#[cfg(windows)]
struct Cut<T>(T, fn(&T) -> std::os::windows::io::RawHandle);

#[cfg(windows)]
#[allow(unsafe_code)]
impl<T> Drop for Cut<T> {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
        // SAFETY: the pipe lives until after this call; no operation is named, so all that this process has on it end.
        let done = unsafe {
            windows_sys::Win32::System::IO::CancelIoEx((self.1)(&self.0), std::ptr::null())
        };
        if done == 0 {
            // SAFETY: reads this thread's last error.
            let why = unsafe { GetLastError() };
            // Nothing ran: nothing to call off.
            if why != ERROR_NOT_FOUND {
                eprintln!("the pipe's work could not be called off: error {why}");
            }
        }
    }
}

#[cfg(windows)]
impl<T: AsyncRead + Unpin> AsyncRead for Cut<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

#[cfg(windows)]
impl<T: AsyncWrite + Unpin> AsyncWrite for Cut<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

/// A connection after its first message, with the caller that the system named (on the end that accepted).
pub struct Conn {
    io: Box<dyn Both>,
    caller: Option<Caller>,
    /// Tells its receiver, by being dropped, that the connection is gone.
    _gone: oneshot::Sender<()>,
    tie: Option<Tie>,
}

/// Ties the two connections of a pair: when one is gone, the other ends too.
#[derive(Clone, Default)]
struct Tie(Arc<Mutex<(bool, Vec<Waker>)>>);

impl Tie {
    fn cut(&self) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.0 = true;
        state.1.drain(..).for_each(Waker::wake);
    }

    /// An error when the other half is gone; else `cx` is woken when it goes.
    fn look(&self, cx: &Context<'_>) -> io::Result<()> {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if state.0 {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "the other half of the pair has ended",
            ));
        }
        if !state.1.iter().any(|w| w.will_wake(cx.waker())) {
            state.1.push(cx.waker().clone());
        }
        Ok(())
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        if let Some(tie) = &self.tie {
            tie.cut();
        }
    }
}

impl Conn {
    /// The connection, and what ends when it is gone.
    pub fn new(io: Box<dyn Both>, caller: Option<Caller>) -> (Conn, oneshot::Receiver<()>) {
        let (_gone, gone) = oneshot::channel();
        let conn = Conn {
            io,
            caller,
            _gone,
            tie: None,
        };
        (conn, gone)
    }

    /// From now on each of the two ends with the other.
    pub fn tie(one: &mut Conn, other: &mut Conn) {
        let tie = Tie::default();
        one.tie = Some(tie.clone());
        other.tie = Some(tie);
    }

    fn look(&self, cx: &Context<'_>) -> io::Result<()> {
        self.tie.as_ref().map_or(Ok(()), |tie| tie.look(cx))
    }
}

/// What each request carries: who is on its connection.
#[derive(Clone)]
pub struct Who(pub Option<Caller>);

impl Connected for Conn {
    type ConnectInfo = Who;
    fn connect_info(&self) -> Who {
        Who(self.caller.clone())
    }
}

impl AsyncRead for Conn {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.look(cx)?;
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl AsyncWrite for Conn {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.look(cx)?;
        Pin::new(&mut self.io).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        self.look(cx)?;
        Pin::new(&mut self.io).poll_write_vectored(cx, bufs)
    }
    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }
}
