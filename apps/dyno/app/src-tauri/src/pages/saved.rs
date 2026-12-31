//! Changes to Dyno's settings that a page makes.

use crate::commands::Commands;
use crate::data::{self, Outcome};
use crate::dto::{CommandError, ErrorCode};
use dyno_core::protocol::{Reply, Request};
use dyno_core::settings::Settings;
use gpui::{App, Task};

/// So often a change is made again on newer settings, when somebody else saved in between.
const TRIES: usize = 3;

fn settings(commands: &Commands, request: Request) -> Result<Settings, CommandError> {
    match commands.ask(request)? {
        Reply::Settings(settings) => Ok(*settings),
        _ => Err(CommandError::internal(
            "The agent gave an answer of another kind than its settings. Restart Dyno.",
        )),
    }
}

/// Changes the settings as they are now and saves them. `change` says in words why it can't be done; it runs again when somebody else saved
/// in between. The answer is what the agent has afterwards.
///
/// # Errors
/// The change can't be done, the agent doesn't answer, or somebody else saved in between each time.
pub(crate) fn change_with(commands: &Commands, change: impl Fn(&mut Settings) -> Result<(), String>) -> Result<Settings, CommandError> {
    let mut tries = 0;
    loop {
        // per-item: again only when somebody else saved in between, and three times at most
        let mut now = settings(commands, Request::Settings)?;
        let base_revision = Some(now.revision);
        change(&mut now).map_err(CommandError::bad)?;
        let settings = Box::new(now);
        let saved = self::settings(commands, Request::SaveSettings { settings, base_revision });
        tries += 1;
        match saved {
            Err(e) if e.code == ErrorCode::Stale && tries < TRIES => {}
            saved => return saved,
        }
    }
}

/// [`change_with`] beside the window.
pub(crate) fn change(change: impl Fn(&mut Settings) -> Result<(), String> + Send + 'static, cx: &App) -> Task<Outcome<Settings>> {
    data::command(cx, move |commands| change_with(commands, change))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::Stage;
    use gpui::TestAppContext;
    use std::cell::Cell;

    /// Somebody else saves between the reading and the saving. Both changes are there afterwards.
    #[gpui::test]
    fn a_change_is_made_again_on_newer_settings(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        stage.main();
        let commands = stage.cx.read(|cx| data::link(cx).read(cx).commands().clone());
        let pin = |s: &mut Settings, path: &str| s.counters.pinned.push(path.into());
        let times = Cell::new(0);
        let after = change_with(&commands, |s| {
            times.set(times.get() + 1);
            if times.get() == 1 {
                change_with(&commands, |other| {
                    pin(other, r"\Memory\Theirs");
                    Ok(())
                })
                .unwrap();
            }
            pin(s, r"\Memory\Mine");
            Ok(())
        });
        assert_eq!(
            (times.get(), after.unwrap().counters.pinned),
            (2, vec![r"\Memory\Theirs".to_owned(), r"\Memory\Mine".into()])
        );
        let refused = change_with(&commands, |_| Err("There is no room.".into())).unwrap_err();
        assert_eq!(refused.message, "There is no room.");
    }
}
