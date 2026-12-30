//! One running program: a second start hands over what it was started with, and ends.
//!
//! The lock on a file says who is first. The system frees it when that process ends, however it ends. The connection is `paddock-ipc`'s: only
//! this user's own programs reach it.

use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::text::t;
use paddock_env::held_lock::{HeldLock, Mode};
use paddock_ipc::link::discovery::{self, Found};
use paddock_ipc::link::{LinkServer, ServerConfig};
use paddock_ipc::{Client, FrameLimit, IpcError, NoCalls, Peer, PeerOptions, ProtocolVersion, RemoteError, codes, typed};
use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long the first one may take for one step of its answer.
const ANSWER: Duration = Duration::from_secs(5);
/// The pause before a second start asks again.
const AGAIN: Duration = Duration::from_millis(50);

/// What a start was asked for: its command line without the program's name, and the folder it was given in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    /// The arguments.
    pub args: Vec<String>,
    /// The folder that a relative path begins at.
    pub folder: Option<String>,
}

impl Asked {
    /// What this process was asked for.
    pub fn here() -> Self {
        let folder = std::env::current_dir().map_err(|e| log::warn!("paths given relative to a folder are not found: {e}"));
        Self {
            args: std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect(),
            // conformance: dropped-error — said in the log above; a start without a folder still opens what has a full path
            folder: folder.ok().map(|f| f.to_string_lossy().into_owned()),
        }
    }
}

/// Why it isn't known whether this is the first one, or why the first one took nothing.
#[derive(Debug)]
pub enum InstanceError {
    /// The lock can't be asked for.
    Lock(std::io::Error),
    /// Another one runs and doesn't take what it is given.
    Silent(String),
    /// This is the first one, but no second one could reach it.
    Unreachable(IpcError),
}

impl std::fmt::Display for InstanceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Lock(e) => write!(f, "{} ({e})", t("instance-lock")),
            Self::Silent(why) => write!(f, "{} ({why})", t("instance-silent")),
            Self::Unreachable(e) => write!(f, "{} ({e})", t("instance-unreachable")),
        }
    }
}

impl std::error::Error for InstanceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Lock(e) => Some(e),
            Self::Unreachable(e) => Some(e),
            Self::Silent(_) => None,
        }
    }
}

/// Which one this is.
pub enum Claim {
    /// The first one. It hears what later ones were asked for.
    First(First),
    /// The first one has taken over what this one was asked for.
    Handed,
}

/// Held by the first one while it runs.
pub struct First {
    /// What later ones were asked for.
    pub(crate) told: UnboundedReceiver<Asked>,
    pub(crate) held: Held,
}

/// Dropped, the next start is the first one again. Later ones can't reach this one any more before the lock is free. One that was answered
/// in the last moment before is lost: the answer says that this one has taken it over, not that it is shown.
pub(crate) struct Held {
    _server: LinkServer,
    _lock: HeldLock,
}

/// Finds out whether this is the first one that uses the folder `dir`, or gives `asked` to that one. It asks again for up to `patience`: the
/// first one may just be starting, or ending.
pub fn claim(dir: &Path, sockets: &Path, build: &str, asked: &Asked, patience: Duration) -> Result<Claim, InstanceError> {
    let (lock, card) = (dir.join("instance.lock"), dir.join("instance.json"));
    let since = Instant::now();
    loop {
        let file = OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&lock);
        let held = file
            .and_then(|f| HeldLock::try_lock(f, Mode::Exclusive))
            .map_err(InstanceError::Lock)?;
        if let Some(lock) = held {
            return serve(lock, &card, sockets, build)
                .map(Claim::First)
                .map_err(InstanceError::Unreachable);
        }
        let Err(why) = hand_over(&card, asked) else {
            log::info!("the program runs already and has taken over this start");
            return Ok(Claim::Handed);
        };
        // clock: matter — the user has started the program and waits; the answer then says that the running one is silent, and why
        if since.elapsed() >= patience {
            return Err(InstanceError::Silent(why));
        }
        std::thread::sleep(AGAIN);
    }
}

fn serve(lock: HeldLock, card: &Path, sockets: &Path, build: &str) -> Result<First, IpcError> {
    let (tell, told) = unbounded();
    let take = typed(move |_, asked: Asked| {
        let gone = |_| RemoteError::new(codes::BUSY, "the program ends");
        tell.unbounded_send(asked).map_err(gone)
    });
    // Set afterwards: with paddock-ipc's test support the rest holds a private field, which `..` can't fill in from here.
    let mut config = ServerConfig::new(card, build);
    config.socket_dir = Some(sockets.to_owned());
    let held = Held {
        _server: LinkServer::start(config, Arc::new(take))?,
        _lock: lock,
    };
    Ok(First { told, held })
}

/// Gives `asked` to the first one. The text says why that didn't work.
fn hand_over(card: &Path, asked: &Asked) -> Result<(), String> {
    let found = match discovery::read(card, discovery::is_running) {
        Found::Live(found) => found,
        Found::Untrusted(why) => return Err(why),
        Found::Stale(_) | Found::Nothing => return Err("it has not said yet how to reach it".into()),
    };
    let token = found.token().ok_or("its key is damaged")?;
    let give = || {
        let clock = PeerOptions::new("the program").clock;
        let connection = Client::connect_on(
            &found.endpoint,
            &token,
            FrameLimit::default(),
            ProtocolVersion::UNVERSIONED,
            &clock,
            ANSWER,
        )?;
        let peer = Peer::start(connection, Arc::new(NoCalls), PeerOptions::new("the program"))?;
        may_come_to_front(found.pid);
        let given = peer.request::<_, ()>(asked, Some(ANSWER));
        peer.close();
        given
    };
    give().map_err(|e: IpcError| e.to_string())
}

/// Windows lets only the program that the person uses bring a window to the front. That is this one, and it hands that right on.
#[cfg(windows)]
#[expect(unsafe_code, reason = "a call with a number, which touches no memory of ours")]
fn may_come_to_front(pid: u32) {
    // Without the right its button in the taskbar blinks instead.
    let _ = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid) };
}

#[cfg(not(windows))]
fn may_come_to_front(_: u32) {}
