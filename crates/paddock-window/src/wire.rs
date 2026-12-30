//! A window as the app lists it, and why a window request failed (camelCase JSON).

use serde::Serialize;

/// A top-level window as the UI and the tray see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowInfo {
    pub label: String,
    pub title: String,
    pub focused: bool,
    pub visible: bool,
}

/// The question "open here or in a new window?": how many files and their names (the paths stay in Rust).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenAsk {
    pub count: usize,
    pub names: Vec<String>,
}

/// The kind of a [`WindowError`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum WindowErrorCode {
    /// The app did not set the window layer up (a wiring bug).
    NotReady,
    /// The window is gone.
    Closed,
    /// The most windows are open already.
    TooMany,
    /// Not for this window or app (a single-window app's New Window, a label outside the scheme).
    NotAllowed,
    /// The platform refused (the message says how).
    Failed,
}

/// Why a window command failed (the command's error).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowError {
    pub code: WindowErrorCode,
    /// For the user, as is.
    pub message: String,
}

impl WindowError {
    pub fn new(code: WindowErrorCode, message: impl Into<String>) -> WindowError {
        WindowError {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for WindowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for WindowError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_have_the_shape_of_a_command_error() {
        let e = WindowError::new(WindowErrorCode::TooMany, "close one first");
        assert_eq!(
            serde_json::to_value(&e).unwrap(),
            serde_json::json!({ "code": "tooMany", "message": "close one first" })
        );
        assert_eq!(e.to_string(), "close one first");
        let _: &dyn std::error::Error = &e;
    }
}
