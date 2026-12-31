//! The list as the kit's table shows it.

use super::model::{Cell, Key, Look, Model, Row};
use super::view::Processes;
use crate::pages::parts::{badge, row, text, Tone};
use crate::pages::words::{self, Short};
use gpui::menu::Entry;
use gpui::number::Region;
use gpui::table::{Branch, Column, Order, Rows, Sort, Width};
use gpui::theme::Theme;
use gpui::tip::tip;
use gpui::{
    div, px, relative, AnyElement, App, Global, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, WeakEntity, Window,
};

/// So much fills the bar behind a number: percent of the processor, and bytes each second.
const FULL_CPU: f64 = 40.0;
const FULL_DISK: f64 = 52_428_800.0;
/// A smaller part looks like a line between two columns.
const LEAST: f64 = 0.03;

pub(super) fn columns() -> Vec<Column> {
    let number = |id, title, width| Column::new(id, title).number().width(Width::Fixed(width)).sorts(Order::Down);
    vec![
        Column::new("name", "Name")
            .always()
            .width(Width::Share { share: 1.0, least: 200.0 })
            .sorts(Order::Up),
        number("cpu", "CPU", 96.0),
        number("memory", "Memory", 108.0),
        number("disk", "Disk", 108.0)
            .about("Read and written together, each second")
            // With the account there is no room for it below this, and that one stays longer.
            .from_width(702.0),
        Column::new("user", "Account")
            .width(Width::Fixed(130.0))
            .sorts(Order::Up)
            .from_width(520.0),
        number("pid", "PID", 72.0).from_width(760.0),
    ]
}

/// How the person looks at the processes, for as long as the program runs.
#[derive(Default)]
pub(super) struct Kept(pub Look);

impl Global for Kept {}

pub(super) struct List {
    pub model: Model,
    page: WeakEntity<Processes>,
}

impl List {
    pub fn new(look: Look, page: WeakEntity<Processes>) -> Self {
        Self {
            model: Model::new(look),
            page,
        }
    }

    /// Changes how the person looks at it, and keeps that.
    pub fn look(&mut self, change: impl FnOnce(&mut Model), cx: &mut App) {
        change(&mut self.model);
        cx.set_global(Kept(self.model.look().clone()));
    }

    fn at(&self, place: u64) -> Option<&Row> {
        self.model.rows().get(place as usize)
    }
}

/// The number in this column, and whether it is only a part of the whole.
fn number(row: &Row, column: &str) -> Option<(Cell, bool)> {
    match column {
        "cpu" => Some((row.cpu, row.partial.cpu)),
        "memory" => Some((row.memory, row.partial.memory)),
        "disk" => Some((row.disk, row.partial.disk)),
        _ => None,
    }
}

/// How much of the cell the bar behind this number fills: of the memory as part of `most`, the largest in the list. `None`: it has no bar.
fn filled(column: &str, value: f64, most: f64) -> Option<f32> {
    let part = match column {
        "cpu" => value / FULL_CPU,
        "memory" => value / most,
        "disk" => value / FULL_DISK,
        _ => return None,
    };
    // This leaves out a value that is no number, too.
    (part >= LEAST).then_some(part.min(1.0) as f32)
}

/// The colour of a bar behind a number. It has no edge, so it stands out more than the ground of a badge.
fn behind(sorted: bool, t: &Theme) -> Hsla {
    if sorted {
        t.accent.tint
    } else {
        t.colors.neutral.opacity(0.24)
    }
}

fn written(column: &str, value: f64, partial: bool, region: &Region) -> String {
    let value = match column {
        "cpu" => words::percent(value, region),
        "memory" => words::memory(value as u64, region),
        _ => words::rate(value, region),
    };
    // The sign stands before the number, so that the column stays in line.
    if partial {
        format!("≥ {value}")
    } else {
        value
    }
}

const PARTIAL: &str = "Partial: some values could not be read";

impl Rows for List {
    type Key = Key;
    const MENU: bool = true;

    fn count(&self) -> u64 {
        self.model.rows().len() as u64
    }

    fn key(&self, place: u64) -> Option<Key> {
        self.at(place).map(|r| r.key.clone())
    }

    fn place(&self, key: &Key) -> Option<u64> {
        self.model.place(key).map(|p| p as u64)
    }

    fn text(&self, place: u64, column: &'static str, cx: &App) -> SharedString {
        let Some(row) = self.at(place) else {
            return SharedString::default();
        };
        match (column, number(row, column)) {
            (_, Some((Ok(value), partial))) => written(column, value, partial, Region::get(cx)).into(),
            (_, Some((Err(why), _))) => Short::NotKnown(why.into()).text(),
            ("name", _) => row.name.clone().into(),
            ("user", _) => row.user.text(),
            _ => row.pid.map(|pid| pid.to_string()).unwrap_or_default().into(),
        }
    }

    fn cell(&self, place: u64, column: &'static str, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let r = self.at(place)?;
        match number(r, column) {
            Some((value, partial)) => Some(self.number_cell(r, place, column, value, partial, cx)),
            None if column == "name" && (r.count > 1 || r.suspended) => Some(name_cell(r, place, cx)),
            None if column == "user" => r.user.cell(cx),
            None => None,
        }
    }

    fn sort(&mut self, by: Sort, cx: &mut App) {
        self.look(|m| m.sort(by), cx);
    }

    fn branch(&self, place: u64) -> Option<Branch> {
        self.at(place).map(|r| Branch {
            level: r.level,
            open: r.open,
            heading: false,
        })
    }

    fn toggle(&mut self, place: u64, cx: &mut App) {
        if let Some(key) = self.key(place) {
            self.look(|m| m.toggle(&key), cx);
        }
    }

