//! What a page shows when a question failed.

use super::words;
use crate::dto::{CommandError, ErrorCode};
use dyno_core::read_via::NEEDS_ADMIN;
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
        Some(hint) if e.code != ErrorCode::AgentUnavailable && !e.message.ends_with(NEEDS_ADMIN) => format!("{} {hint}", e.message),
        _ => e.message.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_that_says_what_to_do_needs_no_hint() {
        let denied = |message: &str| CommandError::new(ErrorCode::AccessDenied, message);
        assert_eq!(said(&denied(NEEDS_ADMIN)), NEEDS_ADMIN);
        assert_eq!(
            said(&denied("The file is closed.")),
            "The file is closed. The system refused. This reading needs administrator rights."
        );
    }
}
