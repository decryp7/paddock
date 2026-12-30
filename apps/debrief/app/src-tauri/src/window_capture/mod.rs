//! The picture of a window for error snapshots (ADR 0034). Whoever shows the windows takes it; it is bounded and encoded
//! here ([`bound`]), on a blocking worker.
//! A capture that can't be taken is not an error: the reply says why, and the snapshot is saved without a
//! picture. The wire contract is `WindowCapture` in `app/src/app/core/api.types.ts`.

pub mod bound;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use bound::Bounded;
use serde::Serialize;
use std::fmt;
use std::time::Duration;

/// How long the webview has to deliver its picture.
pub const CAPTURE_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a raised window gets to be composited before the one retry.
pub const RAISE_SETTLE: Duration = Duration::from_millis(250);

/// Why no picture was taken; shown to the user in the snapshot ("No screenshot: …").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureError {
    /// This platform has no native webview capture.
    #[cfg_attr(any(windows, target_os = "macos", target_os = "linux"), allow(dead_code))]
    Unsupported,
    /// The window is not on screen (minimised, hidden, on another desktop or covered), so there is nothing to capture.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    NotVisible,
    /// The webview refused or failed.
    Webview(String),
    /// The webview went away without answering.
    NoAnswer,
    /// The webview did not answer within [`CAPTURE_TIMEOUT`].
    TimedOut,
    /// The picture could not be decoded.
    Decode(String),
    /// The picture could not be encoded.
    Encode(String),
    /// Even scaled down, the picture exceeds the limits.
    TooLarge,
}

impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => write!(f, "screenshots are not available on this platform"),
            Self::NotVisible => write!(f, "the window was not on screen (minimised, hidden, covered or on another desktop)"),
            Self::Webview(e) => write!(f, "the window could not be captured: {e}"),
            Self::NoAnswer => write!(f, "the window's webview did not return a picture"),
            Self::TimedOut => write!(f, "the window did not return a picture within {} s", CAPTURE_TIMEOUT.as_secs()),
            Self::Decode(e) => write!(f, "the picture could not be read: {e}"),
            Self::Encode(e) => write!(f, "the picture could not be encoded: {e}"),
            Self::TooLarge => write!(f, "the picture is too large"),
        }
    }
}

impl std::error::Error for CaptureError {}

/// Result of `capture_window_image`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum WindowCapture {
    /// A bounded PNG or JPEG, base64 without a `data:` prefix: what `save_error_snapshot` takes.
    Captured { image: String, mime: String, bytes: u64 },
    /// No picture; `reason` says why.
    Unavailable { reason: String },
}

impl From<Result<Bounded, CaptureError>> for WindowCapture {
    fn from(result: Result<Bounded, CaptureError>) -> Self {
        match result {
            Ok(b) => Self::Captured {
                image: STANDARD.encode(&b.bytes),
                mime: b.format.mime().to_string(),
                bytes: b.bytes.len() as u64,
            },
            Err(e) => Self::Unavailable { reason: e.to_string() },
        }
    }
}

/// Whether a failed capture is tried once more after raising the window: WebKit sometimes refuses a window it
/// reports as visible (a moment after it was hidden or covered) and takes the picture once it is in front. Only
/// when the user asked for the snapshot (an automatic one never moves windows), only for the app's own window
/// (not a docked browser's page), only when the webview itself refused, and only once.
pub fn should_raise_and_retry(error: &CaptureError, user_requested: bool, own_window: bool, retried: bool) -> bool {
    user_requested && own_window && !retried && matches!(error, CaptureError::Webview(_))
}

#[cfg(test)]
mod tests;
