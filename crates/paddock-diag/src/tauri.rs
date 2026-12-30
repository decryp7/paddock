//! The Tauri adapter of `paddock-diag` (built with the `tauri` feature; plan X2).
//!
//! - [`Setup`] says what the app contributes (its sections, its redaction rules, the log to report and to tune); [`install`]
//!   manages the [`Diagnostics`] state. `paddock-shell` calls it from `Builder::diagnostics` and registers the
//!   `pd.logging` settings section on the log handle.
//! - [`COMMANDS`](crate::COMMANDS): `diagnostics_preview` (collect and redact on the blocking pool, answer with the preview
//!   and a token), `diagnostics_save` (returns at once; a native save dialog asks **where**, then the report is written as a
//!   job with progress and Cancel; the outcome arrives as [`EVENT`](crate::EVENT_NAME)), `diagnostics_cancel`, and
//!   `log_from_webview` (the webview's lines, with their `Window`, into the log).
//! - The path is chosen **only** by the user: the webview never supplies one, the dialog's answer is validated again
//!   ([`validate_destination`](crate::validate_destination)), and nothing is written before the zip is complete.

pub use crate::save::{
    DiagCommandError, DiagErrorCode, Diagnostics, JOB_KIND, PreviewReply, SaveOutcome, SavePicker,
    Setup,
};
use ::tauri::ipc::Invoke;
use ::tauri::{AppHandle, Emitter, Manager, Runtime, State, Window};
use paddock_jobs::tauri::Jobs;
use std::sync::Arc;

#[cfg(feature = "dialog")]
mod native;
#[cfg(feature = "dialog")]
pub use native::NativePicker;

/// The event the outcome of a save is sent on.
pub const EVENT: &str = crate::EVENT_NAME;

/// Manages the reports' state. Set up `paddock_jobs::tauri::manage` first (a save is a job). `native` is the picker used
/// when the setup names none (the shell passes [`NativePicker`] with the `dialog` feature).
pub fn install<R: Runtime>(
    app: &AppHandle<R>,
    setup: Setup,
    native: Option<Arc<dyn SavePicker>>,
) -> Arc<Diagnostics> {
    if let Some(existing) = app.try_state::<Arc<Diagnostics>>() {
        return existing.inner().clone();
    }
    let state = Arc::new(Diagnostics::new(setup, native));
    app.manage(state.clone());
    state
}

fn not_set_up() -> DiagCommandError {
    DiagCommandError {
        code: DiagErrorCode::NotSetUp,
        message: "Reports are not set up in this app.".into(),
        retryable: false,
    }
}

type Managed<'a> = State<'a, Arc<Diagnostics>>;

/// Collects and redacts the report and answers with the preview. Pass the `token` of the last reply to re-use what was
/// collected (the description changed); without it, or with an old one, the report is collected again.
#[::tauri::command]
pub async fn diagnostics_preview(
    state: Managed<'_>,
    token: Option<String>,
    description: String,
) -> Result<PreviewReply, DiagCommandError> {
    let state = state.inner().clone();
    ::tauri::async_runtime::spawn_blocking(move || state.preview(token.as_deref(), &description))
        .await
        .map_err(|e| DiagCommandError {
            code: DiagErrorCode::Failed,
            message: format!("The report could not be collected: {e}"),
            retryable: true,
        })
}

/// Asks where to save and writes the report of `token` with `description` as a job. Returns at once; the outcome arrives as
/// an [`EVENT`]. Refused when the preview is out of date, a save is running, or this build cannot ask where to save.
#[::tauri::command]
pub async fn diagnostics_save<R: Runtime>(
    app: AppHandle<R>,
    window: Window<R>,
    state: Managed<'_>,
    token: String,
    description: String,
) -> Result<(), DiagCommandError> {
    let jobs = app.try_state::<Jobs>().ok_or_else(not_set_up)?;
    let save = state.start_save(jobs.registry(), window.label(), &token, &description)?;
    let app = app.clone();
    // The save blocks on the native dialog, so it runs on the blocking pool, never on the IPC or main thread.
    ::tauri::async_runtime::spawn_blocking(move || {
        paddock_env::warned(
            "The window was not told how the save of the report ended",
            app.emit(EVENT, &save.run()),
        );
    });
    Ok(())
}

/// Cancels the save in progress (its job); a no-op when none runs. The report is not written at all.
#[::tauri::command]
pub async fn diagnostics_cancel<R: Runtime>(
    app: AppHandle<R>,
    state: Managed<'_>,
) -> Result<bool, DiagCommandError> {
    if !state.is_saving() {
        return Ok(false);
    }
    let jobs = app.try_state::<Jobs>().ok_or_else(not_set_up)?;
    Ok(state.cancel_save(jobs.registry()))
}

/// Logs a line the webview sent, with the window it came from. `level` is a name or the log plugin's number; the message is
/// bounded and redacted by the log like any other. Needs no state: the log is the process's.
#[::tauri::command]
pub async fn log_from_webview<R: Runtime>(
    window: Window<R>,
    level: String,
    message: String,
) -> Result<(), DiagCommandError> {
    paddock_log::log_from_webview(window.label(), &level, &message);
    Ok(())
}

/// The invoke handler of [`COMMANDS`](crate::COMMANDS) (every command); wrap it in the shell's guard.
pub fn invoke_handler<R: Runtime>() -> impl Fn(Invoke<R>) -> bool + Send + Sync + 'static {
    ::tauri::generate_handler![
        diagnostics_preview,
        diagnostics_save,
        diagnostics_cancel,
        log_from_webview
    ]
}

#[cfg(test)]
mod tests;
