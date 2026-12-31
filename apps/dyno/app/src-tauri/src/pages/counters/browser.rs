//! What there is to chart: the objects of the system, the counters of one of them, or what a search found.

use super::model::{self, unit_word};
use super::view::{Counters, HITS};
use crate::pages::parts::{card, column, row, said, text, title};
use crate::pages::words::{ago, count};
use dyno_core::counters::{CounterHit, CounterObject, CounterObjectList};
use dyno_core::time::Timestamp;
use gpui::button::{Button, IconButton, Kind};
use gpui::component::{Icon, IconName};
use gpui::field::Field;
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::tip::tip;
use gpui::{
    div, px, uniform_list, AnyElement, App, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled,
};
use paddock_desktop::state::Instead;

const ROW: f32 = 32.0;

/// A list whose rows are made only while they are seen.
fn list(
    id: &'static str,
    len: usize,
    one: impl Fn(&Counters, usize, &Context<Counters>) -> Option<AnyElement> + 'static,
    cx: &Context<Counters>,
) -> Div {
    let rows = cx.processor(
        move |page: &mut Counters, seen: std::ops::Range<usize>, _, cx: &mut Context<Counters>| {
            let cx = &*cx;
            seen.filter_map(|n| one(page, n, cx)).collect::<Vec<_>>()
        },
    );
    div().flex_1().min_h(px(0.0)).child(uniform_list(id, len, rows).size_full())
}

/// The place where an answer stands: it fills the card.
fn filled(element: AnyElement) -> Div {
    div().flex().flex_col().flex_1().min_h(px(0.0)).child(element)
}

impl Counters {
    pub(super) fn browser(&self, cx: &Context<Self>) -> Div {
        let shown = if !self.query(cx).is_empty() {
            self.found(cx)
        } else if let Some(opened) = &self.opened {
            self.inside_of(&opened.name, cx)
        } else {
            self.all(cx)
        };
        card(cx).h_full().children(shown)
    }

    /// A counter with the button that charts it.
    fn line(&self, n: usize, path: String, name: &str, more: String, about: Option<String>, cx: &Context<Self>) -> AnyElement {
        let t = *Theme::get(cx);
        let on = self.charted.has(&path);
        let does = if on {
            format!("Stop charting {name}")
        } else {
            format!("Chart {name}")
        };
        let icon = if on { IconName::Check } else { IconName::Plus };
        let button = SharedString::from(format!("chart {path}"));
        let about = about.unwrap_or_else(|| path.clone());
        row(t.space.s2)
            .id(("counter", n))
            .h(px(ROW))
            .w_full()
            .px(t.space.s2)
            .rounded(t.radius.control)
            .bg(if on { t.accent.tint } else { gpui::transparent_black() })
            .hover(|s| s.bg(t.colors.hover))
            .tooltip(tip(about))
            .child(said(t.text.body, name.to_owned()).flex_1().min_w(px(0.0)).truncate())
            .child(
                text(t.text.caption)
                    .max_w(px(110.0))
                    .truncate()
                    .text_color(t.colors.text_muted)
                    .child(more),
            )
            .child(
                IconButton::new(button, icon, does)
                    .chosen(on)
                    .on_click(cx.listener(move |page, _, _, cx| page.turn(&path, cx))),
            )
            .into_any_element()
    }

    fn small(words: impl Into<SharedString>, cx: &App) -> Div {
        let t = Theme::get(cx);
        said(t.text.label, words).text_color(t.colors.text_muted)
    }

    fn found(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let head = self.hits.now(cx).map(|hits| {
            let n = hits.len() as u64;
            let region = Region::get(cx);
            if n >= u64::from(HITS) {
                format!("{}+ matches", region.number(n as f64, 0))
            } else {
                count(n, "match", "matches", region)
            }
        });
        let draw = |hits: &Vec<CounterHit>| {
            if hits.is_empty() {
                let more = "Try fewer or different words, for example the object (memory, disk) or part of the name.";
                return div().size_full().child(Instead::nothing("no-counter", "No counter matches", more));
            }
            let one = |page: &Self, n: usize, cx: &Context<Self>| {
                let hit = page.hits.last()?.get(n)?;
                Some(page.line(n, hit.path.clone(), &model::title(&hit.path), hit.object.clone(), None, cx))
            };
            div().flex().size_full().child(list("counter-hits", hits.len(), one, cx))
        };
        let again = cx.listener(|page, _, _, cx| page.find(cx));
        let body = self.hits.fill("counter-found", again, draw, cx);
        vec![
            title(head.unwrap_or_else(|| "Search".into()), cx).into_any_element(),
            filled(body).into_any_element(),
        ]
    }

