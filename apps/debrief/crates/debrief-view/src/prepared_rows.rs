//! Rows that exist only as a formula, for the tests and measurements of the table: a log of 50 million lines that grows. The store's own rows
//! take their place later, and the measurements have to run again with them.

use gpui::table::Rows;
use gpui::{App, SharedString};
use std::cell::Cell;
use std::rc::Rc;

/// So many rows there are at the beginning.
pub const ROWS: u64 = 50_000_000;
/// So many come each second.
pub const A_SECOND: u64 = 1_000;
/// So long they come: ten minutes.
pub const SECONDS: u64 = 600;

/// A log. Each line is known by its number, counted from the oldest.
pub struct Lines {
    /// So many lines there are.
    pub count: u64,
    /// Whether the newest line stands first.
    pub newest_first: bool,
    /// So many texts the table asked for.
    pub asked: Rc<Cell<u64>>,
}

impl Lines {
    /// The log as it is at the beginning.
    pub fn new(newest_first: bool) -> Self {
        Self {
            count: ROWS,
            newest_first,
            asked: Rc::default(),
        }
    }
}

impl Rows for Lines {
    type Key = u64;

    fn count(&self) -> u64 {
        self.count
    }

    fn key(&self, place: u64) -> Option<u64> {
        let last = self.count.checked_sub(1)?;
        (place <= last).then(|| if self.newest_first { last - place } else { place })
    }

    fn place(&self, key: &u64) -> Option<u64> {
        self.key(*key)
    }

    fn text(&self, place: u64, column: &'static str, _: &App) -> SharedString {
        self.asked.set(self.asked.get() + 1);
        let Some(number) = self.key(place) else {
            return SharedString::default();
        };
        match column {
            "number" => number.to_string().into(),
            "level" => ["Info", "Info", "Warning", "Info", "Error"][(number % 5) as usize].into(),
            "source" => format!("worker-{}", number % 97).into(),
            _ => format!(
                "GET /api/orders/{} answered in {} ms",
                80_000 + number % 19_997,
                1 + number * 7 % 890
            )
            .into(),
        }
    }
}
