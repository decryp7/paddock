use super::checks;
use super::checks::Checks;
use super::model::{closer, line, text as as_text, window as looked_at};
use crate::data::{self, Shows};
use crate::pages::causes::{icon, leads_to, sure};
use crate::pages::parts::{card, column, heading, row, said, text, title};
use crate::pages::{self, words};
use dyno_core::diagnosis::{Cause, Diagnosis};
use dyno_core::time::Timestamp;
use gpui::button::{Button, Kind};
use gpui::component::Icon;
use gpui::number::Region;
use gpui::select::selectable;
use gpui::theme::Theme;
use gpui::tip::tip;
use gpui::{
    div, px, relative, AnyElement, App, ClickEvent, ClipboardItem, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
};
use std::sync::Arc;

/// Why the computer is slow.
pub struct WhySlow {
    checks: Entity<Checks>,
    /// The result that was copied last.
    copied: Option<Arc<Diagnosis>>,
    _hears: Subscription,
}

fn when(at: Timestamp, cx: &App) -> String {
    words::moment(at, data::standing(cx).time(), &jiff::tz::TimeZone::system(), Region::get(cx))
}

impl WhySlow {
    /// The first time it checks by itself.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let checks = checks(cx);
        if matches!(checks.read(cx).shows(cx), Shows::Unasked) {
            checks.update(cx, |checks, cx| checks.run(cx));
        }
        Self {
            _hears: cx.observe(&checks, |_, _, cx| cx.notify()),
            checks,
            copied: None,
        }
    }

    fn head(&self, cx: &Context<Self>) -> Div {
        let t = *Theme::get(cx);
        let state = self.checks.read(cx);
        let shown = state.known().map(|all| state.chosen().of(all).clone());
        let is_copied = shown.as_ref().zip(self.copied.as_ref()).is_some_and(|(a, b)| Arc::ptr_eq(a, b));
        let label = if is_copied { "Copied as text" } else { "Copy as text" };
        let copy = Button::new("why-copy", Kind::Ordinary, label).off(shown.is_none());
        let copy = copy.on_click(cx.listener(move |page, _, _, cx| {
            if let Some(d) = &shown {
                let text = as_text(d, &when(d.at, cx), Region::get(cx));
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                page.copied = Some(d.clone());
                cx.notify();
            }
        }));
        let checks = self.checks.clone();
        let label = if state.is_asking() { "Checking..." } else { "Run again" };
        let run = Button::new("why-run", Kind::Main, label)
            .off(state.is_asking())
            .on_click(move |_, _, cx| checks.update(cx, |checks, cx| checks.run(cx)));
        let about = "Dyno weighs CPU, memory, disk, heat and background work together. This page only reads.";
        row(t.space.s3)
            .flex_none()
            .flex_wrap()
            .child(heading("Why is my computer slow?", about, cx).flex_1())
            .child(row(t.space.s2).child(copy).child(run))
    }

    fn result(&self, d: &Arc<Diagnosis>, cx: &App) -> Div {
        let t = *Theme::get(cx);
        let earlier = self.checks.read(cx).chosen().is_earlier();
        let checks = self.checks.clone();
        let latest = earlier.then(|| {
            row(t.space.s2).child(said(t.text.body, "This is an earlier result.")).child(
                Button::new("why-latest", Kind::Quiet, "Show the latest")
                    .on_click(move |_, _, cx| checks.update(cx, |checks, cx| checks.choose(None, cx))),
            )
        });
        // With one cause the headline is often its title, and once is enough.
        let twice = matches!(&d.causes[..], [only] if only.title == d.headline);
        let summary = if twice {
            column(t.space.s2)
        } else {
            card(cx).child(title(d.headline.clone(), cx))
        };
        // The time of the newest one stands above it.
        let looked_at = if earlier {
            format!("{}, checked {}.", looked_at(d), when(d.at, cx))
        } else {
            format!("{}.", looked_at(d))
        };
        let summary = summary
            .child(said(t.text.body, looked_at).text_color(t.colors.text_muted))
            .children(latest);
        column(t.density.card_gap)
            .child(summary)
            .children(d.causes.iter().enumerate().map(|(n, c)| cause(n, c, cx)))
    }

    fn earlier(&self, cx: &App) -> Option<Div> {
        let t = *Theme::get(cx);
        let state = self.checks.read(cx);
        let results = state.known()?;
        results.all().nth(1)?;
        let shown = state.chosen().of(results);
        let lines = results.all().enumerate().map(|(n, d)| {
            let (checks, this) = (self.checks.clone(), d.clone());
            Button::new(("why-earlier", n), Kind::Quiet, format!("{}  {}", when(d.at, cx), line(d)))
                .chosen(Arc::ptr_eq(shown, d))
                .on_click(move |_, _, cx| checks.update(cx, |checks, cx| checks.choose(Some(&this), cx)))
        });
        Some(
            card(cx)
                .child(title("Earlier in this session", cx))
                .child(column(t.space.s0).items_start().children(lines)),
        )
    }

    fn body(&self, cx: &App) -> AnyElement {
        let checks = self.checks.clone();
        let again = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            checks.update(cx, |checks, cx| checks.run(cx));
        };
        let state = self.checks.read(cx);
        if let Some(results) = state.known().filter(|_| state.chosen().is_earlier()) {
            return self.result(state.chosen().of(results), cx).into_any_element();
        }
        let is_there = state.known().is_some();
        let body = data::all(state.newest()).draw_or("why", again, |d| self.result(d, cx), cx);
        let body = div().w_full().child(body);
        if is_there { body } else { body.h(px(240.0)) }.into_any_element()
    }
}

