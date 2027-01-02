//! Folders and state files for the Paddock apps (plan X7, decision D3).
//!
//! - [`AppDirs`]: the app's data, config, cache, log and runtime folders per OS, from an injected environment
//!   ([`Vars`]) so every layout is testable everywhere; one override variable `<ID>_HOME` (debug builds and tests only,
//!   ignored in release builds) and portable mode (a `portable.flag` beside the executable). Windows is `%LOCALAPPDATA%`
//!   for everything; [`AppDirs::legacy_roaming_data`] names the old Roaming folder for the one-time move.
//! - [`Part`]: the folders of an app's second program (an agent), below the app's own, so that two programs never write one file.
//! - [`VersionedFile`]: a JSON state file with a `version`: atomic writes with fsync and a `.bak`, missing or damaged gives
//!   defaults (the damaged file is kept as `.corrupt-<time>`, a valid `.bak` is used), a newer version is refused and left
//!   untouched, older versions go through a migration chain once.
//! - [`check_folder`] and [`private_fallback_dir`]: the one folder-trust check (owner and mode from a handle) and the last-resort
//!   folder, which is per user and verified, never a shared fixed path.
//! - [`write_atomic`]: the atomic replace under it, for files that are not JSON state; [`write_atomic_created`] where
//!   the caller creates the temporary file (an owner-only, unshared file for a secret on Windows), [`write_atomic_with`] where the content comes in pieces (an export).
//! - [`clock`]: the clock port (`Clock`, the real `SystemClock`, a test's `ManualClock`): the one place production code reads the time (C193).
//! - [`command`]: the canonical no-console `Command` constructor, [`command::RESTRICTING`] (the variables no policy strips from a child,
//!   ER-47) and [`command::clear_env`], the one function that clears a child's environment.
//! - [`vars`]: this process's environment as text, skipping (and naming) a variable that is not valid Unicode instead of panicking
//!   like `std::env::vars`, which Clippy forbids everywhere.
//! - [`cachedir`]: cargo's `CACHEDIR.TAG` (`is_tag`, `ensure`), which a target folder made by anything but cargo needs for the test
//!   kit to share its toolchain link folder.
//! - [`cargo_layout`]: the profile folder above a test program or `OUT_DIR`, in cargo's old and 1.100 build-folder layouts.
//! - [`winpath`]: Windows paths without the verbatim `\\?\` prefix, in one place (`plain`, `for_tools`, `real*`, `same`).
//! - [`home_guard`]: the one "is this folder inside the home folder" check (symlinks resolved), shared by `heavy` and `paddock-dev`.
//! - [`lifeline`]: the variable that names the test process whose life bounds a helper a tested program leaves running (ER-51).
//! - [`parse_duration`]: `90s`, `5m`, `2h` or `1h30m` on a command line or in a variable, the one reader of the command-line tools.
//! - [`file_time`]: `set_modified`, a folder's or file's modification time set the same way on every OS (a plain `File::open` cannot
//!   open a folder on Windows); behind the test kit's `set_folder_time` and the tool caches' "used now" marks.
//! - [`not_measured`]: the channel a test that could not look uses to tell its gate (`PADDOCK_NOT_MEASURED_FILE`), so the run never counts as
//!   a pass (ER-33); written by `paddock_testkit::not_measured`, read by the push gate and `ci test-cache run`.
//! - [`program_file`]: the one way to put a program file in place to run it (a copy on macOS, else a hard link).
//! - [`patience`]: how long our programs go on with what does not get on (`STALL`), and the pauses between the tries.
//! - [`text_busy`]: the bounded retry of `ETXTBSY` for a program that was written or ended a moment ago (shared by `paddock-proc`
//!   and the test kit).
//! - [`shown_address`]: an address in a message, without its login, query and fragment; the one place that says where a login ends.
//! - [`RepeatedFailure`]: a failure that comes back at every look is said once per cause.
//! - [`fronts`]: which folder on `PATH` holds fronts instead of the tools themselves.
//! - [`tauri_folders()`]: where Tauri kept an app's files, for whoever reads what an old app left.
//! - [`new_folder()`]: a folder that nobody else has, for work that is thrown away or renamed into place.
//! - [`test_guard`]: a test that cleans up, ends programs or uses what is installed runs on a CI machine only; the functions that act ask it.
//! - [`test_own`]: whether a path lies in something that the running test made itself, asked before a test run deletes.
//! - [`there()`]: the one way to ask whether something is there; a look that failed is [`There::NotKnown`], never "not there".
//!
//! Tests use temporary folders only and never read or write the user's real folders.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

mod address;
mod app;
mod append;
pub mod appimage;
mod atomic;
pub mod cachedir;
pub mod cargo_layout;
pub mod clock;
pub mod command;
pub mod dev_override;
mod dirs;
mod duration;
mod error;
#[cfg(target_os = "macos")]
pub mod exchange;
pub mod file_identity;
pub mod file_time;
mod folder;
pub mod fronts;
pub mod handle_info;
pub mod hang_guard;
pub mod held_lock;
pub mod home_guard;
pub mod lifeline;
mod listing;
mod new_folder;
mod nobody_waits;
pub mod not_measured;
mod own_start;
mod parts;
pub mod patience;
pub mod private;
mod process_vars;
pub mod program_file;
mod repeated;
pub mod secret_names;
pub mod starts;
mod tauri_folders;
pub mod test_fixture;
pub mod test_guard;
#[cfg(test)]
mod test_log;
pub mod test_own;
pub mod text_busy;
mod there;
mod versioned;
mod warned;
pub mod winpath;

pub use address::{Login, login_of, shown_address, shown_host};
pub use app::AppId;
pub use append::append_line;
pub use atomic::{NewFile, write_atomic, write_atomic_created, write_atomic_with};
pub use command::{
    RESTRICTING, Restriction, clear_env, clear_env_from, clear_env_pinned_from, restricting_names,
};
pub use dirs::{AppDirs, MapVars, Os, PORTABLE_FLAG, Part, ProcessVars, Source, Vars};
pub use duration::parse_duration;
pub use error::{EnvError, Result};
pub use folder::{
    FolderFacts, Links, Refusal, check_data_folder, check_folder, check_folder_with,
    check_own_folder, create_private_dir_all, current_uid, decide, read_folder,
};
pub use listing::{list_folder, list_whole_folder};
pub use new_folder::{new_folder, new_private_folder};
pub use nobody_waits::nobody_waits;
pub use parts::{LeftParts, OutOfReach, PartNotes, log_left_parts};
pub use private::{
    PrivateDir, PrivateError, PrivateFile, check_temp_parent, private_fallback_dir,
    private_fallback_dir_as,
};
pub use process_vars::{var, vars, vars_skipping};
pub use repeated::RepeatedFailure;
pub use tauri_folders::{FolderNotKnown, TauriFolders, tauri_folders};
pub use test_guard::{remove_file, remove_tree};
pub use there::{There, there};
pub use versioned::{
    DEFAULT_KEEP_CORRUPT, DEFAULT_MAX_BYTES, FIRST_VERSION, Loaded, Migration, Problem,
    VersionedFile,
};
pub use warned::{known, warned};
