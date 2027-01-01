//! The rows of a table that is read as a whole: words in cells, in one list or in groups that fold.

use super::parts::{badge, Tone};
use super::words::Short;
use crate::data::{self, Asked, Came, Question};
use gpui::number::Region;
use gpui::prelude::FluentBuilder;
use gpui::table::{Branch, Column, Order, Rows, Sort, Table, Width};
use gpui::theme::Theme;
use gpui::tip::tip;
use gpui::{
    div, px, AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window,
};
use std::cmp::Ordering;
use std::collections::HashSet;

/// How a cell looks.
#[derive(Debug, Clone, PartialEq)]
enum Look {
    Words,
    Badge(Tone),
    /// The name of a file, and its folder behind it.
    File(usize),
    /// A value that need not be there or be known.
    Short(Short),
}

/// What stands in a cell, and what it is sorted by.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Cell {
    words: SharedString,
    /// `None`: words, or no number.
    number: Option<f64>,
    look: Look,
}

impl Cell {
    /// Its words.
    pub fn says(&self) -> &str {
        &self.words
    }
}

/// Words, sorted by the alphabet.
pub(crate) fn words(words: impl Into<SharedString>) -> Cell {
    Cell {
        words: words.into(),
        number: None,
        look: Look::Words,
    }
}

/// A number, as a person reads it.
pub(crate) fn number(value: f64, says: impl FnOnce(f64) -> String) -> Cell {
    Cell {
        number: Some(value),
        ..words(says(value))
    }
}

/// Words that need not be there or be known.
pub(crate) fn short(short: Short) -> Cell {
    Cell {
        look: Look::Short(short.clone()),
        ..words(short.text())
    }
}

/// A number, or why nobody knows it.
pub(crate) fn number_or(value: Option<f64>, why: &'static str, says: impl FnOnce(f64) -> String) -> Cell {
    Cell {
        number: value,
        ..short(Short::or(value.map(says), why))
    }
}

/// Words that stand out.
pub(crate) fn marked(said: &'static str, tone: Tone) -> Cell {
    Cell {
        look: Look::Badge(tone),
        ..words(said)
    }
}

/// The path of a file: its name comes first, and the whole path is copied.
pub(crate) fn file(path: &str) -> Cell {
    Cell {
        look: Look::File(name_at(path)),
        ..words(path.to_owned())
    }
}

/// Where the name begins in a path of any system.
fn name_at(path: &str) -> usize {
    path.trim_end_matches(['/', '\\']).rfind(['/', '\\']).map_or(0, |i| i + 1)
}

/// A path as its cell shows it: the name, always whole, and its folder, cut in the middle when it is long.
fn name_and_folder(path: &str, name: usize) -> (String, String) {
    let (folder, name) = path.split_at(name);
    (name.into(), middle(folder.trim_end_matches(['/', '\\']), 56))
}

/// The name at the end of a path.
pub(crate) fn name_of(path: &str) -> &str {
    &path[name_at(path)..]
}

/// The first and the last part of a long text.
pub(crate) fn middle(text: &str, most: usize) -> String {
    let long = text.chars().count();
    if long <= most {
        return text.into();
    }
    let last = (most.saturating_sub(1) * 3).div_ceil(5);
    let first = most.saturating_sub(1 + last);
    let end: String = text.chars().skip(long - last).collect();
    format!("{}…{end}", text.chars().take(first).collect::<String>())
}

/// A row: a cell for each column.
pub(crate) type Line = Vec<Cell>;

/// Rows that stand together.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Group {
    /// The words above them. `None`: the table has no groups.
    pub heading: Option<String>,
    pub lines: Vec<Line>,
}

/// The rows as the table shows them.
pub(crate) struct Lines {
    /// The ids of the columns, in the order of the cells.
    columns: Vec<&'static str>,
    groups: Vec<Group>,
    folded: HashSet<usize>,
    /// The group, and the line in it; `None` is the heading.
    shown: Vec<(usize, Option<usize>)>,
    sort: Option<Sort>,
    search: String,
}

