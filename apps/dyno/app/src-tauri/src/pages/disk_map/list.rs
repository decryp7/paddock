//! What is in the folder, as rows: each with its size, so that nothing is told by a colour or an angle alone.

use super::draw;
use super::model::{opens, Seen};
use super::rings::{Beside, Rings, What};
use super::view::DiskMap;
use super::words;
use crate::data::Of;
use crate::pages::words::Short;
use dyno_core::disk::index::NodeKind;
use dyno_core::time::Timestamp;
use gpui::component::{Icon, IconName};
use gpui::menu::Entry;
use gpui::number::Region;
use gpui::prelude::FluentBuilder;
use gpui::table::{Column, Order, Rows, Sort, Width};
use gpui::theme::Theme;
use gpui::tip::tip;
use gpui::{
    div, px, relative, AnyElement, App, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, WeakEntity, Window,
};
use jiff::tz::TimeZone;
use std::collections::HashSet;

/// One row.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Thing {
    pub what: What,
    pub name: String,
    /// A word beside the name, and what it means.
    pub tag: Option<(&'static str, &'static str)>,
    folder: bool,
    /// `None`: nobody knows it here. The words of [`Thing::why`] say why.
    pub bytes: Option<u64>,
    pub items: Option<u64>,
    changed: Option<Timestamp>,
    /// The part of the rings that it is; `None` where they don't show it by itself.
    colored: Option<Option<usize>>,
    pub opens: bool,
}

impl Thing {
    /// Why a number of this row isn't known.
    fn why(&self) -> &'static str {
        match self.what {
            What::Node(_) => self.tag.map_or("The map has no date for it.", |(_, why)| why),
            _ => "It was not read, so nobody has counted what is in it.",
        }
    }

    /// What stands in a column; `of` is what the shares are parts of.
    fn short(&self, column: &str, of: u64, region: &Region) -> Short {
        let known = |words: Option<String>| Short::or(words, self.why());
        match column {
            "name" => Short::Says(match self.tag {
                Some((tag, _)) => format!("{} ({tag})", self.name).into(),
                None => self.name.clone().into(),
            }),
            "size" => known(self.bytes.map(|b| words::size(b, region))),
            "share" => known(self.bytes.map(|b| words::share(b, of, region))),
            "items" => known(self.items.map(|n| region.number(n as f64, 0))),
            // Things that were put together have no date of their own.
            _ if !matches!(self.what, What::Node(_)) => Short::Nothing,
            _ => known(self.changed.map(|at| words::day(at, &TimeZone::system(), region))),
        }
    }
}

/// The rows of a folder, the largest first; then what has no name of its own.
pub(super) fn things(seen: &Seen, beside: Beside, rings: Option<&Rings>, leaves_out: &HashSet<u32>, region: &Region) -> Vec<Thing> {
    let level = &seen.level;
    let colored = |what| rings.and_then(|r| r.find(what).map(|i| r.parts[i].branch));
    let nodes = level.children.iter().filter(|c| !leaves_out.contains(&c.id)).map(|c| {
        let known = matches!(c.kind, NodeKind::Folder | NodeKind::File);
        let what = What::Node(c.id);
        Thing {
            what,
            name: c.name.clone(),
            tag: words::tag(c).zip(words::tag_tip(c)),
            folder: c.kind != NodeKind::File,
            bytes: known.then_some(c.bytes),
            items: known.then_some(c.items),
            changed: Some(c.newest_change).filter(|at| known && at.0 > 0),
            colored: colored(what),
            opens: opens(c),
        }
    });
    let rest = |what, name: String, bytes: u64, items| {
        (bytes > 0).then(|| Thing {
            what,
            name,
            tag: None,
            folder: false,
            bytes: Some(bytes),
            items,
            changed: None,
            colored: colored(what),
            opens: matches!(what, What::Small(_)),
        })
    };
    let id = level.node.id;
    let smaller = format!("{} ({})", words::SMALLER, region.number(level.other.count as f64, 0));
    let rests = [
        rest(What::Small(id), smaller, level.other.bytes, Some(level.other.items)),
        rest(What::Loose(id), words::LOOSE.into(), level.loose.bytes, Some(level.loose.items)),
        rest(What::Hidden, words::HIDDEN.into(), beside.hidden, None),
        rest(What::Pending, words::PENDING.into(), beside.pending, None),
    ];
    nodes.chain(rests.into_iter().flatten()).collect()
}

/// The order in which the agent gives them.
pub(super) const LARGEST_FIRST: Sort = Sort {
    column: "size",
    order: Order::Down,
};

