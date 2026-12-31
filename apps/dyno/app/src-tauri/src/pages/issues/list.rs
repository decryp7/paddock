//! The two lists of the page, as the kit's table shows them.

use super::log::Log;
use super::model::{self, rows, Look, Row};
use super::programs::Unusual;
use crate::data;
use crate::pages::lines::{fixed, wide};
use crate::pages::parts::row;
use crate::pages::words::{count, moment};
use dyno_core::health::Severity;
use dyno_core::issues::Issue;
use dyno_core::unusual::UnusualItem;
use gpui::menu::Entry;
use gpui::number::Region;
use gpui::table::{Branch, Column, Rows};
use gpui::theme::Theme;
use gpui::{div, px, AnyElement, App, ClipboardItem, Context, Div, IntoElement, ParentElement, SharedString, Styled, WeakEntity, Window};
use jiff::civil::Date;
use jiff::tz::TimeZone;
use std::collections::HashSet;

/// The severity as a dot. The word for the kind stands beside it.
pub(super) fn dot(severity: Severity, cx: &App) -> Div {
    let c = Theme::get(cx).colors;
    let color = match severity {
        Severity::Critical => c.danger,
        Severity::Warning => c.warning,
        Severity::Info => c.info,
    };
    div().flex_none().size(px(8.0)).rounded_full().bg(color)
}

pub(super) fn issue_columns() -> Vec<Column> {
    vec![
        fixed("time", "Time", 96.0).always(),
        fixed("kind", "Kind", 180.0).always(),
        wide("about", "App or event", 1.2).always(),
        wide("details", "Details", 2.0).from_width(640.0),
    ]
}

/// What a row of the issues is known by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Key {
    Day(Option<Date>),
    /// By its id, so that it stays the same one while newer ones come.
    Issue(String),
}

/// The issues under their days.
pub(super) struct Issues {
    issues: Vec<Issue>,
    /// There are older ones, which are not listed.
    is_cut: bool,
    pub look: Look,
    folded: HashSet<Option<Date>>,
    shown: Vec<Row>,
    zone: TimeZone,
    page: WeakEntity<Log>,
}

impl Issues {
    pub fn new(page: WeakEntity<Log>) -> Self {
        Self {
            issues: Vec::new(),
            is_cut: false,
            look: Look::default(),
            folded: HashSet::new(),
            shown: Vec::new(),
            zone: TimeZone::system(),
            page,
        }
    }

    pub fn holds(&mut self, issues: Vec<Issue>, is_cut: bool) {
        (self.issues, self.is_cut) = (issues, is_cut);
        self.arrange();
    }

    pub fn looks(&mut self, change: impl FnOnce(&mut Look)) {
        change(&mut self.look);
        self.arrange();
    }

    fn arrange(&mut self) {
        self.shown = rows(&self.issues, &self.look, &self.folded, &self.zone);
    }

    /// No issue is in sight, not even under a folded day.
    pub fn is_empty(&self) -> bool {
        self.shown.is_empty()
    }

    pub fn issue(&self, id: &str) -> Option<&Issue> {
        self.issues.iter().find(|i| i.id == id)
    }

    fn at(&self, place: u64) -> Option<Row> {
        self.shown.get(usize::try_from(place).ok()?).copied()
    }
}

impl Rows for Issues {
    type Key = Key;
    const MENU: bool = true;

    fn count(&self) -> u64 {
        self.shown.len() as u64
    }

    fn key(&self, place: u64) -> Option<Key> {
        Some(match self.at(place)? {
            Row::Day(day, _) => Key::Day(day),
            Row::At(i) => Key::Issue(self.issues.get(i)?.id.clone()),
        })
    }

    fn place(&self, key: &Key) -> Option<u64> {
        let is = |row: &Row| match (row, key) {
            (Row::Day(day, _), Key::Day(wanted)) => day == wanted,
            (Row::At(i), Key::Issue(id)) => self.issues.get(*i).is_some_and(|issue| issue.id == *id),
            _ => false,
        };
        self.shown.iter().position(is).map(|p| p as u64)
    }

    fn text(&self, place: u64, column: &'static str, cx: &App) -> SharedString {
        let region = Region::get(cx);
        let issue = match self.at(place) {
            Some(Row::Day(day, many)) if column == "time" => {
                let today = model::day(data::standing(cx).time(), &self.zone);
                let named = model::day_named(day, today, region);
                // Older issues of the last day that is listed may be missing.
                let least = if self.is_cut && self.issues.last().is_some_and(|i| model::day(i.at, &self.zone) == day) {
                    "at least "
                } else {
                    ""
                };
                return format!("{named} · {least}{}", count(many as u64, "issue", "issues", region)).into();
            }
            Some(Row::At(i)) => self.issues.get(i),
            _ => None,
        };
        let Some(issue) = issue else {
            return SharedString::default();
        };
        match column {
            // Its day stands above it.
            "time" => moment(issue.at, issue.at, &self.zone, region).into(),
            "kind" => issue.kind.label().into(),
            "about" => model::about(issue).to_owned().into(),
            "details" => model::detail(issue).to_owned().into(),
            _ => SharedString::default(),
        }
    }

    fn cell(&self, place: u64, column: &'static str, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let Row::At(i) = self.at(place)? else { return None };
        let issue = self.issues.get(i).filter(|_| column == "kind")?;
        let word = div().min_w(px(0.0)).truncate().child(issue.kind.label());
        let cell = row(Theme::get(cx).space.s2)
            .min_w(px(0.0))
            .child(dot(issue.severity, cx))
            .child(word);
        Some(cell.into_any_element())
    }