impl Lines {
    fn arrange(&mut self) {
        let wanted = self.search.trim().to_lowercase();
        let by = self
            .sort
            .and_then(|s| Some((self.columns.iter().position(|c| *c == s.column)?, s.order)));
        self.shown.clear();
        for (g, group) in self.groups.iter().enumerate() {
            if group.heading.is_some() {
                self.shown.push((g, None));
            }
            if self.folded.contains(&g) {
                continue;
            }
            let mut lines: Vec<usize> = (0..group.lines.len()).collect();
            if !wanted.is_empty() {
                lines.retain(|i| group.lines[*i].iter().any(|c| c.words.to_lowercase().contains(&wanted)));
            }
            if let Some((column, order)) = by {
                lines.sort_by(|a, b| compare(&group.lines[*a], &group.lines[*b], column, order));
            }
            self.shown.extend(lines.into_iter().map(|i| (g, Some(i))));
        }
    }

    fn at(&self, place: u64) -> Option<(usize, Option<usize>)> {
        self.shown.get(usize::try_from(place).ok()?).copied()
    }

    /// A row by its key, however the rows are sorted.
    pub fn line(&self, key: &(usize, Option<usize>)) -> Option<&Line> {
        self.groups.get(key.0)?.lines.get(key.1?)
    }

    fn cell_at(&self, place: u64, column: &'static str) -> Option<&Cell> {
        let (group, line) = self.at(place)?;
        let column = self.columns.iter().position(|c| *c == column)?;
        self.groups[group].lines[line?].get(column)
    }
}

/// ", 12 more are not.": how many a cut list leaves out.
pub(crate) fn left_out(more: u32, region: &Region) -> String {
    let are = if more == 1 { "is" } else { "are" };
    format!(", {} more {are} not.", region.number(more.into(), 0))
}

/// The numbers in a text and what stands between them, so that 3.9 comes before 3.10.
fn parts(text: &str) -> Vec<(String, u128)> {
    let mut parts = vec![(String::new(), 0_u128)];
    let mut digits = false;
    for c in text.chars() {
        if let Some(digit) = c.to_digit(10) {
            if let Some((_, number)) = parts.last_mut() {
                *number = number.saturating_mul(10).saturating_add(digit.into());
            }
        } else {
            if digits {
                parts.push((String::new(), 0));
            }
            if let Some((words, _)) = parts.last_mut() {
                words.push(c);
            }
        }
        digits = c.is_ascii_digit();
    }
    parts
}

/// By a column; those that are alike by the first one.
fn compare(a: &Line, b: &Line, column: usize, order: Order) -> Ordering {
    let turned = |o: Ordering| if order == Order::Down { o.reverse() } else { o };
    let alphabet = |column: usize| {
        let of = |line: &Line| line.get(column).map(|c| parts(&c.words.to_lowercase()));
        of(a).cmp(&of(b))
    };
    let number = |line: &Line| line.get(column).and_then(|c| c.number);
    // What there is none of and what isn't known stand last, whichever way the table is sorted.
    let rank = |line: &Line| match line.get(column).map(|c| &c.look) {
        Some(Look::Short(short)) => short.rank(),
        _ => 0,
    };
    let first = match (number(a), number(b)) {
        (Some(a), Some(b)) => turned(a.total_cmp(&b)),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) if column == 0 => turned(alphabet(0)),
        (None, None) => turned(alphabet(column)),
    };
    rank(a).cmp(&rank(b)).then(first).then_with(|| alphabet(0))
}

impl Rows for Lines {
    type Key = (usize, Option<usize>);

    fn count(&self) -> u64 {
        self.shown.len() as u64
    }

    fn key(&self, place: u64) -> Option<Self::Key> {
        self.at(place)
    }

