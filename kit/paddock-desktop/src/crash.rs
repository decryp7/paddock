//! The start after a run that stopped because of a fault in the program: the person chooses how to go on before anything else opens. What
//! made it stop may stop it again at the same place, and then nobody would get as far as a question that comes later.
//!
//! The record of the fault is `paddock-log`'s, and what follows from it is `paddock-startup`'s. A run that ended without such a record, because
//! the computer went off or the system ended it, is in the log only.

use crate::app::{Program, Spec};
use crate::frame::{Frame, window_options};
use crate::system::System;
use crate::windows::{self, Showing};
use futures::channel::oneshot;
use gpui::button::{Button, Kind};
use gpui::text::{heard, t};
use gpui::theme::Theme;
use gpui::{
    App, AppContext, AsyncApp, Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Pixels, Render, Result, SharedString,
    Size, Styled, Window, WindowBounds, div, px, size,
};

/// The name of its window.
pub const NAME: &str = "after-crash";
const SIZE: Size<Pixels> = size(px(520.0), px(220.0));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Usual,
    Safe,
}

/// Gives the program as the person wants it after a fault, and at once when there was none. `None`: the person closed the question, so the
/// program ends, and the next start asks again.
pub(crate) async fn settle(program: Program, spec: &Spec, system: System, cx: &mut AsyncApp) -> Result<Option<Program>> {
    let Some(safe_mode) = program.asks_after_crash() else {
        return Ok(Some(program));
    };
    let answered = cx.update(|cx| ask(spec, safe_mode, system, cx))?;
    // conformance: dropped-error — no answer means that the window went
    Ok(match answered.await.ok() {
        None => None,
        Some(Answer::Usual) => Some(program.go_on_as_usual()),
        Some(Answer::Safe) => Some(program.go_on_safely(spec, cx).await),
    })
}

fn ask(spec: &Spec, safe_mode: bool, system: System, cx: &mut App) -> Result<oneshot::Receiver<Answer>> {
    gpui::init(system.look(spec.accent, cx), cx)?;
    let (answer, answered) = oneshot::channel();
    let options = gpui::WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, SIZE, cx)),
        is_resizable: false,
        ..window_options()
    };
    let name = spec.name;
    let showing = windows::show(NAME, options, cx, move |window, cx| {
        window.set_window_title(name);
        // Enter goes on as usual.
        let main = cx.focus_handle();
        main.focus(window, cx);
        cx.new(|_| Question {
            name,
            safe_mode,
            main,
            answer: Some(answer),
        })
    });
    // A failure is in the log, and it drops the answer.
    drop(showing);
    Ok(answered)
}

/// For a picture: shows the question, whose answer nobody hears.
#[cfg(feature = "test-support")]
pub fn show(spec: &Spec, system: System, cx: &mut App) -> Result<()> {
    ask(spec, true, system, cx).map(drop)
}

/// Closes the question once the program's own window is there: without any window the program would end.
pub(crate) fn close_after(showing: Option<Showing>, cx: &mut App) {
    if windows::get(NAME, cx).is_none() {
        return;
    }
    cx.spawn(async move |cx| {
        if let Some(showing) = showing {
            // Whoever asked for the window hears when it fails.
            drop(showing.await);
        }
        cx.update(|cx| windows::close(NAME, cx));
    })
    .detach();
}

struct Question {
    name: &'static str,
    safe_mode: bool,
    main: FocusHandle,
    answer: Option<oneshot::Sender<Answer>>,
}

impl Question {
    fn button(&self, id: &'static str, kind: Kind, label: SharedString, answer: Answer, cx: &Context<Self>) -> Button {
        Button::new(id, kind, label).on_click(cx.listener(move |question, _, _, _| {
            if let Some(tell) = question.answer.take() {
                // Nobody listens only when the program ends.
                if tell.send(answer).is_err() {
                    log::debug!("nobody waits for the answer any more");
                }
            }
        }))
    }
}

impl Render for Question {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *Theme::get(cx);
        let safe = self
            .safe_mode
            .then(|| self.button("safe", Kind::Ordinary, t("crash-safe"), Answer::Safe, cx));
        let message = if self.safe_mode {
            t("crash-message")
        } else {
            t("crash-message-safe")
        };
        let text = |id, size: gpui::theme::TextSize, text: SharedString| heard(id, text).text_size(size.size).line_height(size.line);
        let title = t("crash-title").replace("{name}", self.name);
        Frame::new(self.name).child(
            div()
                .size_full()
                .p(theme.space.s6)
                .flex()
                .flex_col()
                .gap(theme.space.s2)
                .child(text("crash-title", theme.text.subtitle, title.into()).debug_selector(|| "crash-title".into()))
                .child(text("crash-message", theme.text.body, message).text_color(theme.colors.text_muted))
                .child(div().flex_grow(1.0))
                .child(
                    div().flex().justify_end().gap(theme.space.s2).children(safe).child(
                        self.button("usual", Kind::Main, t("crash-usual"), Answer::Usual, cx)
                            .track_focus(&self.main),
                    ),
                ),
        )
    }
}
