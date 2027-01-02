//! The section "Logging" of the settings: how much the program writes down, how much of it in a day, and how long it stays.
//!
//! What it says and takes is `paddock-diag`'s matter. How much is written changes at once; the two limits count from the next start, when
//! [`app::start_log`](crate::app::start_log) reads them.

use crate::app::Program;
use crate::notices::{self, NewNotice, NoticeScope, NoticeSeverity};
use gpui::App;
use gpui::text::t;
use paddock_diag::logging::{level_of, schema};
use paddock_log::LogHandle;
use paddock_settings::{Configurable, ValidValues};
use std::sync::Arc;
use std::time::Duration;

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

const CAUSE: &str = "log:not-written";
/// So often it is asked whether the file can be written.
const LOOK: Duration = Duration::from_secs(60);

/// Tells the person when the log's file can't be written, and takes the message back when it can again.
pub(crate) fn watch(log: LogHandle, cx: &App) {
    cx.spawn(async move |cx| {
        let mut told = false;
        loop {
            let log = log.clone();
            // The answer waits for the line that is being written, and the disk may hang.
            let problem = cx.background_executor().spawn(async move { log.file_problem() }).await;
            if problem.is_some() != told {
                told = problem.is_some();
                cx.update(|cx| tell(problem.as_deref(), cx));
            }
            cx.background_executor().timer(LOOK).await;
        }
    })
    .detach();
}

fn tell(problem: Option<&str>, cx: &mut App) {
    let Some(why) = problem else {
        return notices::resolve(CAUSE, cx);
    };
    let title = t("log-not-written-title").to_string();
    let new = NewNotice::new(CAUSE, notices::PROGRAM, NoticeSeverity::Warning, title, NoticeScope::App);
    notices::post(new.until_over().body(t("log-not-written").replace("{why}", why)), cx);
}