    fn place(&self, key: &Self::Key) -> Option<u64> {
        self.shown.iter().position(|at| at == key).map(|p| p as u64)
    }

    fn text(&self, place: u64, column: &'static str, _: &App) -> SharedString {
        match self.at(place) {
            Some((group, None)) if self.columns.first() == Some(&column) => self.groups[group].heading.clone().unwrap_or_default().into(),
            _ => self.cell_at(place, column).map(|c| c.words.clone()).unwrap_or_default(),
        }
    }

    fn cell(&self, place: u64, column: &'static str, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let cell = self.cell_at(place, column)?;
        match &cell.look {
            Look::Words => None,
            Look::Short(short) => short.cell(cx),
            Look::Badge(tone) => Some(badge(cell.words.clone(), *tone, cx).into_any_element()),
            Look::File(name) => {
                let (name, folder) = name_and_folder(&cell.words, *name);
                let t = Theme::get(cx);
                let row = div()
                    .id("file")
                    .tooltip(tip(cell.words.clone()))
                    .flex()
                    .items_center()
                    .gap(t.space.s2)
                    .min_w(px(0.0))
                    .child(div().min_w(px(0.0)).truncate().child(name))
                    .when(!folder.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_color(t.colors.text_muted)
                                .child(folder),
                        )
                    });
                Some(row.into_any_element())
            }
        }
    }

    fn sort(&mut self, by: Sort, _: &mut App) {
        self.sort = Some(by);
        self.arrange();
    }

    fn branch(&self, place: u64) -> Option<Branch> {
        let (group, line) = self.at(place)?;
        self.groups[group].heading.as_ref()?;
        Some(Branch {
            level: usize::from(line.is_some()),
            open: line.is_none().then(|| !self.folded.contains(&group)),
            heading: line.is_none(),
        })
    }

    fn toggle(&mut self, place: u64, _: &mut App) {
        if let Some((group, None)) = self.at(place) {
            if !self.folded.remove(&group) {
                self.folded.insert(group);
            }
            self.arrange();
        }
    }
}

/// A table of the page.
pub(crate) type List = Entity<Table<Lines>>;

/// A table with these columns, without rows yet.
pub(crate) fn list(columns: Vec<Column>, sort: Option<Sort>, empty: &'static str, cx: &mut App) -> List {
    let lines = Lines {
        columns: columns.iter().map(|c| c.id).collect(),
        groups: Vec::new(),
        folded: HashSet::new(),
        shown: Vec::new(),
        sort,
        search: String::new(),
    };
    cx.new(|cx: &mut Context<Table<Lines>>| {
        let table = Table::new(lines, columns, cx).empty(empty);
        match sort {
            Some(by) => table.sorted(by),
            None => table,
        }
    })
}

/// The last answer, to make the rows of a table from it. How old it is is said by [`Asked::draw`], and the table stands only in that.
pub(crate) fn answered<'a, Q: Question>(asked: &'a Entity<Asked<Q>>, cx: &'a App) -> Option<&'a Q::Answer> {
    data::all(asked.read(cx)).shows(&data::standing(cx)).however_old()
}

/// Calls `sees` after each answer, and draws it again when anything about the question changes.
pub(super) fn hears<V: 'static, Q: Question>(
    asked: &Entity<Asked<Q>>,
    sees: fn(&mut V, &mut Context<V>),
    cx: &mut Context<V>,
) -> [Subscription; 2] {
    let came = cx.subscribe(asked, move |page, _, _: &Came, cx| sees(page, cx));
    [came, cx.observe(asked, |_, _, cx| cx.notify())]
}

/// What a table does with its rows.
pub(crate) trait Holds {
    /// Other rows. Every group is open, and nothing is selected: a place in the old rows says nothing about the new ones.
    fn holds(&self, groups: Vec<Group>, cx: &mut App);
    /// Rows without groups.
    fn holds_lines(&self, lines: Vec<Line>, cx: &mut App) {
        self.holds(vec![Group { heading: None, lines }], cx);
    }
    /// Only the rows with this text.
    fn searches(&self, text: &str, cx: &mut App);
    /// Opens every group, or folds all of them.
    fn opens_all(&self, open: bool, cx: &mut App);
    /// How many rows it shows.
    fn shows(&self, cx: &App) -> u64;
}

