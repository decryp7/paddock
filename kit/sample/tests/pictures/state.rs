//! What stands in the place of something that isn't there, each kind in a card.

use super::is_as_stored;
use gpui::button::{Button, Kind};
use gpui::test_support::pictures::{Meant, NotMeasured, Studio};
use gpui::theme::{Accent, Contrast, Look, Scheme, Theme};
use gpui::{AppContext, Context, Div, IntoElement, ParentElement, Render, Styled, Window, div, px};
use jiff::civil::date;
use paddock_desktop::state::{Instead, Reading, Said, Trouble, Ways};

struct States;

impl Render for States {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let at = date(2026, 12, 30).at(14, 28, 0, 0);
        let away = || Trouble::Away("The program that measures doesn't run.".into());
        let value = |text: &&'static str| div().child(*text);
        let of = |id, change: &dyn Fn(&mut Reading<&'static str>), cx: &Context<Self>| {
            let mut read = Reading::default();
            change(&mut read);
            read.draw(id, Ways::again(|_, _, _| {}).cancel(|_, _, _| {}), value, cx)
        };
        let card = |inside: gpui::AnyElement| {
            div()
                .w(px(370.0))
                .h(px(220.0))
                .p(t.density.card_padding)
                .rounded(t.radius.card)
                .border_1()
                .border_color(t.colors.hairline)
                .bg(t.colors.surface_1)
                .child(inside)
        };
        let all: Vec<Div> = vec![
            card(of("waiting", &|r| r.asks(), cx)),
            card(of(
                "stopped",
                &|r| r.troubled(Said::new("You stopped it", "").again("Try again").into()),
                cx,
            )),
            card(of(
                "gone",
                &|r| {
                    r.came("42 reports", at);
                    r.troubled(Said::new("The logs have changed since then", "").again("Run it again").into());
                },
                cx,
            )),
            card(of(
                "damaged",
                &|r| r.troubled(Said::fault("The store is damaged", "Its index can't be read. Open the log files again.").into()),
                cx,
            )),
            card(of(
                "failed",
                &|r| r.troubled(Trouble::Failed("The file is locked by another program.".into())),
                cx,
            )),
            card(of("away", &|r| r.troubled(away()), cx)),
            card(of(
                "asking",
                &|r| {
                    r.troubled(away());
                    r.asks();
                },
                cx,
            )),
            card(of(
                "old",
                &|r| {
                    r.came("42 reports", at);
                    r.troubled(away());
                },
                cx,
            )),
            card(of(
                "old-long",
                &|r| {
                    r.came("42 reports", at);
                    r.troubled(Trouble::Failed("Another program has the file open. ".repeat(20).into()));
                },
                cx,
            )),
            card(of(
                "newer",
                &|r| {
                    r.came("42 reports", at);
                    r.asks();
                },
                cx,
            )),
            card(of(
                "never",
                &|r| r.troubled(Trouble::Never("This computer has no battery.".into())),
                cx,
            )),
            card(
                Instead::nothing("nothing", "No reports yet", "A report appears here after the first run.")
                    .button(Button::new("make", Kind::Ordinary, "Make a report"))
                    .button(Button::new("open", Kind::Ordinary, "Open folder..."))
                    .into_any_element(),
            ),
            card(Instead::away("later", "Comes later", "This page is not built yet.").into_any_element()),
            card(
                Instead::failed(
                    "long",
                    "The list could not be read",
                    "Another program has the file open. ".repeat(20),
                )
                .into_any_element(),
            ),
        ];
        div()
            .size_full()
            .flex()
            .flex_wrap()
            .content_start()
            .gap(t.density.card_gap)
            .p(t.space.s4)
            .bg(t.colors.bg)
            .text_color(t.colors.text)
            .children(all)
    }
}

pub fn the_states_look_as_stored() -> Result<(), NotMeasured> {
    let dark = Look::new(Accent::GRAPHITE);
    let of = |scheme, contrast| Look { scheme, contrast, ..dark };
    let looks = [
        ("", dark),
        ("-light", of(Scheme::Light, Contrast::Standard)),
        ("-contrast", of(Scheme::Dark, Contrast::More)),
    ];
    for (end, look) in looks {
        let mut studio = Studio::new(look, gpui::assets::Assets);
        let window = studio.open(1200.0, 1210.0, |_, cx| cx.new(|_| States));
        is_as_stored(&mut studio, window, &format!("states{end}"), Meant::Part("waiting"))?;
    }
    Ok(())
}
