//! The port to the update server ([`UpdateClient`]). Its adapter downloads, verifies the minisign signature against the
//! embedded public key and that the signature was made for the announced version, and installs; Debrief validates the
//! release information on top ([`super::manifest`]).

use super::error::UpdateError;
use super::state::UpdateInfo;
use std::future::Future;
use std::pin::Pin;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
/// Called with each downloaded chunk's size and the total size when known.
pub type OnChunk = Box<dyn FnMut(u64, Option<u64>) + Send>;

/// Talks to the update server. Implementations keep the update found by the last check and the
/// verified bytes of the last download.
pub trait UpdateClient: Send + Sync {
    /// `Ok(None)`: up to date.
    fn check(&self) -> BoxFuture<'_, Result<Option<UpdateInfo>, UpdateError>>;
    /// Downloads and verifies the update found by the last check.
    fn download(&self, on_chunk: OnChunk) -> BoxFuture<'_, Result<(), UpdateError>>;
    /// Installs the verified download. On Windows this starts the installer and ends the process;
    /// `relaunch` says whether the installer starts Debrief again.
    fn install(&self, relaunch: bool) -> Result<(), UpdateError>;
    /// Forgets the downloaded bytes.
    fn discard(&self);
}