/// The places of the rows to show, in their order. What has no name of its own stays at the end.
pub(super) fn arranged(things: &[Thing], by: Sort, search: &str) -> Vec<usize> {
    let search = search.trim().to_lowercase();
    let found = |t: &Thing| search.is_empty() || t.name.to_lowercase().contains(&search);
    let mut places: Vec<_> = (0..things.len()).filter(|i| found(&things[*i])).collect();
    places.sort_by(|a, b| {
        let (a, b) = (&things[*a], &things[*b]);
        let named = |t: &Thing| matches!(t.what, What::Node(_));
        if !named(a) || !named(b) {
            return named(b).cmp(&named(a));
        }
        // What isn't known stands behind what is, whichever way the table is sorted.
        let unknown = |t: &Thing| match by.column {
            "name" => false,
            "items" => t.items.is_none(),
            "changed" => t.changed.is_none(),
            _ => t.bytes.is_none(),
        };
        if unknown(a) || unknown(b) {
            return unknown(a).cmp(&unknown(b));
        }
        let order = match by.column {
            "name" => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            "items" => a.items.cmp(&b.items),
            "changed" => a.changed.cmp(&b.changed),
            _ => a.bytes.cmp(&b.bytes),
        };
        match by.order {
            Order::Up => order,
            Order::Down => order.reverse(),
        }
    });
    places
}

/// The columns; beside the rings there is room for a few.
pub(super) fn columns(beside_rings: bool) -> Vec<Column> {
    let fixed = |id, title: &'static str, width| Column::new(id, title).width(Width::Fixed(width));
    let mut columns = vec![
        Column::new("name", "Name")
            .width(Width::Share { share: 1.0, least: 160.0 })
            .sorts(Order::Up)
            .always(),
        fixed("size", "Size", 76.0).number().sorts(Order::Down).always(),
        fixed("share", "Share", if beside_rings { 60.0 } else { 150.0 })
            .number()
            .about("Of the folder that is shown"),
    ];
    if !beside_rings {
        columns.push(fixed("items", "Items", 90.0).number().sorts(Order::Down));
        columns.push(
            fixed("changed", "Changed", 110.0)
                .sorts(Order::Down)
                .about("The newest change of a file in it"),
        );
    }
    columns
}

/// The rows as the table shows them.
pub(super) struct Things {
    /// The map that they are of.
    map: Option<Of<u64>>,
    all: Vec<Thing>,
    shown: Vec<usize>,
    /// The bytes of the whole folder.
    of: u64,
    sort: Sort,
    search: String,
    /// What the pointer or the keyboard is on in the rings.
    pub marked: Option<What>,
    bars: bool,
    page: WeakEntity<DiskMap>,
}

impl Things {
    pub fn new(bars: bool, page: WeakEntity<DiskMap>) -> Self {
        Self {
            map: None,
            all: Vec::new(),
            shown: Vec::new(),
            of: 0,
            sort: LARGEST_FIRST,
            search: String::new(),
            marked: None,
            bars,
            page,
        }
    }

    pub fn set(&mut self, map: Option<Of<u64>>, all: Vec<Thing>, of: u64) {
        (self.map, self.all, self.of) = (map, all, of);
        self.arrange();
    }

    /// How many rows there are, found or not.
    pub fn read(&self) -> u64 {
        self.all.len() as u64
    }

    pub fn search(&mut self, text: &str) {
        self.search = text.into();
        self.arrange();
    }

    fn arrange(&mut self) {
        self.shown = arranged(&self.all, self.sort, &self.search);
    }

    fn thing(&self, place: u64) -> Option<&Thing> {
        self.all.get(*self.shown.get(usize::try_from(place).ok()?)?)
    }

    pub fn find(&self, what: What) -> Option<&Thing> {
        self.all.iter().find(|t| t.what == what)
    }

    fn name(&self, thing: &Thing, cx: &App) -> AnyElement {
        let t = Theme::get(cx);
        let c = &t.colors;
        let what = thing.what;
        let swatch = thing.colored.map(|branch| {
            let color = draw::color(branch, 1, false, t);
            let square = div().flex_none().size(px(10.0)).rounded(t.radius.tag);
            match what {
                What::Hidden | What::Pending => square.border_1().border_color(c.text_muted).bg(draw::fill(what, color, t)),
                _ => square.bg(color),
            }
        });
        let icon = matches!(what, What::Node(_)).then(|| {
            let icon = if thing.folder { IconName::Folder } else { IconName::File };
            Icon::new(icon).flex_none().size(px(14.0)).text_color(c.text_muted)
        });
        let (over, left) = (self.page.clone(), self.page.clone());
        div()
            .id(SharedString::from(format!("thing-{what:?}")))
            .debug_selector(move || format!("thing-{what:?}"))
            .size_full()
            .flex()
            .items_center()
            .gap(t.space.s2)
            .on_hover(move |on, _, cx| {
                let page = if *on { &over } else { &left };
                // conformance: dropped-error — a page that is gone marks nothing
                let _ = page.update(cx, |page, cx| page.points_at(what, *on, cx));
            })
            .children(swatch)
            .children(icon)
            .child(
                div()
                    .min_w(px(0.0))
                    .truncate()
                    .when(self.marked == Some(what), |d| d.font_weight(FontWeight::SEMIBOLD).underline())
                    .child(thing.name.clone()),
            )
            .children(thing.tag.map(|(tag, means)| {
                div()
                    .id("tag")
                    .tooltip(tip(means))
                    .flex_none()
                    .px(t.space.s1)
                    .rounded(t.radius.tag)
                    .bg(c.warning_tint)
                    .text_color(c.warning)
                    .text_size(t.text.caption.size)
                    .child(tag)
            }))
            .into_any_element()
    }

