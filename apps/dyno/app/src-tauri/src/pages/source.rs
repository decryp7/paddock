//! From whom a reading came: nothing for one of Dyno's own, else words, and the button for what can be done about it.

use super::parts::{row, said, text};
use dyno_core::read_via::{NextStep, ReadVia};
use gpui::button::{Button, Kind};
use gpui::theme::Theme;
use gpui::{px, AnyElement, App, InteractiveElement, IntoElement, ParentElement, SharedString, Styled};
use paddock_desktop::settings;

/// The part of the settings with the administrator helper.
const HELPER: &str = "helper";

/// What a button does about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    TurnOn,
    Update,
    Repair,
    Again,
}

impl Step {
    fn of(next: &NextStep, missing: bool) -> Option<Self> {
        match next {
            NextStep::UpdateHelper => Some(Self::Update),
            NextStep::OpenSettings(section) if section == HELPER => Some(if missing { Self::TurnOn } else { Self::Repair }),
            NextStep::Retry => Some(Self::Again),
            NextStep::OpenSettings(_) | NextStep::UpdateApp | NextStep::ShowLog | NextStep::None { .. } => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::TurnOn => "Turn on administrator readings",
            Self::Update => "Update the helper",
            Self::Repair => "Open helper settings",
            Self::Again => "Try again",
        }
    }
}

#[derive(Debug, PartialEq)]
enum Says<'a> {
    Nothing,
    ByHelper,
    Words(&'a str, Option<Step>),
}

/// `hint`: what the helper would add to a reading of Dyno's own.
fn says<'a>(via: &'a ReadVia, hint: Option<&'a str>) -> Says<'a> {
    match via {
        ReadVia::Local => hint.filter(|h| !h.is_empty()).map_or(Says::Nothing, |h| Says::Words(h, None)),
        ReadVia::Helper => Says::ByHelper,
        ReadVia::NeedsHelper { reason, next } => Says::Words(reason, Step::of(next, true)),
        ReadVia::Unavailable { reason, next } => Says::Words(reason, next.as_ref().and_then(|n| Step::of(n, false))),
    }
}

/// The line, when there is something to say. `again` reads once more.
pub(crate) fn source(
    id: &'static str,
    via: &ReadVia,
    hint: Option<&str>,
    again: impl Fn(&mut App) + 'static,
    cx: &App,
) -> Option<AnyElement> {
    let t = Theme::get(cx);
    let (words, step) = match says(via, hint) {
        Says::Nothing => return None,
        Says::ByHelper => {
            let chip = text(t.text.label)
                .debug_selector(move || format!("{id}-helper"))
                .px(t.space.s2)
                .rounded(t.radius.pill)
                .border_1()
                .border_color(t.colors.border_strong)
                .text_color(t.colors.text_muted)
                .child("Read by the administrator helper");
            return Some(row(px(0.0)).flex_none().child(chip).into_any_element());
        }
        Says::Words(words, step) => (words, step),
    };
    let button = step.map(|step| {
        let id = SharedString::from(format!("{id}-step"));
        Button::new(id, Kind::Ordinary, step.label()).on_click(move |_, _, cx| match step {
            Step::Again => again(cx),
            Step::TurnOn | Step::Update | Step::Repair => drop(settings::show_at(HELPER, cx)),
        })
    });
    let line = row(t.space.s2)
        .flex_none()
        .flex_wrap()
        .child(said(t.text.body, words.to_owned()).min_w(px(0.0)).text_color(t.colors.text_muted));
    Some(line.children(button).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_source_says_what_helps() {
        let helper = || NextStep::OpenSettings("helper".into());
        let unavailable = |next| ReadVia::Unavailable {
            reason: "Why.".into(),
            next,
        };
        let none = NextStep::None { why: "x".into() };
        for (via, hint, wanted) in [
            (ReadVia::Local, None, Says::Nothing),
            (ReadVia::Local, Some(""), Says::Nothing),
            (ReadVia::Local, Some("More comes."), Says::Words("More comes.", None)),
            (ReadVia::Helper, Some("More comes."), Says::ByHelper),
            (ReadVia::needs_admin("why"), None, Says::Words("Why.", Some(Step::TurnOn))),
            (ReadVia::needs_update("why"), None, Says::Words("Why.", Some(Step::Update))),
            (ReadVia::retry("why"), None, Says::Words("Why.", Some(Step::Again))),
            (unavailable(Some(helper())), None, Says::Words("Why.", Some(Step::Repair))),
            (unavailable(Some(none)), None, Says::Words("Why.", None)),
            (unavailable(None), None, Says::Words("Why.", None)),
        ] {
            assert_eq!(says(&via, hint), wanted, "{via:?}");
        }
    }
}
