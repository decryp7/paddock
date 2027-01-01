//! The page with the tables: a tree of folders, and 50 million rows of a log that scrolls sideways. Nothing of it is stored; a row is made from its number.

use crate::card::{column, text};
use gpui::menu::Entry;
use gpui::number::{Region, Thousand};
use gpui::table::{Branch, Column, Order, Rows, Sort, Table, Width};
use gpui::theme::Theme;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, IntoElement, ParentElement, Render, SharedString, Styled, Window, div, px,
};
use jiff::ToSpan;
use jiff::civil::{DateTime, date};

/// The rows of the log.
pub const EVENTS: u64 = 50_000_000;
const PROGRAMS: [&str; 3] = ["orders", "payments", "search"];
const LAST: DateTime = date(2026, 12, 30).at(15, 4, 0, 0);

/// The page with the tables.
pub struct Tables {
    folders: Entity<Table<Folders>>,
    events: Entity<Table<Events>>,
}

impl Tables {
    /// The page with its first values.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let folders = Folders {
            open: vec![true, false, true],
        };
        let share = |share| Width::Share { share, least: 80.0 };
        let columns = vec![
            Column::new("name", "Name").always().width(share(3.0)),
            Column::new("size", "Size").number().width(Width::Fixed(90.0)),
            Column::new("changed", "Changed")
                .number()
                .width(Width::Fixed(110.0))
                .from_width(420.0),
            Column::new("owner", "Owner").off(),
        ];
        let events = vec![
            Column::new("number", "Row")
                .always()
                .number()
                .width(Width::Fixed(100.0))
                .sorts(Order::Up),
            Column::new("time", "Time").width(Width::Fixed(170.0)),
            Column::new("level", "Level").width(Width::Fixed(70.0)).about("How serious it is"),
            Column::new("program", "Program").width(Width::Fixed(120.0)),
            Column::new("computer", "Computer").width(Width::Fixed(120.0)),
            Column::new("message", "Message").width(Width::Fixed(420.0)),
            Column::new("trace", "Trace").width(Width::Fixed(280.0)),
        ];
        let by = Sort {
            column: "number",
            order: Order::Up,
        };
        Self {
            folders: cx.new(|cx| Table::new(folders, columns, cx)),
            events: cx.new(|cx| Table::new(Events { down: false }, events, cx).ranges().sideways().sorted(by)),
        }
    }

    /// The log.
    pub fn events(&self) -> &Entity<Table<Events>> {
        &self.events
    }
}

impl Render for Tables {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let title = |words: &'static str| text(t.text.subtitle).font_weight(FontWeight::SEMIBOLD).child(words);
        let framed = |table: AnyElement| {
            div()
                .w_full()
                .rounded(t.radius.card)
                .overflow_hidden()
                .border_1()
                .border_color(t.colors.hairline)
                .bg(t.colors.surface_1)
                .child(table)
        };
        let folders = framed(self.folders.clone().into_any_element()).flex_none();
        let events = framed(self.events.clone().into_any_element()).flex_1().min_h(px(0.0));
        column(t.space.s3)
            .size_full()
            .p(t.space.s6)
            .bg(t.colors.bg)
            .text_color(t.colors.text)
            .child(title("Folders"))
            .child(folders.h(px(260.0)))
            .child(title("Events"))
            .child(events)
    }
}

/// Folders with files in them.
pub struct Folders {
    open: Vec<bool>,
}

const FILES: [(&str, &[(&str, u64)]); 3] = [
    (
        "reports",
        &[
            ("summary.json", 1_250_000),
            (
                "a-file-with-a-very-long-name-that-has-no-room-in-its-column-even-in-a-window-as-wide-as-this-one-and-in-a-font-as-small.json",
                48_200,
            ),
        ],
    ),
    ("traces", &[("startup.bin", 640_000_000)]),
    ("notes", &[("today.md", 912), ("later.md", 4_100)]),
];

impl Folders {
    /// The folders, each with its files behind it when it is open.
    fn shown(&self) -> impl Iterator<Item = (usize, Option<usize>)> {
        FILES.iter().zip(&self.open).enumerate().flat_map(|(folder, ((_, files), open))| {
            let files = (0..files.len()).filter(move |_| *open).map(move |file| (folder, Some(file)));
            std::iter::once((folder, None)).chain(files)
        })
    }
}