    fn share_bar(&self, what: What, bytes: u64, text: SharedString, cx: &App) -> AnyElement {
        let t = Theme::get(cx);
        let part = if self.of == 0 {
            0.0
        } else {
            (bytes as f64 / self.of as f64).min(1.0) as f32
        };
        let full = div()
            .h_full()
            .w(relative(part))
            .rounded(t.radius.pill)
            .bg(draw::fill(what, t.accent.control, t))
            // It has the colour of the empty bar.
            .when(what == What::Pending, |d| d.border_1().border_color(t.colors.text_muted));
        let bar = div().w(px(72.0)).h(px(6.0)).rounded(t.radius.pill).bg(t.colors.surface_2);
        div()
            .flex()
            .items_center()
            .gap(t.space.s2)
            .child(bar.child(full))
            .child(div().w(px(44.0)).flex().justify_end().child(text))
            .into_any_element()
    }
}

impl Rows for Things {
    type Key = What;
    const MENU: bool = true;

    fn count(&self) -> u64 {
        self.shown.len() as u64
    }

    fn key(&self, place: u64) -> Option<What> {
        self.thing(place).map(|t| t.what)
    }

    fn place(&self, key: &What) -> Option<u64> {
        self.shown.iter().position(|i| self.all[*i].what == *key).map(|p| p as u64)
    }

    fn text(&self, place: u64, column: &'static str, cx: &App) -> SharedString {
        let short = self.thing(place).map(|thing| thing.short(column, self.of, Region::get(cx)));
        short.map(|short| short.text()).unwrap_or_default()
    }

    fn cell(&self, place: u64, column: &'static str, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let thing = self.thing(place)?;
        match column {
            "name" => Some(self.name(thing, cx)),
            "share" if self.bars && thing.bytes.is_some() => {
                Some(self.share_bar(thing.what, thing.bytes?, self.text(place, column, cx), cx))
            }
            _ => match thing.short(column, self.of, Region::get(cx)) {
                Short::Says(_) => None,
                short => Some(short.draw(cx)),
            },
        }
    }

    fn sort(&mut self, by: Sort, _: &mut App) {
        self.sort = by;
        self.arrange();
    }

    fn menu(&self, key: &What, cx: &App) -> Vec<Entry> {
        let bytes = self.find(*key).and_then(|t| t.bytes);
        let opens = self.find(*key).is_some_and(|t| t.opens);
        entries(
            self.map.clone(),
            *key,
            opens,
            bytes.map(|b| words::size(b, Region::get(cx))),
            &self.page,
        )
    }
}