    fn branch(&self, place: u64) -> Option<Branch> {
        Some(match self.at(place)? {
            Row::Day(day, _) => Branch {
                level: 0,
                open: Some(!self.folded.contains(&day)),
                heading: true,
            },
            Row::At(_) => Branch {
                level: 1,
                ..Branch::default()
            },
        })
    }

    fn toggle(&mut self, place: u64, _: &mut App) {
        if let Some(Row::Day(day, _)) = self.at(place) {
            if !self.folded.remove(&day) {
                self.folded.insert(day);
            }
            self.arrange();
        }
    }

    /// Each entry holds its own issue, also when the list has moved on meanwhile.
    fn menu(&self, key: &Key, cx: &App) -> Vec<Entry> {
        let Key::Issue(id) = key else { return Vec::new() };
        let Some(issue) = self.issue(id) else { return Vec::new() };
        let only = |id: &'static str, label: &'static str, change: Box<dyn Fn(&mut Look)>| {
            let page = self.page.clone();
            // A page that was left has no rows any more.
            Entry::new(label, move |_, cx| {
                gpui::if_there(page.update(cx, |page, cx| page.looks(&change, cx)))
            })
            .id(id)
        };
        let words = model::copied(issue, data::standing(cx).time(), &self.zone, Region::get(cx));
        let (about, text) = (
            SharedString::from(model::about(issue).to_owned()),
            SharedString::from(model::searched(issue)),
        );
        let mut all = vec![
            copies("copy-issue", "Copy details", words),
            Entry::new("Search the web…", move |window, cx| {
                crate::dialogs::search_the_web_for(about.clone(), text.clone(), window, cx)
            })
            .id("search-issue"),
        ];
        if !issue.app.is_empty() {
            let app = issue.app.clone();
            all.push(only(
                "only-app",
                "Only this app",
                Box::new(move |look| look.app = Some(app.clone())),
            ));
        }
        let kind = issue.kind;
        all.push(only("only-kind", "Only this kind", Box::new(move |look| look.kind = Some(kind))));
        all
    }
}

fn copies(id: &'static str, label: &'static str, words: String) -> Entry {
    Entry::new(label, move |_, cx| cx.write_to_clipboard(ClipboardItem::new_string(words.clone()))).id(id)
}

pub(super) fn program_columns() -> Vec<Column> {
    vec![
        wide("program", "Program", 1.0).always(),
        wide("why", "Why", 2.4).always(),
        fixed("first", "First seen", 170.0).from_width(520.0),
        fixed("state", "State", 110.0).from_width(640.0),
    ]
}

/// The new and unusual programs, the most unusual one first.
pub(super) struct Programs {
    items: Vec<UnusualItem>,
    /// Dyno has looked which of them run.
    looked: bool,
    zone: TimeZone,
    page: WeakEntity<Unusual>,
}

impl Programs {
    pub fn new(page: WeakEntity<Unusual>) -> Self {
        Self {
            items: Vec::new(),
            looked: false,
            zone: TimeZone::system(),
            page,
        }
    }

    pub fn holds(&mut self, items: Vec<UnusualItem>, looked: bool) {
        (self.items, self.looked) = (items, looked);
    }

    pub fn item(&self, key: &str) -> Option<&UnusualItem> {
        self.items.iter().find(|i| i.key == key)
    }

    fn at(&self, place: u64) -> Option<&UnusualItem> {
        self.items.get(usize::try_from(place).ok()?)
    }
}

impl Rows for Programs {
    type Key = String;
    const MENU: bool = true;

    fn count(&self) -> u64 {
        self.items.len() as u64
    }

    fn key(&self, place: u64) -> Option<String> {
        self.at(place).map(|i| i.key.clone())
    }

    fn place(&self, key: &String) -> Option<u64> {
        self.items.iter().position(|i| i.key == *key).map(|p| p as u64)
    }

    fn text(&self, place: u64, column: &'static str, cx: &App) -> SharedString {
        let Some(item) = self.at(place) else {
            return SharedString::default();
        };
        match column {
            "program" => item.name.clone().into(),
            "why" => model::why(item).into(),
            "first" => moment(item.first_seen, data::standing(cx).time(), &self.zone, Region::get(cx)).into(),
            "state" => model::runs(item, self.looked).into(),
            _ => SharedString::default(),
        }
    }

    fn menu(&self, key: &String, _: &App) -> Vec<Entry> {
        let Some(item) = self.item(key) else { return Vec::new() };
        let (page, id) = (self.page.clone(), key.clone());
        let details = Entry::new("Details", move |_, cx| {
            // A page that was left has no rows any more.
            gpui::if_there(page.update(cx, |page, cx: &mut Context<Unusual>| page.shows(&id, cx)))
        })
        .id("show-program");
        let name = SharedString::from(item.name.clone());
        let about = name.clone();
        let web = Entry::new("Search the web…", move |window, cx| {
            crate::dialogs::search_the_web(about.clone(), window, cx)
        })
        .id("search-program");
        let mut all = vec![details, web];
        if let Some(path) = item.exe.clone() {
            all.push(copies("copy-path", "Copy path", path.clone()));
            let hash = move |window: &mut Window, cx: &mut App| crate::dialogs::search_the_hash_of(name.clone(), path.clone(), window, cx);
            all.push(Entry::new("Search file hash on VirusTotal…", hash).id("hash-program"));
        }
        all
    }
}
