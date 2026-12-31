//! The section "Logging" of the settings: how much the program writes down, how much of it in a day, and how long it stays.
//!
//! What it says and takes is `paddock-diag`'s matter. How much is written changes at once; the two limits count from the next start, when
//! [`app::start_log`](crate::app::start_log) reads them.

use crate::app::Program;
use gpui::App;
use paddock_diag::logging::{logging_section, schema};
use paddock_settings::Configurable;
use std::sync::Arc;

pub use paddock_diag::logging::LOGGING as SECTION;

/// The section, for [`Settings::register`](paddock_settings::Settings::register). A test has no log, so there its values change nothing.
pub fn section(cx: &App) -> Arc<dyn Configurable> {
    match Program::get(cx).and_then(|program| program.log.clone()) {
        Some(log) => logging_section(log),
        None => Arc::new(schema()),
    }
}
