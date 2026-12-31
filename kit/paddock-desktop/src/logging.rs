//! The section "Logging" of the settings: how much the program writes down, how much of it in a day, and how long it stays.
//!
//! What it says and takes is `paddock-diag`'s matter. How much is written changes at once; the two limits count from the next start, when
//! [`app::start_log`](crate::app::start_log) reads them.

use crate::app::Program;
use gpui::App;
use paddock_diag::logging::{level_of, schema};
use paddock_settings::{Configurable, ValidValues};
use std::sync::Arc;

pub use paddock_diag::logging::LOGGING as SECTION;

/// The section, for [`Settings::register`](paddock_settings::Settings::register). A test has no log, so there its values change nothing.
/// `more` is what this program has to say besides, such as when another part of it follows.
pub fn section(more: Option<&str>, cx: &App) -> Arc<dyn Configurable> {
    let log = Program::get(cx).and_then(|program| program.log.clone());
    let mut section = schema();
    if let Some(more) = more {
        section.description = format!("{} {more}", section.description);
    }
    paddock_settings::section(section, move |values: &ValidValues| {
        if let Some(log) = &log {
            log.set_level(level_of(values));
        }
        Ok(())
    })
}
