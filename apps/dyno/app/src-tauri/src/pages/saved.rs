//! Changes to Dyno's settings. This is the only place that saves them, so nobody overwrites what somebody else saved.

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

fn save(commands: &Commands, change: impl Fn(&mut Settings) -> Result<(), CommandError>) -> Result<Settings, CommandError> {
    let mut tries = 0;
    loop {
        // per-item: again only when somebody else saved in between, and three times at most
        let before = settings(commands, Request::Settings)?;
        let mut now = before.clone();
        change(&mut now)?;
        if now == before {
            return Ok(now);
        }
        let base_revision = Some(now.revision);
        let settings = Box::new(now);
        let saved = self::settings(commands, Request::SaveSettings { settings, base_revision });
        tries += 1;
        match saved {
            Err(e) if e.code == ErrorCode::Stale && tries < TRIES => {}
            saved => return saved,
        }
    }
}

/// Changes the settings as they are now and saves them; with nothing to change nothing is saved. `change` says in words why it can't be
/// done; it runs again when somebody else saved in between. The answer is what the agent has afterwards, and every page that shows a
/// setting hears it (`Answer<Settings>` of the news).
///
/// # Errors
/// The change can't be done, the agent doesn't answer, or somebody else saved in between each time.
pub(crate) fn change_with(commands: &Commands, change: impl Fn(&mut Settings) -> Result<(), String>) -> Result<Settings, CommandError> {
    save(commands, |settings| change(settings).map_err(CommandError::bad))
}

/// The same for a value that the person saw while they chose another. `elsewhere` looks at the settings of now: when somebody else changed
/// that value meanwhile it says so, and nothing is saved. The error's code is then [`ErrorCode::Stale`].
///
/// # Errors
/// Those of [`change_with`], and the value was changed elsewhere.
pub(crate) fn change_seen_with(
    commands: &Commands,
    elsewhere: impl Fn(&Settings) -> Option<String>,
    change: impl Fn(&mut Settings) -> Result<(), String>,
) -> Result<Settings, CommandError> {
    save(commands, |settings| match elsewhere(settings) {
        Some(why) => Err(CommandError::new(ErrorCode::Stale, why)),
        None => change(settings).map_err(CommandError::bad),
    })
}

/// [`change_seen_with`] beside the window.
pub(crate) fn change_seen(
    elsewhere: impl Fn(&Settings) -> Option<String> + Send + 'static,
    change: impl Fn(&mut Settings) -> Result<(), String> + Send + 'static,
    cx: &App,
) -> Task<Outcome<Settings>> {
    data::command(cx, move |commands| change_seen_with(commands, elsewhere, change))
}

/// [`change_with`] beside the window.
#[expect(
    dead_code,
    reason = "the first page that changes a setting without showing it takes this line away"
)]
pub(crate) fn change(change: impl Fn(&mut Settings) -> Result<(), String> + Send + 'static, cx: &App) -> Task<Outcome<Settings>> {
    data::command(cx, move |commands| change_with(commands, change))
}

/// A part of the settings that the person changes in a draft, and saves as a whole.
#[cfg_attr(not(test), expect(dead_code, reason = "the first page with a draft takes this line away"))]
pub(crate) struct Draft<P> {
    /// Where the part stands in the settings.
    pub part: fn(&mut Settings) -> &mut P,
    /// What the person saw when the draft began.
    pub seen: P,
    /// What they want.
    pub wanted: P,
    /// What they read when somebody else changed the part meanwhile: "The windows were not saved, because they were changed elsewhere."
    pub changed_elsewhere: &'static str,
}

