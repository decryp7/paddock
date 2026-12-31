use super::{buttons, close, quiet};
use crate::data::{self, Asker, Live, Shows};
use crate::pages::parts::{column, note, row, said, text, Tone};
use crate::pages::source::source;
use crate::pages::words;
use dyno_core::process::LockerList;
use dyno_core::protocol::{Reply, Request};
use gpui::button::{Button, Kind};
use gpui::component::input::InputState;
use gpui::field::Field;
use gpui::font::MONO;
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{
    div, px, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, Task, Window,
};
use paddock_desktop::dialogs::Confirm;

pub(super) struct Lockers {
    path: Entity<InputState>,
    /// What was looked for. Another path in the field is another question.
    about: Option<String>,
    found: Live<LockerList>,
    asker: Asker,
    asks: Option<Task<()>>,
    _typed: Subscription,
}

/// What stays unknown beside the programs that were found.
fn left_out(found: &LockerList, region: &Region) -> Vec<String> {
    let not_listed = match found.not_listed {
        0 => None,
        1 => Some("1 more program of other accounts holds it and is not listed.".into()),
        n => {
            let n = words::count(n.into(), "more program", "more programs", region);
            Some(format!("{n} of other accounts hold it and are not listed."))
        }
    };
    let cut = found
        .truncated
        .then(|| "The search stopped at its limit, so more programs may hold it.".into());
    let unseen = match found.out_of_sight {
        0 => None,
        1 => Some("1 process of another account is out of Dyno's sight and may hold it too.".into()),
        n => {
            let n = words::count(n.into(), "process", "processes", region);
            Some(format!("{n} of other accounts are out of Dyno's sight and may hold it too."))
        }
    };
    not_listed.into_iter().chain(unseen).chain(cut).collect()
}

impl Lockers {
    pub fn new(window: &mut Window, cx: &mut App) -> Entity<Self> {
        let path = cx.new(|cx| InputState::new(window, cx));
        path.update(cx, |path, cx| path.focus(window, cx));
        cx.new(|cx| Self {
            _typed: cx.observe(&path, |_, _, cx| cx.notify()),
            path,
            about: None,
            found: Live::default(),
            asker: Asker::new(cx, Self::ask),
            asks: None,
        })
    }

    fn wanted(&self, cx: &App) -> Option<String> {
        let path = self.path.read(cx).value().trim().to_owned();
        (!path.is_empty() && self.asks.is_none()).then_some(path)
    }

    fn find(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.wanted(cx) else { return };
        self.about = Some(path);
        self.found.forgets();
        self.ask(cx);
    }

    /// Looks for the same path once more.
    fn again(&mut self, cx: &mut Context<Self>) {
        // A new connection asks for everything.
        if data::standing(cx).away().is_some() {
            return data::again(cx);
        }
        self.ask(cx);
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.about.clone() else { return };
        self.found.asks();
        let read = |reply| match reply {
            Reply::Lockers(found) => Some(found),
            _ => None,
        };
        let answer = self.asker.ask(Request::Lockers { path }, read, cx);
        self.asks = Some(cx.spawn(async move |view, cx| {
            let answer = answer.await;
            // A dialog that was closed needs no answer.
            gpui::if_there(view.update(cx, |view, cx| {
                view.asks = None;
                view.found.came(answer);
                cx.notify();
            }));
        }));
        cx.notify();
    }

    fn results(found: &LockerList, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = *Theme::get(cx);
        let left_out = left_out(found, Region::get(cx));
        let nothing = found.lockers.is_empty() && left_out.is_empty();
        let again = {
            let view = cx.weak_entity();
            // A dialog that was closed has nothing to read again.
            move |cx: &mut App| gpui::if_there(view.update(cx, |view, cx| view.again(cx)))
        };
        let from = found
            .lockers
            .first()
            .and_then(|l| source("lockers-source", &l.via, None, again, cx));
        let programs = found.lockers.iter().map(|l| {
            column(px(0.0))
                .flex_none()
                .px(t.space.s3)
                .py(t.space.s2)
                .rounded(t.radius.control)
                .border_1()
                .border_color(t.colors.hairline)
                .child(said(t.text.body, format!("{} (PID {})", l.name, l.process.pid)).font_weight(FontWeight::MEDIUM))
                .child(
                    text(t.text.label)
                        .text_color(t.colors.text_muted)
                        .child(l.kind.clone().unwrap_or_else(|| "Holds it open".into())),
                )
        });
        let programs = (!found.lockers.is_empty()).then(|| {
            column(t.space.s1)
                .id("lockers-found")
                .debug_selector(|| "lockers-found".into())
                .max_h(px(280.0))
                .overflow_y_scroll()
                .children(programs)
        });
        column(t.space.s2)
            .children(nothing.then(|| note("lockers-none", Tone::Good, "Nothing had it open when Dyno looked.", cx)))
            .children(from)
            .children(left_out.into_iter().map(|line| quiet(line, cx)))
            .children(programs)
    }
}

impl Render for Lockers {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cx = &*cx;
        let t = *Theme::get(cx);
        let find = Button::new("lockers-find", Kind::Main, "Find").off(self.wanted(cx).is_none());
        let shown = match (&self.about, self.found.shows(&data::standing(cx))) {
            (None, _) => quiet("Enter a path and choose Find.", cx).into_any_element(),
            (Some(_), Shows::Waiting) => quiet("Looking...", cx).into_any_element(),
            (Some(path), _) => {
                let again = cx.listener(|view, _, _, cx| view.again(cx));
                column(t.space.s2)
                    .child(said(t.text.label, path.clone()).font_family(MONO))
                    .child(self.found.draw_or("lockers", again, |found| Self::results(found, cx), cx))
                    .into_any_element()
            }
        };
        column(t.space.s3)
            .on_action(cx.listener(|view, _: &Confirm, _, cx| view.find(cx)))
            .child(quiet("Find the programs that hold a file or folder open.", cx))
            .child(
                row(t.space.s2)
                    .items_end()
                    .child(
                        div()
                            .flex_1()
                            .child(Field::text("lockers-path", "Path of the file or folder", &self.path, cx).on(t.colors.bg)),
                    )
                    .child(find.on_click(cx.listener(|view, _, _, cx| view.find(cx)))),
            )
            .child(shown)
            .child(buttons(cx).child(close("lockers-close", "Close")))
    }
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn what_is_left_out_is_said() {
        let region = Region::new("en-GB").unwrap();
        let seen = |not_listed, truncated, out_of_sight| {
            left_out(
                &LockerList {
                    not_listed,
                    truncated,
                    out_of_sight,
                    ..Default::default()
                },
                &region,
            )
        };
        let of = |not_listed, truncated| seen(not_listed, truncated, 0);
        assert!(of(0, false).is_empty());
        assert_eq!(of(1, false), ["1 more program of other accounts holds it and is not listed."]);
        assert_eq!(
            of(3, true),
            [
                "3\u{a0}more programs of other accounts hold it and are not listed.",
                "The search stopped at its limit, so more programs may hold it."
            ]
        );
        assert_eq!(
            seen(0, false, 1),
            ["1 process of another account is out of Dyno's sight and may hold it too."]
        );
        assert_eq!(
            seen(0, false, 40),
            ["40\u{a0}processes of other accounts are out of Dyno's sight and may hold it too."]
        );
    }
}
