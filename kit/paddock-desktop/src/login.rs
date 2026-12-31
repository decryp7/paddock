//! Start at login, as a part of the settings.
//!
//! What the system says is the truth, because people switch it off there too: in the login items, in the Task Manager. So nothing about it
//! stands in the program's settings, and the switch shows what was read back. `paddock-service` knows how each system does it.

mod native;

pub(crate) use native::starts_again;
pub use native::{Native, is_appimage};

use crate::settings::store::{SectionOwner, SettingsSection};
use crate::settings::{self, Part};
use gpui::button::{Button, Kind};
use gpui::component::Disableable;
use gpui::component::switch::Switch;
use gpui::prelude::FluentBuilder;
use gpui::text::{heard, t};
use gpui::theme::Theme;
use gpui::{App, AppContext, Context, Global, IntoElement, ParentElement, Render, SharedString, Styled, Window, div, px};
use std::sync::{Arc, Mutex, PoisonError};

/// The section of the settings that [`start`] fills.
pub const SECTION: &str = paddock_service::status::LOGIN_SECTION;

/// Whether the system starts the program when the person logs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// It does.
    On,
    /// It doesn't.
    Off,
    /// It will, once the person allows it in the system's settings.
    Waits,
    /// It doesn't, because the person switched it off in the system's own list (Windows). Only that list switches it on again.
    SwitchedOff,
}

/// The program's entry with the system. All of it may take a while and runs off the windows' thread. The errors are said to the person.
pub trait Item: Send + 'static {
    /// How it is now. An error says why that isn't known.
    fn state(&mut self) -> Result<State, String>;
    /// Makes the entry or takes it away. Both may be done twice.
    fn set(&mut self, on: bool) -> Result<(), String>;
    /// Shows where the person allows it.
    fn open_system_settings(&mut self) {}
}

/// The section for the program's settings. It holds no value of its own.
pub fn section() -> SettingsSection {
    SettingsSection::new(SECTION, t("login-title"), SectionOwner::Shell).describe(t("login-about"))
}

type Shared = Arc<Mutex<dyn Item>>;

struct Known(Shared);

impl Global for Known {}

/// Something else than the switch has changed the entry.
pub(crate) fn look_again(cx: &mut App) {
    if cx.has_global::<Known>() {
        cx.global_mut::<Known>();
    }
}

/// Takes the entry away, for the removal of the program. `None`: the program has no such entry.
pub(crate) fn take_away(cx: &App) -> Option<impl Fn() -> Result<(), String> + Send + Sync + 'static> {
    let item = cx.try_global::<Known>()?.0.clone();
    Some(move || item.lock().unwrap_or_else(PoisonError::into_inner).set(false))
}

/// Puts the switch into the [`section`], which the settings must have.
pub fn start(name: impl Into<SharedString>, item: impl Item, cx: &mut App) {
    let (name, item): (SharedString, Shared) = (name.into(), Arc::new(Mutex::new(item)));
    cx.set_global(Known(item.clone()));
    settings::add_part(SECTION, t("login-words"), cx, move |window, cx| {
        let (name, item) = (name.clone(), item.clone());
        cx.new(|cx| {
            // The person comes back from the system's settings.
            cx.observe_window_activation(window, |switch: &mut LoginSwitch, window, cx| {
                if window.is_window_active() {
                    switch.ask(None, cx);
                }
            })
            .detach();
            cx.observe_global::<Known>(|switch: &mut LoginSwitch, cx| switch.ask(None, cx))
                .detach();
            let mut switch = LoginSwitch {
                name,
                item,
                seen: None,
                wrong: None,
                busy: false,
                again: false,
            };
            switch.ask(None, cx);
            switch
        })
    });
}

struct LoginSwitch {
    name: SharedString,
    item: Shared,
    /// What the system said last.
    seen: Option<Result<State, SharedString>>,
    /// Why the last change was not made.
    wrong: Option<SharedString>,
    busy: bool,
    /// It may be another one than the answer that is on its way.
    again: bool,
}

impl LoginSwitch {
    /// Changes it if `to` says so, and reads how it is then.
    fn ask(&mut self, to: Option<bool>, cx: &mut Context<Self>) {
        if self.busy {
            self.again |= to.is_none();
            return;
        }
        self.busy = true;
        let item = self.item.clone();
        let work = cx.background_spawn(async move {
            let mut item = item.lock().unwrap_or_else(PoisonError::into_inner);
            let done = to.map_or(Ok(()), |on| item.set(on));
            (done, item.state())
        });
        cx.spawn(async move |switch, cx| {
            let (done, seen) = work.await;
            for why in [done.as_ref().err(), seen.as_ref().err()].into_iter().flatten() {
                log::error!("start at login: {why}");
            }
            let told = switch.update(cx, |switch, cx| {
                let refused = |on: bool| matches!((on, &seen), (true, Ok(State::Off)) | (false, Ok(State::On)));
                match (done, to) {
                    (Err(why), _) => switch.wrong = Some(why.into()),
                    (Ok(()), Some(on)) if refused(on) => switch.wrong = Some(t("login-not-taken")),
                    (Ok(()), Some(_)) => switch.wrong = None,
                    (Ok(()), None) => {}
                }
                switch.seen = Some(seen.map_err(Into::into));
                switch.busy = false;
                cx.notify();
                if std::mem::take(&mut switch.again) {
                    switch.ask(None, cx);
                }
            });
            if told.is_err() {
                log::debug!("the settings closed before the system answered");
            }
        })
        .detach();
        cx.notify();
    }
}

