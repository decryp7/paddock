//! What there is to chart: the objects of the system, the counters of one of them, or what a search found.

use super::model::{self, unit_word};
use super::view::{Counters, Opened, HITS};
use crate::pages::parts::{card, column, row, said, text, title};
use crate::pages::words::count;
use dyno_core::counters::{CounterHit, CounterObject, CounterObjectList};
use dyno_core::read_at::ReadAt;
use gpui::button::IconButton;
use gpui::component::{Icon, IconName};
use gpui::field::Field;
use gpui::number::Region;
use gpui::press::Clicks;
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
            self.inside_of(opened, cx)
        } else {
            self.all(cx)
        };
        card(cx).h_full().children(shown)
    }

    /// A counter with the button that charts it.
    fn line(&self, path: String, name: &str, more: String, about: Option<String>, cx: &Context<Self>) -> AnyElement {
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
            .id(SharedString::from(format!("counter {path}")))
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
        let Some(asked) = self.hits.as_ref().map(|hits| hits.read(cx)) else {
            // The person is still typing.
            return vec![title("Search", cx).into_any_element()];
        };
        let head = asked.current(cx).ok().map(|hits| {
            let n = hits.value().len() as u64;
            let region = Region::get(cx);
            if n >= u64::from(HITS) {
                format!("{}+ matches", region.number(n as f64, 0))
            } else {
                count(n, "match", "matches", region)
            }
        });
        let draw = |hits: &ReadAt<Vec<CounterHit>>| {
            let hits = hits.value();
            if hits.is_empty() {
                let more = "Try fewer or different words, for example the object (memory, disk) or part of the name.";
                return div().size_full().child(Instead::nothing("no-counter", "No counter matches", more));
            }
            let one = |page: &Self, n: usize, cx: &Context<Self>| {
                let hit = page.hits.as_ref()?.read(cx).last_known()?.value().get(n)?;
                Some(page.line(hit.path.clone(), &model::title(&hit.path), hit.object.clone(), None, cx))
            };
            div().flex().size_full().child(list("counter-hits", hits.len(), one, cx))
        };
        let body = asked.draw("counter-found", draw, cx);
        vec![
            title(head.unwrap_or_else(|| "Search".into()), cx).into_any_element(),
            filled(body).into_any_element(),
        ]
    }

    fn inside_of(&self, opened: &Opened, cx: &Context<Self>) -> Vec<AnyElement> {
        let t = *Theme::get(cx);
        let region = Region::get(cx);
        let inside = opened.inside.read(cx);
        let n = inside
            .current(cx)
            .ok()
            .map(|o| count(o.value().counters.len() as u64, "counter", "counters", region));
        let back = IconButton::new("all-objects", IconName::ChevronLeft, "Back to all objects")
            .on_click(cx.listener(|page, _, _, cx| page.shut(cx)));
        let head = row(t.space.s2)
            .child(back)
            .child(title(opened.name.clone(), cx).flex_1().min_w(px(0.0)).truncate())
            .children(n.map(|n| Self::small(n, cx)));
        let draw = |o: &ReadAt<CounterObject>| {
            let o = o.value();
            let choice = opened.instance.as_ref().map(|c| Field::choice("instance", "Instance", c, cx));
            let cut = (o.instances_total as usize > o.instances.len()).then(|| {
                let whole = |n: usize| region.number(n as f64, 0);
                let (shown, all) = (whole(o.instances.len()), whole(o.instances_total as usize));
                Self::small(format!("Showing {shown} of {all} instances. Search by name to find the rest."), cx)
            });
            let one = |page: &Self, n: usize, cx: &Context<Self>| {
                let opened = page.opened.as_ref()?;
                let inside = opened.inside.read(cx).last_known()?.value();
                let counter = inside.counters.get(n)?;
                let path = model::path(&inside.name, opened.chosen.as_deref(), &counter.name)?;
                Some(page.line(path, &counter.name, unit_word(counter.unit).into(), counter.help.clone(), cx))
            };
            column(t.space.s3)
                .size_full()
                .children(choice)
                .children(cut)
                .child(list("counters-inside", o.counters.len(), one, cx).flex())
        };
        let body = inside.draw("counter-inside", draw, cx);
        vec![head.into_any_element(), filled(body).into_any_element()]
    }

    fn all(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let t = *Theme::get(cx);
        let region = Region::get(cx);
        let objects = self.objects.read(cx);
        let n = objects
            .current(cx)
            .ok()
            .map(|l| format!("{} found", region.number(l.value().objects.len() as f64, 0)));
        let head = row(t.space.s2)
            .child(title("Objects", cx).flex_1())
            .children(n.map(|n| Self::small(n, cx)));
        let draw = |l: &ReadAt<CounterObjectList>| {
            let l = l.value();
            let one = |page: &Self, n: usize, cx: &Context<Self>| {
                let object = page.objects.read(cx).last_known()?.value().objects.get(n)?;
                Some(object_line(&object.name, object.counters, cx).into_any_element())
            };
            let cut = "The list was cut to keep it small. Search by name to find the rest.";
            column(t.space.s2)
                .size_full()
                .child(list("counter-objects", l.objects.len(), one, cx).flex())
                .children(l.truncated.then(|| Self::small(cut, cx)))
        };
        let body = objects.draw("counter-all", draw, cx);
        let again = row(px(0.0)).justify_end().child(objects.refresh("list-again"));
        vec![head.into_any_element(), filled(body).into_any_element(), again.into_any_element()]
    }
}

fn object_line(name: &str, counters: u32, cx: &Context<Counters>) -> Stateful<Div> {
    let t = *Theme::get(cx);
    let (open, shown) = (name.to_owned(), SharedString::from(name.to_owned()));
    let (whole, named) = (shown.clone(), format!("open {name}"));
    row(t.space.s2)
        .id(shown.clone())
        .debug_selector(move || named)
        .h(px(ROW))
        .w_full()
        .px(t.space.s2)
        .rounded(t.radius.control)
        .cursor_pointer()
        .hover(|s| s.bg(t.colors.hover))
        .tooltip(tip(whole))
        .clicks("open", cx.listener(move |page, _, _, cx| page.open(open.clone(), cx)))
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
