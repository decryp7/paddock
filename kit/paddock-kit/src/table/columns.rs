//! Which columns of a table are shown, and how wide.

use gpui::SharedString;
use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError};

/// The free room at each side of a cell's content, in pixels.
pub const PAD: f32 = 6.0;
/// The least width of a sharing column that is always shown.
const ALWAYS_LEAST: f32 = 128.0;
/// Its share of a table that is too narrow for that.
const ALWAYS_PART: f32 = 0.4;

/// The width of a column's content.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Width {
    /// This many pixels.
    Fixed(f32),
    /// A share of what the others leave.
    Share {
        /// How large, compared with the other shares.
        share: f32,
        /// Its least width in pixels.
        least: f32,
    },
}

/// The order of a sorted column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// The smallest first.
    Up,
    /// The largest first.
    Down,
}

impl Order {
    /// The other order.
    pub fn turned(self) -> Self {
        match self {
            Order::Up => Order::Down,
            Order::Down => Order::Up,
        }
    }
}

/// A column of a table.
#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    /// Its name in the program.
    pub id: &'static str,
    /// Its name for the person, with the unit: "Memory (MB)".
    pub title: SharedString,
    pub(super) about: Option<SharedString>,
    pub(super) width: Width,
    pub(super) number: bool,
    pub(super) sorts: Option<Order>,
    pub(super) from: f32,
    pub(super) optional: bool,
    pub(super) off: bool,
    pub(super) removable: bool,
    pub(super) selects_text: bool,
}

impl Column {
    /// A column that shares the width with others of its kind. A person can hide it.
    pub fn new(id: &'static str, title: impl Into<SharedString>) -> Self {
        Self {
            id,
            title: title.into(),
            about: None,
            width: Width::Share { share: 1.0, least: 64.0 },
            number: false,
            sorts: None,
            from: 0.0,
            optional: true,
            off: false,
            removable: false,
            selects_text: false,
        }
    }

    /// A column for a name that only the data knows, such as a property of an event. The name is kept as long as the program runs: for columns that
    /// a person adds one by one, never for each name that comes along.
    pub fn named(name: &str, title: impl Into<SharedString>) -> Self {
        Self::new(kept(name), title)
    }

    /// It has a button that takes it away: [`super::Event::Remove`].
    pub fn removable(mut self) -> Self {
        self.removable = true;
        self
    }

    /// Its cells hold text that a person can select ([`crate::select::selectable`]): a drag there selects it, and doesn't take the row along.
    pub fn selects_text(mut self) -> Self {
        self.selects_text = true;
        self
    }

    /// How wide it is.
    pub fn width(mut self, width: Width) -> Self {
        self.width = width;
        self
    }

    /// What it shows, for the tooltip of its title.
    pub fn about(mut self, about: impl Into<SharedString>) -> Self {
        self.about = Some(about.into());
        self
    }

    /// It holds numbers: they stand at the right.
    pub fn number(mut self) -> Self {
        self.number = true;
        self
    }

    /// A click on its title sorts by it, in this order first.
    pub fn sorts(mut self, first: Order) -> Self {
        self.sorts = Some(first);
        self
    }

    /// It is shown only when the table is at least this wide.
    pub fn from_width(mut self, pixels: f32) -> Self {
        self.from = pixels;
        self
    }

    /// It is always shown, and never squeezed as long as others can go.
    pub fn always(mut self) -> Self {
        self.optional = false;
        self
    }

    /// It is hidden until a person chooses it.
    pub fn off(mut self) -> Self {
        self.off = true;
        self
    }

    fn least(&self, room: f32) -> f32 {
        let least = match self.width {
            Width::Fixed(width) => width,
            Width::Share { least, .. } if self.optional => least,
            Width::Share { least, .. } => least.max(ALWAYS_LEAST.min(room * ALWAYS_PART)),
        };
        least + 2.0 * PAD
    }
}

/// One name for the whole run of the program, however often it is asked for.
fn kept(name: &str) -> &'static str {
    static NAMES: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    // A thread that stopped in here left whole names.
    let mut names = NAMES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(known) = names.get(name) {
        return known;
    }
    let new: &'static str = Box::leak(name.into());
    names.insert(new);
    new
}

/// The columns that fit into `room`, by their place, with their widths. `chosen` says whether the person wants an optional one. The
/// optional ones that don't fit go, from the right.
pub fn fit(columns: &[Column], chosen: impl Fn(&Column) -> bool, room: f32) -> Vec<(usize, f32)> {
    let mut shown: Vec<usize> = (0..columns.len())
        .filter(|i| {
            let c = &columns[*i];
            !c.optional || (room >= c.from && chosen(c))
        })
        .collect();
    let need = |shown: &[usize]| shown.iter().map(|i| columns[*i].least(room)).sum::<f32>();
    while need(&shown) > room {
        let Some(last) = shown.iter().rposition(|i| columns[*i].optional) else {
            // Only those that are always shown are left: each gives up the same part.
            let part = room / need(&shown);
            return shown.into_iter().map(|i| (i, columns[i].least(room) * part)).collect();
        };
        shown.remove(last);
    }
    // The shares divide what is left. One that would get less than its least width keeps that, and the others divide the rest again.
    let mut widths: Vec<(usize, f32)> = shown.into_iter().map(|i| (i, columns[i].least(room))).collect();
    let share = |i: usize| match columns[i].width {
        Width::Fixed(_) => 0.0,
        Width::Share { share, .. } => share,
    };
    let mut held: Vec<usize> = widths.iter().map(|w| w.0).filter(|i| share(*i) == 0.0).collect();
    loop {
        let taken: f32 = widths.iter().filter(|w| held.contains(&w.0)).map(|w| w.1).sum();
        let all: f32 = widths.iter().filter(|w| !held.contains(&w.0)).map(|w| share(w.0)).sum();
        if all == 0.0 {
            return widths;
        }
        let one = (room - taken) / all;
        let before = held.len();
        held.extend(
            widths
                .iter()
                .map(|w| w.0)
                .filter(|i| !held.contains(i) && share(*i) * one < columns[*i].least(room))
                .collect::<Vec<_>>(),
        );
        if held.len() == before {
            for (i, width) in widths.iter_mut().filter(|w| !held.contains(&w.0)) {
                *width = share(*i) * one;
            }
            return widths;
        }
    }
}

/// The columns of a table that scrolls sideways, with their widths. None goes away: when they need more than `room`, each has its own width and
/// the table is wider than its view. Else they share the room as in [`fit`].
pub fn side_by_side(columns: &[Column], chosen: impl Fn(&Column) -> bool, room: f32) -> Vec<(usize, f32)> {
    let all: Vec<Column> = columns.iter().map(|c| c.clone().from_width(0.0)).collect();
    let shown = all.iter().enumerate().filter(|(_, c)| !c.optional || chosen(c));
    let widths: Vec<(usize, f32)> = shown.map(|(i, c)| (i, c.least(f32::INFINITY))).collect();
    if widths.iter().map(|w| w.1).sum::<f32>() > room {
        return widths;
    }
    fit(&all, chosen, room)
}
