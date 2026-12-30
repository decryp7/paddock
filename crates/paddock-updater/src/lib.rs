//! Updates for the Paddock apps, and About and What's New: the update state machine, the release information
//! (`latest.json`) and its minisign signature check over `paddock-download`, the install hand-off, the services' hooks
//! across updates (rule 24), the running version and legal texts for About, and the running version's release notes.
//!
//! ADR 0012 §3; plan S11. Taken from Debrief's `updater/`, `legal.rs` and What's New; replaces the apps' own
//! `updater.rs` copies.
//!
//! - [`Updater`]: the app-wide updater. A check and a download are job bodies ([`Updater::run_check`],
//!   [`Updater::run_download`]) the adapter runs on a job pool, so commands return at once and progress arrives as job
//!   phases (rule 10, 11); nothing has a UI timeout (rule 12). Every change is an [`UpdateStatus`] on [`STATUS_EVENT`].
//! - Downloads go through `paddock-download` (segmented, resumable, size-pinned when the release says, free disk space
//!   checked first), then [`signature::verify_file`] checks the minisign signature against the key built into the app
//!   and requires it to be made for the announced version of this app ([`Product`]: the family's apps share the key).
//!   A refused signature deletes the file; nothing unsigned is
//!   installed. A build without a key is [`UpdatePhase::Unavailable`] ("Updates are not available in this build").
//! - Installing happens when the app exits ([`Updater::install_at_exit`]) through an [`Installer`] (the adapter's is
//!   `tauri-plugin-updater`, which verifies again), after [`ServiceHooks::before_install`]; at the first start of a new
//!   version [`Updater::on_start`] runs [`ServiceHooks::on_version_change`] once (re-register, repair).
//! - Every build says how it installs: `UpdatesBuilder::installer(..)` (the `PluginInstaller` of feature `install`) or
//!   `UpdatesBuilder::no_install()` for one that only notifies; `tauri::install` refuses a builder with neither
//!   (`InstallError::InstallerUndeclared`), so an update that is downloaded and can never be installed cannot ship (conformance
//!   check C59 is the static half). [`UpdateStatus::can_install`] tells the Updates dialog: a build that cannot install offers
//!   no Download, "Restart to update" or "Install when the app quits", and [`Updater::prepare_restart`] and
//!   [`Updater::install_on_quit`] refuse at the request.
//! - [`About`]: the running version, build facts, legal documents served on request, and What's New for the running
//!   version only ([`notes`]: never another release's notes).
//!
//! An app without Tauri says the same with [`Installs`] in [`Updater::new`] (it has to: the type has no "undeclared"), and
//! [`updates::Updates`] runs the jobs for it: `start_check`, `start_download`, `cancel`, `updates::background` for the work at the
//! start, and `at_exit` as the last thing before the app ends.
//!
//! The core is pure Rust with no Tauri dependency; the adapter is `paddock_updater::tauri` behind the `tauri` feature, the installer
//! over `tauri-plugin-updater` behind `install`.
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
    SIGNATURE_PHASE, STATUS_EVENT, ServiceHooks, ServicesOutcome, Ticket, UpdateStatus, Updater,
    UpdaterConfig,
};
pub use updates::Updates;

paddock_commands::command_table! {
    /// The updater's and About's commands (`paddock_updater::tauri::handler` serves them). Queries may come from any
    /// window; the steps of an update from the main window and dialogs (the Updates dialog).
    pub static COMMANDS;
    /// The updater's status; changes follow on `paddock://updates`.
    Query [WINDOW] => tauri::updates_status,
    /// Starts a check (a job).
    Mutation [MAIN | DIALOG] => tauri::updates_check,
    /// Starts the download and signature check of the update found (a job).
    Mutation [MAIN | DIALOG] => tauri::updates_download,
    /// Cancels the check or download, or drops the verified download.
    Mutation [MAIN | DIALOG] => tauri::updates_cancel,
    /// Installs the verified update when the app quits (or not).
    Mutation [MAIN | DIALOG] => tauri::updates_install_on_quit,
    /// Quits, installs the verified update and starts the new version.
    Mutation [MAIN | DIALOG] => tauri::updates_restart,
    /// Opens the build's releases page in the system browser (no argument).
    Mutation [MAIN | DIALOG] => tauri::updates_open_releases,
    /// Automatic checks and the release channel.
    Mutation [MAIN | DIALOG] => tauri::updates_set_preferences,
    /// The running version, build facts and the legal documents' titles.
    Query [WINDOW] => tauri::about_info,
    /// One legal document's text.
    Query [WINDOW] => tauri::about_legal,
    /// The running version's release notes.
    Query [WINDOW] => tauri::about_whats_new,
    /// Once per start: whether to open What's New.
    Mutation [MAIN] => tauri::about_whats_new_start,
}

paddock_dialogs::dialogs! {
    /// About, What's new and Updates (ADR 0026 §3).
    pub static DIALOGS;
    // The releases link opens in the system browser through the files adapter (a webview window opens no links itself).
    // TODO(least privilege): About's link still names the address; a no-argument `about_open_releases` would narrow it.
    "pd.about" => Viewer { commands: &[dialog_callable::about_info, dialog_callable::about_legal, paddock_files::dialog_callable::files_open_url] },
    "pd.whats-new" => Viewer { commands: &[dialog_callable::about_whats_new] },
    "pd.updates" => Form(Modeless) { commands: &[
        dialog_callable::updates_status,
        dialog_callable::updates_check,
        dialog_callable::updates_download,
        dialog_callable::updates_cancel,
        dialog_callable::updates_install_on_quit,
        dialog_callable::updates_restart,
        dialog_callable::updates_set_preferences,
        // A build that cannot install points to the releases page: opened by the engine, no address from the window.
        dialog_callable::updates_open_releases,
    ] },
}

#[cfg(feature = "tauri")]
pub mod tauri;

#[cfg(test)]
mod generated;