impl Holds for List {
    fn holds(&self, groups: Vec<Group>, cx: &mut App) {
        self.update(cx, |table, cx| {
            table.select(None, cx);
            table.change(cx, |lines| {
                lines.groups = groups;
                lines.folded.clear();
                lines.arrange();
            });
        });
    }

    fn searches(&self, text: &str, cx: &mut App) {
        self.update(cx, |table, cx| {
            table.change(cx, |lines| {
                lines.search = text.into();
                lines.arrange();
            });
        });
    }

    fn opens_all(&self, open: bool, cx: &mut App) {
        self.update(cx, |table, cx| {
            table.change(cx, |lines| {
                lines.folded = if open { HashSet::new() } else { (0..lines.groups.len()).collect() };
                lines.arrange();
            });
        });
    }

    fn shows(&self, cx: &App) -> u64 {
        self.read(cx).rows().count()
    }
}

/// A column of this many pixels.
pub(crate) fn fixed(id: &'static str, title: &'static str, pixels: f32) -> Column {
    Column::new(id, title).width(Width::Fixed(pixels))
}

/// A column that shares what the others leave.
pub(crate) fn wide(id: &'static str, title: &'static str, share: f32) -> Column {
    Column::new(id, title).width(Width::Share { share, least: 140.0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_folder_is_cut_in_the_middle_and_the_name_stays_whole() {
        let shown = |path: &str| name_and_folder(path, name_at(path));
        assert_eq!(shown("/usr/bin/top"), ("top".into(), "/usr/bin".into()));
        assert_eq!(shown(r"C:\Tools\top.exe"), ("top.exe".into(), r"C:\Tools".into()));
        assert_eq!(shown("top"), ("top".into(), String::new()));
        let name = "a-program-with-a-name-that-is-longer-than-the-room-for-its-whole-folder";
        let long = format!("/first/{}/last", "x".repeat(80));
        let (file, folder) = shown(&format!("{long}/{name}"));
        assert_eq!(file, name);
        assert_eq!(folder.chars().count(), 56);
        assert!(
            folder.starts_with("/first/") && folder.contains('…') && folder.ends_with("/last"),
            "{folder}"
        );
    }

    #[test]
    fn what_is_not_known_stands_last_in_either_order() {
        let cells = || {
            [
                number_or(None, "No tool.", |n| n.to_string()),
                number_or(Some(2.0), "No tool.", |n| n.to_string()),
                short(Short::Nothing),
                number_or(Some(10.0), "No tool.", |n| n.to_string()),
            ]
        };
        let sorted = |order| {
            let mut lines = cells().map(|cell| vec![cell]);
            lines.sort_by(|a, b| compare(a, b, 0, order));
            lines.map(|line| line[0].says().to_owned())
        };
        assert_eq!(sorted(Order::Up), ["2", "10", "–", "not known"]);
        assert_eq!(sorted(Order::Down), ["10", "2", "–", "not known"]);
    }

    #[test]
    fn numbers_in_a_text_are_sorted_as_numbers() {
        let mut versions = ["3.10", "3.9.2", "beta", "3.9", "12", "3.09", "3.10-rc1"].map(|v| vec![words(v)]);
        versions.sort_by(|a, b| compare(a, b, 0, Order::Up));
        let sorted: Vec<_> = versions.iter().map(|v| v[0].words.to_string()).collect();
        assert_eq!(sorted, ["3.9", "3.09", "3.9.2", "3.10", "3.10-rc1", "12", "beta"]);
        assert_eq!(parts(&"9".repeat(60))[0].1, u128::MAX, "a long row of digits is only large");
    }
}
