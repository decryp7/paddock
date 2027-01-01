//! Updates for the Paddock apps, and About and What's New: the update state machine, the release information
//! (`latest.json`) and its minisign signature check over `paddock-download`, the install hand-off, the services' hooks
//! across updates (rule 24), the running version and legal texts for About, and the running version's release notes.
//!
//! ADR 0012 §3; plan S11. Taken from Debrief's `updater/`, `legal.rs` and What's New; replaces the apps' own
//! `updater.rs` copies.
//!
//! - [`Updater`]: the app-wide updater. A check and a download are job bodies ([`Updater::run_check`],
//!   [`Updater::run_download`]) that [`updates::Updates`] runs on a job pool, so a request returns at once and progress arrives as job
//!   phases (rule 10, 11); nothing has a UI timeout (rule 12). Every change is an [`UpdateStatus`] handed to the app.
//! - Downloads go through `paddock-download` (segmented, resumable, size-pinned when the release says, free disk space
//!   checked first), then [`signature::verify_file`] checks the minisign signature against the key built into the app
//!   and requires it to be made for the announced version of this app ([`Product`]: the family's apps share the key).
//!   A refused signature deletes the file; nothing unsigned is
//!   installed. A build without a key is [`UpdatePhase::Unavailable`] ("Updates are not available in this build").
//! - Installing happens when the app exits ([`Updater::install_at_exit`]) through the app's [`Installer`], after
//!   [`ServiceHooks::before_install`]; at the first start of a new version [`Updater::on_start`] runs
//!   [`ServiceHooks::on_version_change`] once (re-register, repair).
//! - Every build says how it installs: [`Updater::new`] takes an [`Installs`], which has no "undeclared", so an update that is
//!   downloaded and can never be installed cannot ship. [`UpdateStatus::can_install`] tells the window: a build that cannot
//!   install offers no Download, "Restart to update" or "Install when the app quits", and [`Updater::prepare_restart`] and
//!   [`Updater::install_on_quit`] refuse at the request.
//! - [`updates::Updates`] runs the jobs for an app: `start_check`, `start_download`, `cancel`, [`updates::background`] for the
//!   work at the start, and `at_exit` as the last thing before the app ends.
//! - [`About`]: the running version, build facts, legal documents served on request, and What's New for the running
//!   version only ([`notes`]: never another release's notes).
//!
//! ```text
//! use paddock_updater::{Event, UpdatePhase};
//!
//! let idle = UpdatePhase::Idle;
//! assert!(matches!(idle.next(Event::Check), Ok(UpdatePhase::Checking { .. })));
//! assert!(idle.next(Event::Install).is_err(), "nothing to install");
//! ```
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod about;
pub mod error;
pub mod install;
#[cfg(test)]
mod kept_log;
pub mod manifest;
#[cfg(windows)]
mod native;
pub mod notes;
pub mod packaging;
#[cfg(feature = "place")]
pub mod place;
pub mod record;
pub mod rules;
pub mod signature;
#[cfg(feature = "test-support")]
pub mod signing;
pub mod state;
pub mod updater;
pub mod updates;

pub use about::{About, AboutError, AboutInfo, LegalDocInfo};
pub use paddock_download::human_bytes;
pub mod limits;
pub mod next;
pub mod refusal;
pub mod release;
pub use error::{DEFAULT_MAX_DOWNLOAD_BYTES, UpdateError, UpdateErrorDto, UpdateErrorKind};
pub use install::{
    ADMINISTRATOR_NOTICE, ElevatedHandoff, ElevatedOutcome, Elevator, InstallInfo, InstallScope,
    InstallerLock, SetupContract, apply_update_args,
};
pub use manifest::{Manifest, Platform, Target};
#[cfg(windows)]
pub use native::{ShellElevator, is_administrator};
pub use notes::{NotesGroup, ReleaseNotes, WhatsNew, WhatsNewDecision};
pub use record::{Handoff, Record, RecordStore};
pub use signature::{Product, UpdateKey};
pub use state::{Event, UpdateInfo, UpdatePhase, Work};
pub use updater::{
    CHECK_PHASE, CancelOutcome, Channel, ChannelInfo, ExitAction, INSTALLER_WAIT_BOUND,
    INSTALLER_WAIT_SLICE, Installer, Installs, Package, PreferenceStore, Preferences,
    SIGNATURE_PHASE, ServiceHooks, ServicesOutcome, Ticket, UpdateStatus, Updater, UpdaterConfig,
};
pub use updates::Updates;