impl Rows for Folders {
    /// The folder and the file in it.
    type Key = (usize, Option<usize>);

    fn count(&self) -> u64 {
        self.shown().count() as u64
    }

    fn key(&self, place: u64) -> Option<Self::Key> {
        self.shown().nth(place as usize)
    }

    fn place(&self, key: &Self::Key) -> Option<u64> {
        self.shown().position(|k| k == *key).map(|p| p as u64)
    }

    fn text(&self, place: u64, column: &'static str, cx: &App) -> SharedString {
        let Some((folder, file)) = self.key(place) else {
            return SharedString::default();
        };
        let (name, files) = FILES[folder];
        let region = Region::get(cx);
        match (column, file) {
            ("name", Some(file)) => files[file].0.into(),
            ("name", None) => name.into(),
            ("size", Some(file)) => region.size(files[file].1, Thousand::Storage).into(),
            ("size", None) => region.size(files.iter().map(|f| f.1).sum(), Thousand::Storage).into(),
            ("changed", _) => region.date(date(2026, 12, 20 + folder as i8)).into(),
            _ => "sample".into(),
        }
    }

    fn branch(&self, place: u64) -> Option<Branch> {
        self.key(place).map(|(folder, file)| Branch {
            level: usize::from(file.is_some()),
            open: file.is_none().then(|| self.open[folder]),
            heading: false,
        })
    }

    fn toggle(&mut self, place: u64, _: &mut App) {
        if let Some((folder, None)) = self.key(place) {
            self.open[folder] = !self.open[folder];
        }
    }
}

/// The rows of the log.
pub struct Events {
    down: bool,
}

impl Rows for Events {
    /// Its number, counted from 0.
    type Key = u64;
    const MENU: bool = true;

    fn count(&self) -> u64 {
        EVENTS
    }

    fn key(&self, place: u64) -> Option<u64> {
        (place < EVENTS).then(|| if self.down { EVENTS - 1 - place } else { place })
    }

    fn place(&self, key: &u64) -> Option<u64> {
        self.key(*key)
    }

    fn text(&self, place: u64, column: &'static str, cx: &App) -> SharedString {
        let Some(number) = self.key(place) else {
            return SharedString::default();
        };
        let region = Region::get(cx);
        match column {
            "number" => region.number(number as f64 + 1.0, 0).into(),
            // 24 ms lie between two rows. The times begin on 16 December and never leave what jiff can hold.
            "time" => region
                .date_time(LAST.saturating_sub((((EVENTS - number) * 24) as i64).milliseconds()))
                .into(),
            "level" => level(number).0.into(),
            "program" => PROGRAMS[(number % 3) as usize].into(),
            "computer" => format!("studio-{}", 1 + number % 7).into(),
            "trace" => format!(
                "{:032x}",
                u128::from(number + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15_f39c_c060_5ced_c835)
            )
            .into(),
            _ => format!(
                "GET /api/orders/{} answered in {} ms",
                80_000 + number % 19_997,
                1 + number * 7 % 890
            )
            .into(),
        }
    }

    fn cell(&self, place: u64, column: &'static str, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let c = &Theme::get(cx).colors;
        let (word, serious) = level(self.key(place).filter(|_| column == "level")?);
        let color = match serious {
            0 => c.text_muted,
            1 => c.warning,
            _ => c.danger,
        };
        Some(div().text_color(color).child(word).into_any_element())
    }

    fn sort(&mut self, by: Sort, _: &mut App) {
        self.down = by.order == Order::Down;
    }

    fn menu(&self, key: &u64, cx: &App) -> Vec<Entry> {
        let Some(place) = self.place(key) else { return Vec::new() };
        let message = self.text(place, "message", cx);
        vec![Entry::new("Copy message", move |_, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(message.to_string()));
        })]
    }
}

/// The word for a row's level, and how serious it is.
fn level(number: u64) -> (&'static str, u8) {
    match number % 23 {
        5 => ("Warning", 1),
        11 => ("Error", 2),
        _ => ("Info", 0),
    }
}
