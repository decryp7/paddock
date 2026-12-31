//! The agent's settings in the settings window: it draws a row for each one of the [`table`], and this keeps them current and saves what
//! the person changes.

mod doing;
mod helper;
mod online;
mod plugins;
mod press;
mod table;
mod tool;

use crate::data::{self, all, Answer, Asker, Live};
use crate::dto::ErrorCode;
use crate::pages::saved;
use crate::pages::trouble::said;
use dyno_core::protocol::{Reply, Request};
use dyno_core::settings::Settings;
use dyno_core::widgets::popover_values::SettingsSection;
use gpui::{App, AppContext, Context, Entity, Global, Subscription, Task};
use paddock_desktop::settings::{self, Elsewhere, Refused};
use paddock_desktop::state::{Reading, Trouble};
use serde_json::Value;

/// The section of the popup's widgets.
pub const POPUP: &str = "popup";

/// What is known of the agent's settings.
struct Known {
    live: Live<Settings>,
    asker: Asker,
    /// The question that waits.
    waits: Option<Task<()>>,
    _hears: [Subscription; 2],
}

struct This(Entity<Known>);

impl Global for This {}

/// Puts the agent's settings into the settings window. The kit's settings and the link to the agent are there already.
pub fn start(cx: &mut App) {
    let known = cx.new(Known::new);
    settings::add_elsewhere(known.read(cx).shown(cx), change, ask_again, cx);
    cx.set_global(This(known));
    helper::start(cx);
    tool::start(cx);
    online::start(cx);
    press::start(cx);
    plugins::start(cx);
}

/// Shows the settings window, at this section when one is wanted. What the agent has is read again: somebody may have changed it from the
/// command line.
pub fn show(section: Option<SettingsSection>, cx: &mut App) {
    if data::standing(cx).away().is_none() {
        cx.global::<This>().0.clone().update(cx, Known::asks);
    }
    drop(match section {
        Some(SettingsSection::PopupWidgets) => settings::show_at(POPUP, cx),
        Some(SettingsSection::General) | None => settings::show(cx),
    });
}

/// "Try again" in the window.
fn ask_again(cx: &mut App) {
    if data::standing(cx).away().is_some() {
        data::again(cx);
    }
    cx.global::<This>().0.clone().update(cx, |known, cx| {
        known.live.asks();
        known.asks(cx);
    });
}

fn change(section: &str, values: Value, cx: &mut App) -> Task<Result<(), Refused>> {
    let Value::Object(values) = values else {
        return Task::ready(Err(Refused::Value("Dyno can't read this value.".into())));
    };
    let section = section.to_owned();
    let saving = saved::change(move |settings| table::change(settings, &section, &values), cx);
    let known = cx.global::<This>().0.clone();
    cx.spawn(async move |cx| {
        let outcome = saving.await;
        if let Some(e) = outcome.problem() {
            return Err(match e.code {
                ErrorCode::BadRequest => Refused::Value(e.message.clone()),
                _ => Refused::Now(said(e)),
            });
        }
        known.update(cx, |known, cx| {
            if known.live.takes(outcome, newer).is_none() {
                // Another agent has them now, or nothing was known of them.
                known.asks(cx);
            }
            known.tells(cx);
        });
        Ok(())
    })
}

/// Of two answers on their way at once the older one may come last.
fn newer(now: &mut Settings, new: Settings) {
    if new.revision >= now.revision {
        *now = new;
    }
}

impl Known {
    fn new(cx: &mut Context<Self>) -> Self {
        let link = data::link(cx).clone();
        let mut known = Self {
            live: Live::told(),
            asker: Asker::new(cx, Self::asks),
            waits: None,
            _hears: [
                data::news(cx, |known: &mut Self, news: Answer<Settings>, cx| {
                    known.live.changes(news, newer);
                    known.tells(cx);
                }),
                // Whether the agent is there.
                cx.observe(&link, |known, _, cx| known.tells(cx)),
            ],
        };
        known.live.asks();
        known.begins(cx);
        known
    }

    /// Reads them again. What is there stays in sight.
    fn asks(&mut self, cx: &mut Context<Self>) {
        self.live.asks_quietly();
        self.begins(cx);
        self.tells(cx);
    }

    fn begins(&mut self, cx: &mut Context<Self>) {
        let read = |reply| match reply {
            Reply::Settings(settings) => Some(*settings),
            _ => None,
        };
        let answer = self.asker.ask(Request::Settings, read, cx);
        self.waits = Some(cx.spawn(async move |known, cx| {
            let answer = answer.await;
            // conformance: dropped-error — the program ends
            let _ = known.update(cx, |known, cx| {
                known.waits = None;
                known.live.merges(answer, newer);
                known.tells(cx);
            });
        }));
    }

    fn tells(&self, cx: &mut Context<Self>) {
        let shown = self.shown(cx);
        settings::tell(shown, cx);
        cx.notify();
    }

    fn shown(&self, cx: &App) -> Elsewhere {
        let mut sections = None;
        let mut known = all(&self.live).reading(|settings| sections = Some(table::sections(settings)), cx);
        // Without values the window shows none of the rows.
        let sections = sections.unwrap_or_else(|| table::sections(&Settings::default()));
        let sections = sections.unwrap_or_else(|why| {
            known = Reading::default();
            known.troubled(Trouble::Never(why.into()));
            Vec::new()
        });
        Elsewhere { sections, known }
    }
}

#[cfg(test)]
mod tests;