impl Part for LoginSwitch {}

impl Render for LoginSwitch {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = *Theme::get(cx);
        let (quiet, bad) = (look.colors.text_muted, look.colors.danger);
        let label = t("login-switch").replace("{name}", &self.name);
        let below = |id, text: SharedString, color| heard(id, text).text_size(look.text.label.size).text_color(color);
        let state = self.seen.clone();
        // conformance: dropped-error — the text below the switch says why it is not known
        let unknown = matches!(state, None | Some(Err(_)));
        let switch = Switch::new("login-switch")
            // conformance: dropped-error — the text below the switch says why it is not known
            .checked(matches!(state, Some(Ok(State::On | State::Waits))))
            .disabled(self.busy || unknown)
            .accessibility_label(label.clone())
            .on_change(cx.listener(|switch, on: &bool, _, cx| switch.ask(Some(*on), cx)));
        let system = self.item.clone();
        let allow = move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            let system = system.clone();
            cx.background_spawn(async move {
                system.lock().unwrap_or_else(PoisonError::into_inner).open_system_settings();
            })
            .detach();
        };
        let said = div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .items_start()
            .gap(look.space.s1)
            .child(label)
            .map(|d| match state {
                None => d.child(below("login-asking", t("login-asking"), quiet)),
                Some(Ok(State::On | State::Off)) => d.child(below("login-tray", t("login-tray"), quiet)),
                Some(Ok(State::SwitchedOff)) => d.child(below("login-switched-off", t("login-switched-off"), quiet)),
                Some(Ok(State::Waits)) => d
                    .child(below("login-waits", t("login-waits"), quiet))
                    .child(Button::new("login-allow", Kind::Ordinary, t("login-allow")).on_click(allow)),
                Some(Err(why)) => d
                    .child(below("login-unknown", t("login-unknown"), bad))
                    .child(below("login-why", why, quiet))
                    .child(
                        Button::new("login-again", Kind::Ordinary, t("login-again"))
                            .off(self.busy)
                            .on_click(cx.listener(|switch, _, _, cx| switch.ask(None, cx))),
                    ),
            })
            .children(self.wrong.clone().map(|why| below("login-wrong", why, bad)));
        div().flex().items_center().gap(look.space.s4).child(said).child(switch)
    }
}

/// An entry in memory, for tests. Clones are the same entry.
#[cfg(feature = "test-support")]
#[derive(Clone)]
pub struct Memory(Arc<Mutex<Remembered>>);

/// What [`Memory`] answers.
#[cfg(feature = "test-support")]
pub struct Remembered {
    /// How the entry is.
    pub state: Result<State, String>,
    /// A change is refused with this reason.
    pub refused: Option<String>,
    /// What the state is after the entry was made.
    pub made: State,
    /// How often the system's settings were opened.
    pub opened: usize,
    /// How often it was asked for its state.
    pub asked: usize,
}

#[cfg(feature = "test-support")]
impl Default for Memory {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(Remembered {
            state: Ok(State::Off),
            refused: None,
            made: State::On,
            opened: 0,
            asked: 0,
        })))
    }
}

#[cfg(feature = "test-support")]
impl Memory {
    /// What it answers from now on.
    pub fn now(&self) -> std::sync::MutexGuard<'_, Remembered> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(feature = "test-support")]
impl Item for Memory {
    fn state(&mut self) -> Result<State, String> {
        let mut now = self.now();
        now.asked += 1;
        now.state.clone()
    }

    fn set(&mut self, on: bool) -> Result<(), String> {
        let mut now = self.now();
        if let Some(why) = &now.refused {
            return Err(why.clone());
        }
        now.state = Ok(if on { now.made } else { State::Off });
        Ok(())
    }

    fn open_system_settings(&mut self) {
        self.now().opened += 1;
    }
}

#[cfg(all(test, feature = "test-support"))]
mod tests {
    use super::*;

    /// The answer that is on its way may be older than the change.
    #[gpui::test]
    fn a_change_during_a_question_is_asked_for_again(cx: &mut gpui::TestAppContext) {
        let entry = Memory::default();
        let switch = cx.new(|_| LoginSwitch {
            name: "Demo".into(),
            item: Arc::new(Mutex::new(entry.clone())),
            seen: None,
            wrong: None,
            busy: false,
            again: false,
        });
        switch.update(cx, |switch, cx| {
            switch.ask(None, cx);
            switch.ask(None, cx);
            switch.ask(None, cx);
        });
        cx.run_until_parked();
        assert_eq!(entry.now().asked, 2);
    }
}