    fn inside_of(&self, name: &str, cx: &Context<Self>) -> Vec<AnyElement> {
        let t = *Theme::get(cx);
        let region = Region::get(cx);
        let n = self
            .inside
            .now(cx)
            .map(|o| count(o.counters.len() as u64, "counter", "counters", region));
        let back = IconButton::new("all-objects", IconName::ChevronLeft, "Back to all objects")
            .on_click(cx.listener(|page, _, _, cx| page.shut(cx)));
        let head = row(t.space.s2)
            .child(back)
            .child(title(name.to_owned(), cx).flex_1().min_w(px(0.0)).truncate())
            .children(n.map(|n| Self::small(n, cx)));
        let draw = |o: &CounterObject| {
            let choice = self.opened.as_ref().and_then(|x| x.instance.as_ref());
            let choice = choice.map(|c| Field::choice("instance", "Instance", c, cx));
            let cut = (o.instances_total as usize > o.instances.len()).then(|| {
                let whole = |n: usize| region.number(n as f64, 0);
                let (shown, all) = (whole(o.instances.len()), whole(o.instances_total as usize));
                Self::small(format!("Showing {shown} of {all} instances. Search by name to find the rest."), cx)
            });
            let one = |page: &Self, n: usize, cx: &Context<Self>| {
                let (opened, inside) = (page.opened.as_ref()?, page.inside.last()?);
                let counter = inside.counters.get(n)?;
                let path = model::path(&inside.name, opened.chosen.as_deref(), &counter.name)?;
                Some(page.line(n, path, &counter.name, unit_word(counter.unit).into(), counter.help.clone(), cx))
            };
            column(t.space.s3)
                .size_full()
                .children(choice)
                .children(cut)
                .child(list("counters-inside", o.counters.len(), one, cx).flex())
        };
        let again = cx.listener(|page, _, _, cx| page.look_inside(cx));
        let body = self.inside.fill("counter-inside", again, draw, cx);
        vec![head.into_any_element(), filled(body).into_any_element()]
    }

    fn all(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let t = *Theme::get(cx);
        let region = Region::get(cx);
        let n = self
            .objects
            .now(cx)
            .map(|l| format!("{} found", region.number(l.objects.len() as f64, 0)));
        let head = row(t.space.s2)
            .child(title("Objects", cx).flex_1())
            .children(n.map(|n| Self::small(n, cx)));
        let draw = |l: &CounterObjectList| {
            let one = |page: &Self, n: usize, cx: &Context<Self>| {
                let object = page.objects.last()?.objects.get(n)?;
                Some(object_line(n, &object.name, object.counters, cx).into_any_element())
            };
            let cut = "The list was cut to keep it small. Search by name to find the rest.";
            let saved = l.saved_at.map(|at| {
                let now = Timestamp(jiff::Timestamp::now().as_millisecond());
                let words = format!("Last known list, read {}. Dyno is listing the counters again.", ago(at, now));
                let again = cx.listener(|page, _, _, cx| page.list(cx));
                row(t.space.s2)
                    .child(Self::small(words, cx).flex_1().min_w(px(0.0)))
                    .child(Button::new("list-again", Kind::Quiet, "Refresh").on_click(again))
            });
            column(t.space.s2)
                .size_full()
                .child(list("counter-objects", l.objects.len(), one, cx).flex())
                .children(l.truncated.then(|| Self::small(cut, cx)))
                .children(saved)
        };
        let again = cx.listener(|page, _, _, cx| page.list(cx));
        let body = self.objects.fill("counter-all", again, draw, cx);
        vec![head.into_any_element(), filled(body).into_any_element()]
    }
}

fn object_line(n: usize, name: &str, counters: u32, cx: &Context<Counters>) -> Stateful<Div> {
    let t = *Theme::get(cx);
    let (open, shown) = (name.to_owned(), SharedString::from(name.to_owned()));
    let (whole, named) = (shown.clone(), format!("open {name}"));
    row(t.space.s2)
        .id(("counter-object", n))
        .debug_selector(move || named)
        .h(px(ROW))
        .w_full()
        .px(t.space.s2)
        .rounded(t.radius.control)
        .cursor_pointer()
        .hover(|s| s.bg(t.colors.hover))
        .tooltip(tip(whole))
        .on_click(cx.listener(move |page, _, _, cx| page.open(open.clone(), cx)))
        .child(said(t.text.body, shown).flex_1().min_w(px(0.0)).truncate())
        .child(
            text(t.text.label)
                .text_color(t.colors.text_muted)
                .child(Region::get(cx).number(counters.into(), 0)),
        )
        .child(
            Icon::new(IconName::ChevronRight)
                .flex_none()
                .size(px(16.0))
                .text_color(t.colors.text_subtle),
        )
}
