//! The countries as a table: the same numbers as on the map, and more of them.

use crate::pages::lines::fixed;
use crate::pages::network;
use crate::pages::parts::{badge, Tone};
use dyno_core::geo::CountryCount;
use gpui::button::{Button, Kind};
use gpui::menu::Entry;
use gpui::number::Region;
use gpui::table::{Column, Order, Rows, Sort, Table, Width};
use gpui::{AnyElement, App, IntoElement, SharedString, Window};
use std::cmp::Ordering;

/// Most connections first.
pub(super) const FIRST: Sort = Sort {
    column: "connections",
    order: Order::Down,
};

/// The rows. A row is known by the code of its country, so the chosen one stays the chosen one when the numbers change.
pub(super) struct Countries {
    all: Vec<CountryCount>,
    by: Sort,
}

impl Countries {
    pub fn new() -> Self {
        Self {
            all: Vec::new(),
            by: FIRST,
        }
    }

    pub fn holds(&mut self, all: &[CountryCount]) {
        self.all = all.to_vec();
        self.arrange();
    }

    fn arrange(&mut self) {
        let by = self.by;
        let number = |c: &CountryCount| match by.column {
            "connections" => c.connections,
            "programs" => c.programs,
            "hosts" => c.hosts,
            "flagged" => c.flagged,
            _ => 0,
        };
        let name = |a: &CountryCount, b: &CountryCount| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.code.cmp(&b.code));
        let turned = |o: Ordering| if by.order == Order::Down { o.reverse() } else { o };
        self.all.sort_by(|a, b| match by.column {
            "country" => turned(name(a, b)),
            _ => turned(number(a).cmp(&number(b))).then_with(|| name(a, b)),
        });
    }

    fn at(&self, place: u64) -> Option<&CountryCount> {
        self.all.get(usize::try_from(place).ok()?)
    }
}

pub(super) fn columns() -> Vec<Column> {
    let number = |id, title, wide| fixed(id, title, wide).sorts(Order::Down);
    vec![
        Column::new("country", "Country")
            .width(Width::Share { share: 1.0, least: 160.0 })
            .always()
            .sorts(Order::Up),
        number("connections", "Connections", 112.0).always(),
        number("programs", "Programs", 96.0),
        number("hosts", "Hosts", 80.0),
        number("flagged", "Flagged", 96.0).always(),
        fixed("show", "", 150.0).from_width(620.0),
    ]
}

pub(super) type List = Table<Countries>;

impl Rows for Countries {
    type Key = String;

    fn count(&self) -> u64 {
        self.all.len() as u64
    }

    fn key(&self, place: u64) -> Option<String> {
        self.at(place).map(|c| c.code.clone())
    }

    fn place(&self, key: &String) -> Option<u64> {
        self.all.iter().position(|c| c.code == *key).map(|i| i as u64)
    }

    fn text(&self, place: u64, column: &'static str, cx: &App) -> SharedString {
        let Some(c) = self.at(place) else { return SharedString::default() };
        let number = |n: u32| Region::get(cx).number(n.into(), 0).into();
        match column {
            "country" if c.name == c.code => c.code.clone().into(),
            "country" if c.includes_content_networks => format!("{} ({}), with content networks", c.name, c.code).into(),
            "country" => format!("{} ({})", c.name, c.code).into(),
            "connections" => number(c.connections),
            "programs" => number(c.programs),
            "hosts" => number(c.hosts),
            "flagged" => number(c.flagged),
            _ => SharedString::default(),
        }
    }

    fn cell(&self, place: u64, column: &'static str, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let c = self.at(place)?;
        match column {
            "flagged" if c.flagged > 0 => {
                let words = format!("{}\u{a0}flagged", Region::get(cx).number(c.flagged.into(), 0));
                Some(badge(words, Tone::Warning, cx).into_any_element())
            }
            "show" => {
                let code = c.code.clone();
                let show = Button::new(SharedString::from(format!("show-{code}")), Kind::Quiet, "Show connections")
                    .on_click(move |_, _, cx| network::show_country(&code, cx));
                Some(show.into_any_element())
            }
            _ => None,
        }
    }

    fn sort(&mut self, by: Sort, _: &mut App) {
        self.by = by;
        self.arrange();
    }

    fn menu(&self, code: &String, _: &App) -> Vec<Entry> {
        let code = code.clone();
        vec![Entry::new("Show connections", move |_, cx| network::show_country(&code, cx))]
    }
}
