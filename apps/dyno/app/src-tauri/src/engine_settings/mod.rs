//! The agent's settings in the settings window: it draws a row for each one of the [`table`], and this keeps them current and saves what
//! the person changes.

mod doing;
mod helper;
mod items;
mod online;
mod plugins;
mod press;
mod table;
mod tool;

use crate::data::{self, all, Answer, Asker, Live, Outcome};
use crate::dto::ErrorCode;
use crate::pages::saved;
use crate::pages::trouble::said;
use dyno_core::protocol::{Reply, Request};
use dyno_core::settings::Settings;
use dyno_core::widgets::popover_values::SettingsSection;
use gpui::{App, AppContext, Context, Entity, Global, Subscription, Task};
use paddock_desktop::dialogs::{self, Choice, Question};
use paddock_desktop::settings::{self, Elsewhere, Refused};
use paddock_desktop::state::{Reading, Trouble};
use paddock_desktop::windows;
use serde_json::{Map, Value};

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
    items::start(cx);
}

/// Shows the settings window, at this section when one is wanted. What the agent has is read again: another program may
/// have changed it.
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
    let known = cx.global::<This>().0.clone();
    let Some(seen) = known.read(cx).seen(section, cx) else {
        return Task::ready(Err(Refused::Now("Dyno doesn't know its settings yet.".into())));
    };
    let asked = table::loses(section, &seen, &values).map(|question| asks_first(question, cx));
    // The program may end first.
    let (known, section) = (known.downgrade(), section.to_owned());
    cx.spawn(async move |cx| {
        if let Some(asked) = asked {
            match asked.await {
                Ok(Some(_)) => {}
                Ok(None) => return Err(Refused::Kept),
                Err(e) => return Err(Refused::Now(e.to_string())),
            }
        }
        let (at, wanted) = (section.clone(), values.clone());
        let elsewhere = move |now: &Settings| table::changed_elsewhere(now, &at, &seen, &wanted);
        let change = move |settings: &mut Settings| table::change(settings, &section, &values);
        let outcome = cx.update(|cx| saved::change_seen(elsewhere, change, cx)).await;
        let Some(e) = outcome.problem() else {
            gpui::if_there(known.update(cx, |known, cx| known.takes(outcome, cx)));
            return Ok(());
        };
        let refused = match e.code {
            ErrorCode::BadRequest => return Err(Refused::Value(e.message.clone())),
            ErrorCode::Stale => Refused::Now(e.message.clone()),
            _ => Refused::Now(said(e)),
        };
        let was_changed = e.code == ErrorCode::Stale;
        let read = known.update(cx, |known, cx| {
            // Another program changed it, or the change was made and only the answer is missing.
            known.asks(cx);
            known.waits.take_if(|_| was_changed)
        });
        // The row shows what holds beside the reason. An agent that gave no answer isn't waited for once more.
        // conformance: dropped-error — the program ends
        if let Ok(Some(read)) = read {
            read.await;
        }
        Err(refused)
    })
}

/// History that is deleted can't be brought back.
fn asks_first((title, message): (String, String), cx: &mut App) -> Task<Result<Option<&'static str>, dialogs::NotAsked>> {
    let Some(window) = windows::get("settings", cx) else {
        return Task::ready(Err(dialogs::NotAsked::NoParent));
    };
    let question = Question {
        title: title.into(),
        message: message.into(),
        choices: vec![Choice::new("delete-older", "Delete older").destroys()],
    };
    dialogs::ask(window, question, cx)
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

    /// What the agent has after a change.
    fn takes(&mut self, outcome: Outcome<Settings>, cx: &mut Context<Self>) {
        if self.live.takes(outcome, newer).is_none() {
            // Another agent has them now, or nothing was known of them.
            self.asks(cx);
        }
        self.tells(cx);
    }

    fn begins(&mut self, cx: &mut Context<Self>) {
        let read = |reply| match reply {
            Reply::Settings(settings) => Some(*settings),
            _ => None,
        };
        // Planted: a later question is slow on its way to the agent.
        let late = self.live.last_known().is_some().then(|| {
            data::beside(cx, || {
                std::thread::sleep(std::time::Duration::from_secs(1));
                Ok(())
            })
        });
        self.waits = Some(cx.spawn(async move |known, cx| {
            if let Some(late) = late {
                let _ = late.await;
            }
            let Ok(answer) = known.update(cx, |known, cx| known.asker.ask(Request::Settings, read, cx)) else {
                return;
            };
            let answer = answer.await;
            // conformance: dropped-error — the program ends
            let _ = known.update(cx, |known, cx| known.came(answer, cx));
        }));
    }

    /// The answer to the question that waited.
    fn came(&mut self, answer: Answer<Settings>, cx: &mut Context<Self>) {
        self.waits = None;
        self.live.merges(answer, newer);
        self.tells(cx);
    }

    fn tells(&self, cx: &mut Context<Self>) {
        let shown = self.shown(cx);
        settings::tell(shown, cx);
        cx.notify();
    }

    /// The values of a section as the window shows them. `None`: it shows none.
    fn seen(&self, section: &str, cx: &App) -> Option<Map<String, Value>> {
        let shown = self.shown(cx);
        shown.known.last()?;
        let shown = shown.sections.into_iter().find(|s| s.section.id == section)?;
        shown.values.as_object().cloned()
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
mod helper_tests;
#[cfg(test)]
pub(crate) mod tests;
