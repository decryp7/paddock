//! The Tauri adapter of `paddock-files` (built with the `tauri` feature; plan X31).
//!
//! - [`install`] manages the [`Files`] service. `paddock-shell` calls it from `Builder::files`.
//! - [`WindowGrants`]: a command argument resolved from the **calling window** (a dialog or pop-out resolves to its host),
//!   never from the webview, for the app's own commands: `grants.read_file(&raw, &["log"])?`.
//! - [`COMMANDS`](crate::COMMANDS): the pickers, the recent lists, reveal, open, the app folders and web addresses.
//! - [`on_window_event`]: files dropped on a window are granted to it and announced ([`DROPPED_EVENT`]);
//!   [`WindowGrants::grant_command_line`] grants the files of the command line and a second launch.
//! - Dialogs run on the blocking pool, never on the IPC or main thread (rule 10).

pub use crate::window::{WindowGrants, key};
use crate::{
    AppFolder, DROPPED_EVENT, Files, GrantSource, GrantedPath, PickRequest, RECENT_EVENT,
    RecentLists,
};
use ::tauri::ipc::{CommandArg, CommandItem, Invoke, InvokeError};
use ::tauri::{AppHandle, Emitter, Manager, Runtime, State, Window, WindowEvent};
use paddock_commands::CommandError;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[cfg(feature = "dialog")]
mod native;
#[cfg(feature = "dialog")]
pub use native::NativePicker;

/// What the drop event carries: the granted paths.
#[cfg_attr(test, derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DroppedFiles {
    /// The paths that were granted to the window (files and folders).
    pub paths: Vec<String>,
}

/// Manages the service (once; a second call returns the first).
pub fn install<R: Runtime>(app: &AppHandle<R>, files: Files) -> Arc<Files> {
    if let Some(existing) = app.try_state::<Arc<Files>>() {
        return existing.inner().clone();
    }
    let files = Arc::new(files);
    app.manage(files.clone());
    files
}

/// Marks the service as the open-a-web-address-only fallback ([`install_open_url_only`]).
struct OpenUrlOnly;

/// Manages a service that can only open web addresses (`files_open_url`, http, https and mailto): no folders, no recent lists
/// and no picker, and [`files`] does not hand it out, so dropped files are not granted and the storage commands do not use
/// it. For an app that did not set up user files but whose shell serves the `files_*` commands (About's releases link).
/// A second call, or an app's own service, wins.
pub fn install_open_url_only<R: Runtime>(app: &AppHandle<R>) {
    if app.try_state::<Arc<Files>>().is_some() {
        return;
    }
    app.manage(OpenUrlOnly);
    install(app, Files::new(crate::recent::Recents::open(None, &[])));
}

/// The managed service, if the app set it up (not the open-a-web-address-only fallback).
pub fn files<R: Runtime, M: Manager<R>>(manager: &M) -> Option<Arc<Files>> {
    if manager.try_state::<OpenUrlOnly>().is_some() {
        return None;
    }
    manager.try_state::<Arc<Files>>().map(|f| f.inner().clone())
}

impl<'de, R: Runtime> CommandArg<'de, R> for WindowGrants {
    fn from_command(command: CommandItem<'de, R>) -> Result<Self, InvokeError> {
        let webview = command.message.webview();
        let label = webview.window().label().to_string();
        match files(&webview) {
            Some(files) => Ok(WindowGrants::of(files, &label)),
            None => Err(InvokeError::from(CommandError::unavailable(
                "This app does not set up user files",
            ))),
        }
    }
}

/// Records an opened or saved path in a recent list (the granted path is the proof) and tells every window.
pub fn opened<R: Runtime>(
    app: &AppHandle<R>,
    list: &str,
    granted: &GrantedPath,
    name: Option<&str>,
) {
    if let Some(files) = files(app)
        && files.opened(list, granted, name)
    {
        announce(app, &files);
    }
}

fn announce<R: Runtime>(app: &AppHandle<R>, files: &Files) {
    #[expect(
        clippy::let_underscore_must_use,
        reason = "it fails only while the app closes: no window is left to tell"
    )]
    let _ = app.emit(RECENT_EVENT, files.recents().list());
}

/// The window event hook: files dropped on a window are granted to it and announced as [`DROPPED_EVENT`]; a closed window
/// forgets its grants.
pub fn on_window_event<R: Runtime>(window: &Window<R>, event: &WindowEvent) {
    let Some(files) = files(window) else { return };
    match event {
        WindowEvent::DragDrop(::tauri::DragDropEvent::Drop { paths, .. }) => {
            let granted = files.grant_read(key(window.label()), paths, GrantSource::Drop);
            if !granted.is_empty() {
                let payload = DroppedFiles {
                    paths: granted.iter().map(GrantedPath::text).collect(),
                };
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "it fails only while the app closes: no window is left to tell"
                )]
                let _ = window.emit_to(window.label(), DROPPED_EVENT, payload);
            }
        }
        // A dialog or pop-out shares its host's grants: only a top-level window takes them with it.
        WindowEvent::Destroyed if key(window.label()) == window.label() => {
            files.grants().forget(window.label());
        }
        _ => {}
    }
}

