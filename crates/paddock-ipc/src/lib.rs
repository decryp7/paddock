//! The family's one IPC (ADR 0001 step 1, plan X13), from Debrief's `debrief-ipc` and Dyno's `dyno-ipc`, with Pitcrew's
//! service pipe access list. Synchronous and thread-based; queues and frames are bounded; decoding never panics.
//!
//! - [`frame`]: the frame codec (4-byte length, postcard [`Frame`]); [`wire`]: message bodies and [`Json`].
//! - [`endpoint`]: a private address (a Unix socket in a 0700 folder, an owner-only named pipe; never TCP).
//! - [`token`]: the per-launch secret; [`handshake`]: `Hello`/`Welcome` with token, protocol version and peer pid.
//! - [`door`]: lets the clients of an endpoint in, each checked on a thread of its own, with a limit.
//! - [`body`]: a [`peer`] whose calls, answers and pushes are one body type (a protocol enum), for apps with one wire enum.
//! - [`peer`]: a connection after the handshake: calls both ways, streams with credits, cancel, pushes, typed errors;
//!   one frame over the limit fails one call, not the connection.
//! - [`identity`], [`trust`], [`limits`]: a system endpoint's side of ADR 0027 §2: the caller's account from OS facts (never a
//!   pid), whether the client may trust the server it reached (pipe owner SYSTEM, root's socket folder), and per-account caps.
//! - [`launch`] / [`child`]: start a child that connects back (through `paddock-proc`), and the child's loop.
//! - [`link`]: an app and its companion: the discovery file, the server, and the client with reconnect back-off
//!   (`paddock_jobs::time`) and "replace another build".
//!
//! Wire rules: bodies are postcard, so wire types never use `untagged`, `flatten`, internal tags or `skip_serializing_if`;
//! adding a variant at the end of an enum is a minor protocol change ([`ProtocolVersion`]).
//!
//! The reference for the wire (framing, encoding, handshake, versioning, streams, limits) is `docs/ipc-wire.md` in the
//! repository.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod body;
pub mod child;
pub mod door;
pub mod endlog;
pub mod endpoint;
pub mod error;
pub mod frame;
pub mod handshake;
pub mod identity;
pub mod launch;
pub mod limit_rows;
pub mod limits;
pub mod link;
pub mod peer;
mod slot;
#[cfg(feature = "test-support")]
pub mod testing;
pub mod token;
pub mod trust;
pub mod wire;
mod writeq;

pub use body::{BodyHandler, BodyOptions, BodyPeer, body_handler};
pub use door::{Door, DoorLimits};
pub use endpoint::Access;
pub use error::{IpcError, ProtocolError, RemoteError, codes, panic_message};
pub use frame::{Frame, FrameLimit, ProtocolVersion, Skew};
pub use handshake::{Client, Connection, Host, PeerCredentials};
pub use identity::{
    AccountId, AdminRule, AuditHint, Caller, PeerError, PeerSource, TokenAdmin, caller_of,
};
pub use launch::{Bootstrap, Child, ChildSpec, launch, launch_or_left};
pub use limits::{AccountLimits, Busy, Permit, Weight};
/// Who is left of a child that was ended ([`Child::end`]).
pub use paddock_proc::Leftover;
pub use peer::{
    CallCtx, CallStream, CancelProbe, Handler, NoCalls, Peer, PeerOptions, StreamEvent,
    decode_request, encode_reply, typed,
};
pub use token::Token;
pub use trust::Untrusted;
pub use wire::Json;