/// What can be done with a row, or with a part of the rings. `map` is the one it stands in: another one uses the same numbers
/// for other files.
pub(super) fn entries(map: Option<Of<u64>>, what: What, opens: bool, size: Option<String>, page: &WeakEntity<DiskMap>) -> Vec<Entry> {
    let entry = |id: &'static str, label: &'static str, does: fn(&mut DiskMap, What, &mut gpui::Context<DiskMap>)| {
        let (page, map) = (page.clone(), map.clone());
        Entry::new(label, move |_, cx| {
            // conformance: dropped-error — the menu closes with its page
            let _ = page.update(cx, |page, cx| page.does_in(map.as_ref(), what, does, cx));
        })
        .id(id)
    };
    let mut entries = Vec::new();
    if opens {
        entries.push(entry("menu-open", "Open", DiskMap::opens));
    }
    if matches!(what, What::Node(_)) {
        entries.push(entry("menu-reveal", words::REVEAL, DiskMap::reveals));
        entries.push(entry("menu-path", "Copy path", DiskMap::copies_path));
    }
    if let Some(size) = size {
        let page = page.clone();
        entries.push(Entry::new("Copy size", move |_, cx| {
            // conformance: dropped-error — the menu closes with its page
            let _ = page.update(cx, |page, cx| page.copies(size.clone(), "Size copied", cx));
        }));
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::super::tests::{british, done, id, page};
    use super::*;

    fn rows(beside: Beside, leaves_out: &HashSet<u32>) -> Vec<Thing> {
        let model = page(vec![done(1)]);
        let seen = model.seen.unwrap();
        let rings = Rings::new(&seen.rings.as_ref().unwrap().root, beside);
        things(&seen, beside, Some(&rings), leaves_out, &british())
    }

    fn names(rows: &[Thing], column: &'static str, order: Order, search: &str) -> Vec<String> {
        let by = Sort { column, order };
        arranged(rows, by, search).into_iter().map(|i| rows[i].name.clone()).collect()
    }

    #[test]
    fn what_has_no_name_of_its_own_stays_at_the_end() {
        let rows = rows(Beside { hidden: 5000, pending: 0 }, &HashSet::new());
        let last = ["Smaller things (1)", "Hidden space"];
        for (column, order, first) in [
            ("size", Order::Down, ["Work", "Music", "Photos"]),
            ("size", Order::Up, ["Photos", "Music", "Work"]),
            ("name", Order::Up, ["Music", "Photos", "Work"]),
            ("items", Order::Down, ["Work", "Music", "Photos"]),
        ] {
            assert_eq!(names(&rows, column, order, ""), [&first[..], &last[..]].concat(), "{column}");
        }
        assert_eq!(names(&rows, "size", Order::Down, " uS "), ["Music"]);
        assert_eq!(names(&rows, "size", Order::Down, "hidden"), ["Hidden space"]);
    }

    #[test]
    fn a_row_has_the_colour_of_its_part_and_opens_like_it() {
        let rows = rows(Beside { hidden: 5000, pending: 0 }, &HashSet::new());
        let of = |t: &Thing| (t.name.clone(), t.colored, t.opens);
        let expected = [
            ("Work", Some(Some(0)), true),
            ("Music", Some(Some(1)), true),
            ("Photos", Some(Some(2)), true),
            ("Smaller things (1)", Some(None), true),
            ("Hidden space", Some(None), false),
        ];
        let expected = expected.map(|(name, colored, opens)| (name.to_string(), colored, opens));
        assert_eq!(rows.iter().map(of).collect::<Vec<_>>(), expected);
    }

    /// A folder that could not be read has bytes that were counted before the refusal, or none: neither is its size.
    #[test]
    fn a_folder_that_could_not_be_read_has_no_size() {
        let mut seen = page(vec![done(1)]).seen.unwrap();
        seen.level.children[0].kind = NodeKind::Unreadable;
        seen.level.children[1].kind = NodeKind::MountPoint;
        let rows = things(&seen, Beside::default(), None, &HashSet::new(), &british());
        let known: Vec<_> = rows[..3]
            .iter()
            .map(|t| (t.bytes.is_some(), t.items.is_some(), t.changed.is_some()))
            .collect();
        assert_eq!(known, [(false, false, false), (false, false, false), (true, true, true)]);
    }

    /// A folder that could not be read is neither empty nor the smallest one.
    #[test]
    fn what_is_not_known_says_why_and_stands_last_in_either_order() {
        let mut seen = page(vec![done(1)]).seen.unwrap();
        seen.level.children[0].kind = NodeKind::Unreadable;
        seen.level.children[1].newest_change = Timestamp(0);
        let beside = Beside { hidden: 5000, pending: 0 };
        let rows = things(&seen, beside, None, &HashSet::new(), &british());
        let unread = rows[0].name.clone();
        for order in [Order::Up, Order::Down] {
            assert_eq!(
                names(&rows, "size", order, "")[2],
                unread,
                "behind the known ones, before what has no name"
            );
        }
        let short = |row: &Thing, column| row.short(column, 100, &british());
        let why = |row: &Thing| Short::NotKnown(row.tag.unwrap().1.into());
        assert_eq!(
            ["size", "share", "items", "changed"].map(|c| short(&rows[0], c)),
            [(); 4].map(|()| why(&rows[0]))
        );
        assert_eq!(short(&rows[1], "changed"), Short::NotKnown("The map has no date for it.".into()));
        let hidden = rows.last().unwrap();
        assert_eq!(short(hidden, "changed"), Short::Nothing);
        assert!(matches!(short(hidden, "items"), Short::NotKnown(_)) && matches!(short(hidden, "size"), Short::Says(_)));
    }

    #[test]
    fn what_the_rings_show_is_left_out_of_the_small_things() {
        let drawn = HashSet::from([id("Work"), id("Music")]);
        let rows = rows(Beside::default(), &drawn);
        assert_eq!(names(&rows, "size", Order::Down, ""), ["Photos", "Smaller things (1)"]);
    }
}
