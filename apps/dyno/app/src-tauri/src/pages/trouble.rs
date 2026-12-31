//! What a page shows when a question failed.

use super::words;
use crate::dto::{CommandError, ErrorCode};
use paddock_desktop::state::Trouble;

/// Why there is no answer, and what to do about it.
pub(crate) fn trouble(e: &CommandError) -> Trouble {
    let words = said(e).into();
    match e.code {
        ErrorCode::AgentUnavailable => Trouble::Away(words),
        // Asking again brings the same.
        ErrorCode::Unsupported => Trouble::Never(words),
        _ => Trouble::Failed(words),
    }
}

/// The message with the hint behind it. One that says the same already stands alone.
pub(crate) fn said(e: &CommandError) -> String {
    match words::hint(e.code) {
        Some(hint) if e.code != ErrorCode::AgentUnavailable => format!("{} {hint}", e.message),
        _ => e.message.clone(),
    }
}