fn cause(n: usize, c: &Cause, cx: &App) -> Div {
    let t = *Theme::get(cx);
    let (muted, region) = (t.colors.text_muted, Region::get(cx));
    let sure = sure(c, region);
    let head = div()
        .flex()
        .items_start()
        .gap(t.space.s3)
        .child(Icon::new(icon(c.kind)).flex_none().size(px(20.0)).text_color(muted))
        .child(
            column(t.space.s1)
                .flex_1()
                .min_w(px(0.0))
                .child(title(c.title.clone(), cx))
                .child(text(t.text.body).child(selectable(("why-explains", n), c.explanation.clone()))),
        )
        .child(
            said(t.text.label, format!("{sure} confident"))
                .id(("why-sure", n))
                .flex_none()
                .text_color(muted)
                .tooltip(tip(format!("How sure Dyno is: {sure}"))),
        );
    let part = |name: &'static str, lines: Vec<(String, String)>| {
        (!lines.is_empty()).then(|| {
            let lines = lines.into_iter().map(|(name, value)| {
                let named = SharedString::from(format!("{name}: {value}"));
                let its_name = name.clone();
                row(t.space.s3)
                    .debug_selector(move || named.to_string())
                    .items_start()
                    .child(
                        div()
                            .debug_selector(move || its_name)
                            .flex_1()
                            .min_w(px(0.0))
                            .text_color(muted)
                            .child(name),
                    )
                    // A number is short. The reason why there is none is a sentence, which takes more lines instead of leaving the card.
                    .child(div().max_w(relative(0.7)).child(value))
            });
            column(t.space.s1)
                .flex_1()
                .min_w(px(240.0))
                .child(text(t.text.label).font_weight(FontWeight::MEDIUM).child(name))
                .children(lines)
        })
    };
    let measured = c.evidence.iter().map(|e| (e.label.clone(), e.value.clone())).collect();
    let involved = c.involved.iter().map(|a| (a.name.clone(), a.share.clone())).collect();
    let closer: Vec<_> = closer(c).into_iter().filter_map(pages::place).collect();
    let look = (!closer.is_empty()).then(|| {
        let links = closer.into_iter().map(|p| {
            let id = SharedString::from(format!("why-{n}-{}", p.id));
            Button::new(id, Kind::Quiet, p.name).on_click(move |_, _, cx| pages::go(p.id, cx))
        });
        row(t.space.s1)
            .child(text(t.text.label).text_color(muted).child("Look closer:"))
            .children(links)
    });
    let hints = c.hints.iter().enumerate().map(|(h, hint)| match leads_to(hint) {
        Some(page) => {
            let id = SharedString::from(format!("why-{n}-hint-{h}"));
            Button::new(id, Kind::Ordinary, hint.text.clone())
                .on_click(move |_, _, cx| pages::go(page, cx))
                .into_any_element()
        }
        None => said(t.text.label, hint.text.clone()).text_color(muted).into_any_element(),
    });
    card(cx)
        .child(head)
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(t.space.s6)
                .children(part("What was measured", measured))
                .children(part("Apps involved", involved)),
        )
        .child(row(t.space.s2).flex_wrap().children(look).child(div().flex_1()).children(hints))
}

impl Render for WhySlow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cx = &*cx;
        let t = *Theme::get(cx);
        div().id("why-page").size_full().overflow_y_scroll().child(
            column(t.space.s4)
                .p(t.space.s6)
                .child(self.head(cx))
                .child(self.body(cx))
                .children(self.earlier(cx)),
        )
    }
}