    fn menu(&self, key: &Key, _: &App) -> Vec<Entry> {
        let Some(row) = self.model.row(key).filter(|r| r.key != Key::Others) else {
            return Vec::new();
        };
        let (name, process) = (SharedString::from(row.name.clone()), row.process);
        type Does = fn(&mut Processes, dyno_core::process::ProcessRef, SharedString, &mut Window, &mut gpui::Context<Processes>);
        let of = |label: &'static str, does: Does| {
            let (page, name) = (self.page.clone(), name.clone());
            process.map(|process| {
                // A page that was left has no rows any more.
                Entry::new(label, move |window, cx| {
                    gpui::if_there(page.update(cx, |page, cx| does(page, process, name.clone(), window, cx)))
                })
            })
        };
        let search = {
            let name = name.clone();
            Entry::new("Search the web...", move |window, cx| {
                crate::dialogs::search_the_web(name.clone(), window, cx)
            })
        };
        let first = [
            of("Details", |page, process, name, _, cx| page.show(process, name, cx)),
            of("Open file location", |page, process, _, _, cx| page.open_location(process, cx)),
        ];
        let hash = of("Search file hash on VirusTotal...", |_, process, name, window, cx| {
            crate::dialogs::search_the_hash(name, process, window, cx);
        });
        first.into_iter().flatten().chain([search]).chain(hash).collect()
    }
}

impl List {
    /// A number with a bar behind it that shows how large it is.
    fn number_cell(&self, r: &Row, place: u64, column: &'static str, value: Cell, partial: bool, cx: &App) -> AnyElement {
        let t = Theme::get(cx);
        let words = self.text(place, column, cx);
        let named = SharedString::from(format!("{column} {}: {words}", r.name));
        let frame = div()
            .id((column, place as usize))
            .debug_selector(move || named.to_string())
            .relative()
            .w_full()
            .h(t.density.row_height - px(7.0))
            .flex()
            .items_center()
            .justify_end();
        match value {
            Err(why) => frame.child(Short::NotKnown(why.into()).draw("not-known", cx)).into_any_element(),
            Ok(value) => {
                let color = behind(self.model.look().sort.column == column, t);
                let is = format!("bar {column} {}", r.name);
                let bar = div()
                    .debug_selector(move || is)
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .rounded(t.radius.tag)
                    .bg(color);
                let frame = frame
                    .children(filled(column, value, self.model.most_memory()).map(|part| bar.w(relative(part))))
                    .child(div().relative().px(t.space.s1).child(words));
                if partial {
                    frame.tooltip(tip(PARTIAL)).into_any_element()
                } else {
                    frame.into_any_element()
                }
            }
        }
    }
}

/// A name with how many processes it stands for, or that it stands still.
fn name_cell(r: &Row, place: u64, cx: &App) -> AnyElement {
    let t = Theme::get(cx);
    let name = SharedString::from(r.name.clone());
    let color = if r.suspended { t.colors.text_muted } else { t.colors.text };
    let name = text(t.text.body)
        .id(("name", place as usize))
        .min_w(px(0.0))
        .truncate()
        .text_color(color)
        .child(name.clone())
        .tooltip(tip(name));
    let count = (r.count > 1).then(|| badge(Region::get(cx).number(r.count as f64, 0), Tone::Info, cx));
    row(t.space.s1)
        .min_w(px(0.0))
        .child(name)
        .children(count)
        .children(r.suspended.then(|| badge("Suspended", Tone::Warning, cx)))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::paint::contrast;
    use gpui::theme::{Accent, Look, Scheme};

    #[test]
    fn a_narrow_table_loses_the_disk_before_the_account() {
        let shown = |width: f32| {
            let columns = columns();
            let fitting = gpui::table::fit(&columns, |_| true, width);
            fitting
                .iter()
                .map(|(place, _)| columns[*place].id.to_string())
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(shown(640.0), "name cpu memory user");
        assert_eq!(shown(701.0), "name cpu memory user");
        assert_eq!(shown(720.0), "name cpu memory disk user");
        assert_eq!(shown(800.0), "name cpu memory disk user pid");
    }

    #[test]
    fn a_bar_shows_how_much_and_never_more_than_all() {
        for (value, wanted) in [
            (20.0, Some(0.5)),
            (40.0, Some(1.0)),
            (900.0, Some(1.0)),
            (2.0, Some(0.05)),
            (1.0, None),
            (0.0, None),
            (-1.0, None),
            (f64::NAN, None),
        ] {
            assert_eq!(filled("cpu", value, 0.0), wanted, "{value}");
        }
        assert_eq!(filled("pid", 5.0, 9.0), None);
        // Above 2 GB all of them looked alike.
        let most = 5.0e9;
        for (value, wanted) in [(5.0e9, Some(1.0)), (2.5e9, Some(0.5)), (1.0e8, None)] {
            assert_eq!(filled("memory", value, most), wanted, "{value}");
        }
        assert_eq!(filled("memory", 0.0, 0.0), None);
    }

    #[test]
    fn a_bar_can_be_seen_and_its_number_read() {
        for scheme in [Scheme::Light, Scheme::Dark] {
            let t = Theme::of(Look {
                scheme,
                ..Look::new(Accent::MAGENTA)
            });
            let bar = t.colors.surface_1.blend(behind(false, &t));
            let (seen, read) = (contrast(bar, t.colors.surface_1), contrast(bar, t.colors.text));
            assert!(seen >= 1.4 && read >= 4.5, "{scheme:?}: {seen} and {read}");
        }
    }
}
