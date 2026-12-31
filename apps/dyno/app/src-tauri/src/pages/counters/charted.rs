//! The charted counters with their values, as the kit's table shows them.

use super::model::{names, object, value};
use super::view::Counters;
use crate::pages::parts::{row, said};
use dyno_core::counters::CounterReading;
use dyno_core::metrics::Reading;
use gpui::component::{Icon, IconName};
use gpui::menu::Entry;
use gpui::number::Region;
use gpui::table::{Column, Rows, Width};
use gpui::theme::Theme;
use gpui::tip::tip;
use gpui::{
    div, px, AnyElement, App, ClipboardItem, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, WeakEntity, Window,
};

/// One charted counter.
struct Line {
    path: String,
    name: String,
    object: String,
    pinned: bool,
    /// None until it was read.
    reading: Option<CounterReading>,
}

pub(super) struct Charts {
    lines: Vec<Line>,
    page: WeakEntity<Counters>,
}

pub(super) fn columns() -> Vec<Column> {
    vec![
        Column::new("counter", "Counter")
            .always()
            .width(Width::Share { share: 1.4, least: 160.0 }),
        Column::new("object", "Object")
            .width(Width::Share { share: 1.0, least: 120.0 })
            .from_width(440.0),
        Column::new("value", "Value").always().number().width(Width::Fixed(120.0)),
    ]
}

impl Charts {
    pub fn new(page: WeakEntity<Counters>) -> Self {
        Self { lines: Vec::new(), page }
    }

    /// Shows these counters. `reading` finds what was read of one.
    pub fn show(&mut self, paths: &[String], pinned: &[String], reading: impl Fn(&str) -> Option<CounterReading>) {
        let line = |(path, name): (&String, String)| Line {
            name,
            object: object(path),
            pinned: pinned.contains(path),
            reading: reading(path),
            path: path.clone(),
        };
        self.lines = paths.iter().zip(names(paths)).map(line).collect();
    }

    fn at(&self, place: u64) -> Option<&Line> {
        self.lines.get(place as usize)
    }
}

impl Rows for Charts {
    type Key = String;
    const MENU: bool = true;

    fn count(&self) -> u64 {
        self.lines.len() as u64
    }

    fn key(&self, place: u64) -> Option<String> {
        self.at(place).map(|l| l.path.clone())
    }

    fn place(&self, key: &String) -> Option<u64> {
        self.lines.iter().position(|l| l.path == *key).map(|n| n as u64)
    }

    fn text(&self, place: u64, column: &'static str, cx: &App) -> SharedString {
        let Some(line) = self.at(place) else {
            return SharedString::default();
        };
        let words = match (column, line.reading.as_ref().map(|r| (&r.value, r.unit))) {
            ("counter", _) => line.name.clone(),
            ("object", _) => line.object.clone(),
            (_, Some((Reading::Available(v), unit))) => value(*v, unit, Region::get(cx)),
            (_, Some((Reading::Unavailable(_), _))) => "Unavailable".into(),
            (_, None) => "…".into(),
        };
        words.into()
    }

    fn cell(&self, place: u64, column: &'static str, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let line = self.at(place)?;
        let t = Theme::get(cx);
        match column {
            "counter" => {
                let color = t.colors.chart()[place as usize % 8];
                let swatch = div().flex_none().size(px(10.0)).rounded(px(3.0)).bg(color);
                let star = Icon::new(IconName::StarFill)
                    .flex_none()
                    .size(px(12.0))
                    .text_color(t.colors.text_muted);
                let name = SharedString::from(line.name.clone());
                let whole = line.path.clone();
                let cell = row(t.space.s2)
                    .id(("counter-name", place as usize))
                    .min_w(px(0.0))
                    .child(swatch)
                    .child(div().min_w(px(0.0)).truncate().child(name))
                    .children(line.pinned.then_some(star))
                    .tooltip(tip(whole));
                Some(cell.into_any_element())
            }
            "value" => {
                let Some(Reading::Unavailable(why)) = line.reading.as_ref().map(|r| &r.value) else {
                    let value = self.text(place, column, cx);
                    return Some(said(t.text.body, value).into_any_element());
                };
                let named = SharedString::from(format!("{}: {why}", line.name));
                let words = div()
                    .id(("counter-why", place as usize))
                    .debug_selector(move || named.to_string())
                    .text_color(t.colors.text_muted)
                    .child("Unavailable")
                    .tooltip(tip(why.clone()));
                Some(words.into_any_element())
            }
            _ => None,
        }
    }

    fn menu(&self, key: &String, _: &App) -> Vec<Entry> {
        let Some(line) = self.lines.iter().find(|l| l.path == *key) else {
            return Vec::new();
        };
        type Does = fn(&mut Counters, &str, &mut Context<Counters>);
        let of = |label: &'static str, does: Does| {
            let (page, path) = (self.page.clone(), line.path.clone());
            // A page that was left has no rows any more.
            Entry::new(label, move |_, cx| {
                gpui::if_there(page.update(cx, |page, cx| does(page, &path, cx)))
            })
        };
        let path = line.path.clone();
        vec![
            of(if line.pinned { "Unpin" } else { "Pin" }, Counters::turn_pin),
            of("Stop charting", Counters::turn),
            of("Add to the dashboard", Counters::add_to_dashboard),
            Entry::new("Copy path", move |_, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))
            }),
        ]
    }
}
