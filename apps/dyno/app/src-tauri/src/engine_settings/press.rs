//! A button in the settings that has the agent do one short thing, and says below it how that went.

use crate::data;
use crate::pages::parts::{column, note, said, Tone};
use crate::pages::trouble::said as why;
use dyno_core::ip_lookup::TEST_ADDRESS;
use dyno_core::protocol::Request;
use gpui::button::{Button, Kind};
use gpui::theme::Theme;
use gpui::{App, AppContext, Context, IntoElement, ParentElement, Render, SharedString, Styled, Task, Window};
use paddock_desktop::dialogs::{self, Choice, Question};
use paddock_desktop::settings::{self, Part};

/// What a button does.
struct Does {
    section: &'static str,
    id: &'static str,
    label: &'static str,
    /// What stands above it.
    about: &'static str,
    request: fn() -> Request,
    /// What is asked first, because it can't be taken back.
    question: Option<(&'static str, &'static str)>,
    /// What is said when it worked. Not of what the person sees anyway.
    done: Option<&'static str>,
}

const ALL: [Does; 2] = [
    Does {
        section: "ip-lookup",
        id: "test-lookup",
        label: "Test with 8.8.8.8",
        about: "Opens the saved address in your browser, with 8.8.8.8 in it.",
        request: || Request::LookupIp {
            ip: TEST_ADDRESS.into(),
            template: None,
        },
        question: None,
        done: None,
    },
    Does {
        section: "disk-map",
        id: "forget-maps",
        label: "Forget saved maps",
        about: "Deletes the saved maps. The next scan is kept again if saving is on.",
        request: || Request::ForgetSavedDiskMaps,
        question: Some((
            "Forget the saved disk maps?",
            "The disk map has to scan each drive again before it shows something. The files on your drives stay as they are.",
        )),
        done: Some("The saved disk maps are forgotten."),
    },
];

struct Press {
    does: &'static Does,
    waits: Option<Task<()>>,
    ended: Option<(Tone, SharedString)>,
}

pub(super) fn start(cx: &mut App) {
    for does in &ALL {
        settings::add_part(does.section, format!("{} {}", does.label, does.about), cx, move |_, cx| {
            cx.new(|_| Press {
                does,
                waits: None,
                ended: None,
            })
        });
    }
}

impl Part for Press {}

impl Press {
    fn pressed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let does = self.does;
        let asked = does.question.map(|(title, message)| {
            let question = Question {
                title: title.into(),
                message: message.into(),
                choices: vec![Choice::new(does.id, does.label).destroys()],
            };
            dialogs::ask(window.window_handle(), question, cx)
        });
        self.ended = None;
        self.waits = Some(cx.spawn(async move |press, cx| {
            let ended = match asked {
                Some(asked) => match asked.await {
                    Ok(Some(_)) => None,
                    Ok(None) => Some(None),
                    Err(e) => Some(Some((Tone::Danger, e.to_string().into()))),
                },
                None => None,
            };
            let ended = match ended {
                Some(ended) => ended,
                None => {
                    let outcome = cx.update(|cx| data::act((does.request)(), data::done, cx)).await;
                    match outcome.problem() {
                        Some(e) => Some((Tone::Danger, why(e).into())),
                        None => does.done.map(|done| (Tone::Good, done.into())),
                    }
                }
            };
            // conformance: dropped-error — the settings are closed
            let _ = press.update(cx, |press, cx| {
                (press.waits, press.ended) = (None, ended);
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for Press {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (t, does) = (Theme::get(cx), self.does);
        let click = cx.listener(|press, _, window, cx| press.pressed(window, cx));
        let button = Button::new(does.id, Kind::Ordinary, does.label)
            .off(self.waits.is_some())
            .on_click(click);
        let ended = self.ended.clone().map(|(tone, words)| note("press-ended", tone, words, cx));
        column(t.space.s2)
            .items_start()
            .child(said(t.text.body, does.about).text_color(t.colors.text_muted))
            .child(button)
            .children(ended)
    }
}