type Managed<'a> = State<'a, Arc<Files>>;

fn joined<T>(r: Result<T, ::tauri::Error>) -> Result<T, CommandError> {
    r.map_err(|e| CommandError::internal(format!("the file operation did not finish: {e}")))
}

/// Shows a native dialog for the calling window and grants what the user chose to it; returns the chosen paths.
#[::tauri::command]
pub async fn files_pick<R: Runtime>(
    window: Window<R>,
    state: Managed<'_>,
    request: PickRequest,
) -> Result<Vec<String>, CommandError> {
    let files = state.inner().clone();
    let key = key(window.label()).to_string();
    let granted =
        joined(::tauri::async_runtime::spawn_blocking(move || files.pick(&key, request)).await)??;
    Ok(granted.iter().map(GrantedPath::text).collect())
}

/// The recent lists.
#[::tauri::command]
pub async fn files_recent_list(state: Managed<'_>) -> Result<RecentLists, CommandError> {
    Ok(state.recents().list())
}

/// Takes one path out of a recent list.
#[::tauri::command]
pub async fn files_recent_remove<R: Runtime>(
    app: AppHandle<R>,
    state: Managed<'_>,
    list: String,
    path: String,
) -> Result<(), CommandError> {
    if state.recents().remove(&list, &path) {
        announce(&app, &state);
    }
    Ok(())
}

/// Empties a recent list.
#[::tauri::command]
pub async fn files_recent_clear<R: Runtime>(
    app: AppHandle<R>,
    state: Managed<'_>,
    list: String,
) -> Result<(), CommandError> {
    if state.recents().clear(&list) {
        announce(&app, &state);
    }
    Ok(())
}

/// Grants a path of a recent list to the calling window again and returns its canonical form.
#[::tauri::command]
pub async fn files_recent_grant<R: Runtime>(
    window: Window<R>,
    state: Managed<'_>,
    list: String,
    path: String,
) -> Result<String, CommandError> {
    let files = state.inner().clone();
    let key = key(window.label()).to_string();
    let granted = joined(
        ::tauri::async_runtime::spawn_blocking(move || files.regrant(&key, &list, &path)).await,
    )??;
    Ok(granted.text())
}

/// Shows a granted path in the file manager.
#[::tauri::command]
pub async fn files_reveal<R: Runtime>(
    window: Window<R>,
    state: Managed<'_>,
    path: String,
) -> Result<(), CommandError> {
    let files = state.inner().clone();
    let key = key(window.label()).to_string();
    joined(::tauri::async_runtime::spawn_blocking(move || files.reveal(&key, &path)).await)?
}

/// Opens a granted path with the OS's program for it.
#[::tauri::command]
pub async fn files_open<R: Runtime>(
    window: Window<R>,
    state: Managed<'_>,
    path: String,
) -> Result<(), CommandError> {
    let files = state.inner().clone();
    let key = key(window.label()).to_string();
    joined(::tauri::async_runtime::spawn_blocking(move || files.open(&key, &path)).await)?
}

/// Opens a granted file in the editor at `line`; the file is only an argument of the editor.
#[::tauri::command]
pub async fn files_open_at_line<R: Runtime>(
    window: Window<R>,
    state: Managed<'_>,
    path: String,
    line: u32,
) -> Result<(), CommandError> {
    let files = state.inner().clone();
    let key = key(window.label()).to_string();
    joined(
        ::tauri::async_runtime::spawn_blocking(move || files.open_at_line(&key, &path, line)).await,
    )?
}

/// Shows one of the app's own folders in the file manager.
#[::tauri::command]
pub async fn files_open_app_folder(
    state: Managed<'_>,
    folder: AppFolder,
) -> Result<(), CommandError> {
    let files = state.inner().clone();
    joined(::tauri::async_runtime::spawn_blocking(move || files.open_app_folder(folder)).await)?
}

/// Opens a web address in the browser.
#[::tauri::command]
pub async fn files_open_url(state: Managed<'_>, url: String) -> Result<(), CommandError> {
    let files = state.inner().clone();
    joined(::tauri::async_runtime::spawn_blocking(move || files.open_url(&url)).await)?
}

/// The invoke handler of [`COMMANDS`](crate::COMMANDS) (every command); wrap it in the shell's guard.
pub fn invoke_handler<R: Runtime>() -> impl Fn(Invoke<R>) -> bool + Send + Sync + 'static {
    ::tauri::generate_handler![
        files_pick,
        files_recent_list,
        files_recent_remove,
        files_recent_clear,
        files_recent_grant,
        files_reveal,
        files_open,
        files_open_at_line,
        files_open_app_folder,
        files_open_url
    ]
}

#[cfg(test)]
mod tests;
