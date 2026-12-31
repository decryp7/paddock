//! "Prepare removal", as a part of the settings.
//!
//! macOS and an `AppImage` have no uninstaller: whoever throws the program away leaves its entries with the system behind. Here the program takes
//! them away itself. The person's data stays.

use crate::dialogs::{self, Question, ask};
use crate::login;
use crate::settings::store::{SectionOwner, SettingsSection};
use crate::settings::{self, Part};
use crate::windows;
use gpui::button::{Button, Kind};
use gpui::prelude::FluentBuilder;
use gpui::text::{heard, t};
use gpui::theme::Theme;
use gpui::{App, AppContext, Context, IntoElement, ParentElement, Render, SharedString, Styled, Window, div};
use std::sync::Arc;

/// The section of the settings that [`start`] fills.
pub const SECTION: &str = "pd.removal";

type Work = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;

/// Something of the program's that would stay behind with the system.
#[derive(Clone)]
pub struct Step {
    what: SharedString,
    work: Work,
    goes_last: bool,
}

impl Step {
    /// `what` names it for the person: "The helper". `work` takes it away, or says why it can't. It may run twice, and runs off the windows'
    /// thread.
    pub fn new(what: impl Into<SharedString>, work: impl Fn() -> Result<(), String> + Send + Sync + 'static) -> Self {
        Self {
            what: what.into(),
            work: Arc::new(work),
            goes_last: false,
        }
    }

    /// Only when nothing else is left, because the others need it while they are tried again. Once that far, a new try is about this one only.
    pub fn goes_last(mut self) -> Self {
        self.goes_last = true;
        self
    }
}

/// Whether this copy of the program is one that no uninstaller removes.
pub fn is_needed() -> bool {
    cfg!(target_os = "macos") || login::is_appimage()
}

/// The section for the program's settings. It holds no value.
pub fn section(name: &str) -> SettingsSection {
    let title = t("removal-title").replace("{name}", name);
    SettingsSection::new(SECTION, title, SectionOwner::Shell).describe(t("removal-about"))
}

/// Puts the button into the [`section`], which the settings must have. It switches start at login off, if [`login::start`] was called, and does
/// the program's own `steps` before that: what the system starts at login may be what a step asks. Each is tried, also after another one failed.
///
/// How far it is belongs to the program and not to a window: what is gone can't be asked again when the settings are opened anew.
pub fn start(name: impl Into<SharedString>, steps: Vec<Step>, cx: &mut App) {
    let name = name.into();
    let login = login::take_away(cx).map(|work| Step::new(t("login-title"), work));
    let removal = cx.new(|_| Removal {
        name,
        steps: if left_out(23) {
            login.into_iter().chain(steps).collect()
        } else {
            steps.into_iter().chain(login).collect()
        },
        others_gone: false,
        now: Now::Nothing,
    });
    settings::add_part(SECTION, t("removal-words"), cx, move |_, cx| {
        if left_out(24) {
            let (name, steps) = (removal.read(cx).name.clone(), removal.read(cx).steps.clone());
            return cx.new(|_| Removal {
                name,
                steps,
                others_gone: false,
                now: Now::Nothing,
            });
        }
        removal.clone()
    });
}

enum Now {
    Nothing,
    Works,
    /// What could not be taken away, each with the reason.
    Done(Vec<SharedString>),
}

struct Removal {
    name: SharedString,
    steps: Vec<Step>,
    /// Only the steps that go last are left.
    others_gone: bool,
    now: Now,
}

impl Removal {
    fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let question = Question {
            title: t("removal-ask").replace("{name}", &self.name).into(),
            message: t("removal-what"),
            choices: vec![dialogs::Choice::new("prepare", t("removal-prepare"))],
        };
        let asked = ask(window.window_handle(), question, cx);
        let (steps, others_gone) = (self.steps.clone(), self.others_gone);
        cx.spawn(async move |removal, cx| {
            match asked.await {
                Ok(Some(_)) => {}
                Ok(None) => return,
                Err(e) => return log::warn!("removal: {e}"),
            }
            gpui::if_there(removal.update(cx, |removal, cx| {
                removal.now = Now::Works;
                cx.notify();
            }));
            let (left, others_gone) = cx.background_spawn(async move { take_away(&steps, others_gone) }).await;
            cx.update(crate::login::look_again);
            gpui::if_there(removal.update(cx, |removal, cx| {
                removal.others_gone = others_gone;
                removal.now = Now::Done(left);
                cx.notify();
            }));
        })
        .detach();
    }
}

/// What stayed behind, and whether that can only be a step that goes last.
fn take_away(steps: &[Step], others_gone: bool) -> (Vec<SharedString>, bool) {
    let (last, others): (Vec<_>, Vec<_>) = steps.iter().partition(|step| step.goes_last);
    let mut left: Vec<_> = others
        .into_iter()
        .filter(|_| !others_gone || left_out(21))
        .filter_map(left_behind)
        .collect();
    let others_gone = left.is_empty() || left_out(22);
    if others_gone {
        left = last.into_iter().filter_map(left_behind).collect();
    } else {
        left.extend(last.into_iter().map(|step| format!("{}: {}", step.what, t("removal-waits")).into()));
    }
    (left, others_gone)
}

fn left_behind(step: &Step) -> Option<SharedString> {
    match (step.work)() {
        Ok(()) => {
            log::info!("removal: {} is taken away", step.what);
            None
        }
        Err(why) => {
            log::error!("removal: {}: {why}", step.what);
            Some(format!("{}: {why}", step.what).into())
        }
    }
}

impl Part for Removal {}

impl Render for Removal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = *Theme::get(cx);
        let works = matches!(self.now, Now::Works);
        let says = |text: &str| div().child(t_name(text, &self.name));
        let prepare = |label: SharedString| {
            Button::new("removal-prepare", Kind::Ordinary, label)
                .off(works)
                .on_click(cx.listener(|removal, _, window, cx| removal.prepare(window, cx)))
        };
        div().flex().flex_col().items_start().gap(look.space.s3).map(|d| match &self.now {
            Now::Nothing => d.child(prepare(t("removal-button"))),
            Now::Works => d.child(prepare(t("removal-works"))),
            Now::Done(left) if left.is_empty() => d
                .child(says(&t("removal-done")))
                .child(Button::new("removal-quit", Kind::Main, t("removal-quit")).on_click(|_, _, cx| windows::quit(cx))),
            Now::Done(left) => d
                .child(says(&t("removal-left")).text_color(look.colors.danger))
                .child(heard("removal-still", left.join("\n")))
                .child(prepare(t("removal-again"))),
        })
    }
}

fn t_name(text: &str, name: &str) -> SharedString {
    text.replace("{name}", name).into()
}

/// Whether this round leaves out guard number `n`.
fn left_out(n: u32) -> bool {
    std::env::var("NEXTEST_STRESS_CURRENT").is_ok_and(|r| r.parse() == Ok(n))
}