/// Saves a draft. When somebody else changed the same part since the draft began, nothing is saved, and the page keeps the draft: the
/// error's code is [`ErrorCode::Stale`]. A change in another part of the settings doesn't matter.
///
/// # Errors
/// The part was changed elsewhere, the agent refuses it or doesn't answer.
#[cfg_attr(not(test), expect(dead_code, reason = "the first page with a draft takes this line away"))]
pub(crate) fn save_draft_with<P: PartialEq + Clone>(commands: &Commands, draft: &Draft<P>) -> Result<Settings, CommandError> {
    // The part is reached through settings that may be changed.
    let part = |settings: &Settings| (draft.part)(&mut settings.clone()).clone();
    let elsewhere = |now: &Settings| (part(now) != draft.seen).then(|| draft.changed_elsewhere.to_owned());
    change_seen_with(commands, elsewhere, |settings| {
        (draft.part)(settings).clone_from(&draft.wanted);
        Ok(())
    })
}

/// [`save_draft_with`] beside the window.
#[expect(dead_code, reason = "the first page with a draft takes this line away")]
pub(crate) fn save_draft<P: PartialEq + Clone + Send + 'static>(draft: Draft<P>, cx: &App) -> Task<Outcome<Settings>> {
    data::command(cx, move |commands| save_draft_with(commands, &draft))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::Stage;
    use dyno_core::alerts::AlertSettings;
    use gpui::TestAppContext;
    use std::cell::Cell;
    use std::path::Path;
    use std::sync::Arc;

    fn commands(stage: &Stage) -> Arc<Commands> {
        stage.main();
        stage.cx.read(|cx| data::link(cx).read(cx).commands().clone())
    }

    fn pin(s: &mut Settings, path: &str) {
        s.counters.pinned.push(path.into());
    }

    /// Somebody else saves between the reading and the saving. Both changes are there afterwards.
    #[gpui::test]
    fn a_change_is_made_again_on_newer_settings(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let commands = commands(&stage);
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
        let after = after.unwrap();
        assert_eq!(
            (times.get(), after.counters.pinned.clone()),
            (2, vec![r"\Memory\Theirs".to_owned(), r"\Memory\Mine".into()])
        );
        let refused = change_with(&commands, |_| Err("There is no room.".into())).unwrap_err();
        assert_eq!(refused.message, "There is no room.");
        // What is so already needs no saving.
        assert_eq!(change_with(&commands, |_| Ok(())).unwrap().revision, after.revision);
    }

    #[gpui::test]
    fn a_draft_is_refused_only_when_its_own_part_was_changed_elsewhere(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let commands = commands(&stage);
        let seen = settings(&commands, Request::Settings).unwrap().alerts;
        let wanted = |minutes| AlertSettings {
            long_high_cpu_minutes: minutes,
            ..seen
        };
        let draft = |minutes| Draft {
            part: |s| &mut s.alerts,
            seen,
            wanted: wanted(minutes),
            changed_elsewhere: "The limits were not saved, because they were changed elsewhere.",
        };
        change_with(&commands, |s| {
            pin(s, r"\Memory\Theirs");
            Ok(())
        })
        .unwrap();
        let saved = save_draft_with(&commands, &draft(20)).unwrap();
        assert_eq!((saved.alerts, saved.counters.pinned.len()), (wanted(20), 1));

        let refused = save_draft_with(&commands, &draft(30)).unwrap_err();
        assert_eq!(
            (refused.code, refused.message.as_str()),
            (ErrorCode::Stale, draft(30).changed_elsewhere)
        );
        assert_eq!(settings(&commands, Request::Settings).unwrap(), saved);
    }

    #[test]
    fn only_one_place_saves_the_settings() {
        fn files(folder: &Path, found: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    files(&path, found);
                } else {
                    found.push(path);
                }
            }
        }
        let mut all = Vec::new();
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        files(&src, &mut all);
        assert!(all.len() > 50, "{} files", all.len());
        all.retain(|path| {
            let text = std::fs::read_to_string(path).unwrap();
            // Tests may bring the agent into a state. A pattern (`..`) sends nothing.
            let own = text.split("\nmod tests {").next().unwrap();
            own.lines()
                .any(|line| line.contains("Request::SaveSettings {") && !line.contains(".. }"))
                && !path.to_string_lossy().ends_with("tests.rs")
        });
        assert_eq!(all, [src.join("pages/saved.rs")]);
    }
}
