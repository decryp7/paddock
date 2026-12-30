//! The start-up contract of the Paddock apps: the pure watchdog, boot-error lines, the UI checkpoint, the liveness
//! heartbeat, the question about a stuck window and the run's lifecycle.
//!
//! ADR 0012 §3; plan S7 and §11. Taken from Debrief's `startup_watchdog.rs` (Debrief ADR 0058), without Debrief's
//! window list, Safe Mode restart or dialog layer (the app hands those in).
//!
//! Every window reports that it is ready once it has painted its frame. A window that does not within
//! [`Config::ready_timeout`] is reloaded once; if the reload does not help either within [`Config::ask_timeout`], and the window is
//! visible, the user is asked natively: Reload / Restart in Safe Mode / Keep Waiting. Once ready, a visible window answers a ping
//! every [`Config::ping_interval`]; after [`Config::missed_pings`] missed in a row it is marked
//! unresponsive, logged, and its dialog may be closed by the OS close; if it stays silent for [`Config::ask_timeout`] the user is
//! asked: Reload / Keep Waiting. One question per window at a time; each doubles the next wait. A gap between ticks longer
//! than [`Config::pause_gap`] means the app process itself was paused (a CPU limiter, a suspend): the clocks restart
//! instead of firing. A window whose web content process terminated is reloaded (at most three times a minute) and its
//! reloaded page hears why, with its last UI checkpoint.
//!
//! - [`Watchdog`]: the decisions, pure (the caller passes the time). [`Checkpoints`] and [`ready_reply`]: the UI state a
//!   recovered page gets back. [`clean_error`]: one bounded log line. [`Prompt`]: the native question's texts.
//! - [`Lifecycle`]: the running marker, what the last run left, the session and the restart ([`restart_app`]).
//!
//! ```text
//! use paddock_startup::{Action, Watchdog};
//! use std::time::{Duration, Instant};
//!
//! let t0 = Instant::now();
//! let mut dog = Watchdog::default();
//! dog.page_started("main", t0);
//! assert!(dog.due(t0 + Duration::from_millis(9_500)).is_empty());
//! assert_eq!(dog.due(t0 + Duration::from_secs(10)), vec![Action::Reload("main".into())]);
//! ```

#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod ask;
pub mod boot_error;
pub mod checkpoint;
pub mod config;
pub mod lifecycle;
pub mod run_marker;
pub mod safe_mode;
pub mod session;
pub mod watchdog;

pub use ask::{Choice, Prompt, Question};
pub use boot_error::{BootErrorKind, clean_error};
pub use checkpoint::{Checkpoints, ReadyReply, ready_reply};
pub use config::{Config, ConfigError};
pub use lifecycle::{
    CrashInfo, Decision, InstanceScope, Lifecycle, Look, Offers, PreviousRun, RestorePlan, Start,
    StartReport, UncleanShutdown, restart_app,
};
pub use safe_mode::{Feature, Mode, SAFE_MODE_FLAG};
pub use session::{Autosaver, SessionError, SessionInfo, SessionStore};
pub use watchdog::{Action, Pong, Recovery, Watchdog};

#[cfg(test)]
mod test_log;
