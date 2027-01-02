//! What is true of every arrangement, without a window: each panel stands exactly once, no group is empty, and every panel is one that the
//! program has. A file is brought to that before anything is opened ([`keep`]).

use super::drafts::{Drafts, Fate, Typed, Way, fate, size};
use super::panel::{Before, NAME};
use super::tree::Anchor;
use super::{Away, MOST_CLOSED, MOST_IN_CLOSED, VERSION};
use gpui::Axis;
use gpui::component::dock::{DockAreaState, DockState, PanelInfo, PanelState};
use paddock_panels::Panel as Id;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// A hidden panel, in a file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct SavedHidden {
    pub(super) panel: Value,
    #[serde(default)]
    pub(super) anchor: Anchor,
}

/// A window with panels that were pulled out, in a file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct SavedWindow {
    pub(super) at: Away,
    pub(super) dock: DockAreaState,
    /// Where its panels were in the dock, by their ids.
    #[serde(default)]
    pub(super) was: BTreeMap<String, Anchor>,
}

/// Where a panel was when it closed, and how it looked. It opens there again, like that. What the person typed in it isn't here, for of
/// these the oldest are forgotten: [`Drafts`] has it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Closed {
    pub(super) id: String,
    /// `None`: in the dock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) away: Option<Away>,
    #[serde(default)]
    pub(super) anchor: Anchor,
    /// Where it stood in a window that was pulled out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) near: Option<Anchor>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub(super) state: Value,
}

/// The saved arrangement: GPUI Kit's own, and what is outside its dock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Saved {
    pub(super) version: u32,
    pub(super) dock: DockAreaState,
    #[serde(default)]
    pub(super) hidden: Vec<SavedHidden>,
    #[serde(default)]
    pub(super) windows: Vec<SavedWindow>,
    /// The one that closed last stands at the end.
    #[serde(default)]
    pub(super) closed: Vec<Closed>,
    /// Also of panels that this program doesn't have.
    #[serde(default, skip_serializing_if = "Drafts::is_empty")]
    pub(super) drafts: Drafts,
}

/// Why an arrangement can't be used.
#[derive(Debug)]
pub(super) enum Unread {
    /// It is of another version, or names none.
    Version(Option<u64>),
    /// It isn't built as one.
    Shape(serde_json::Error),
}

impl std::fmt::Display for Unread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Version(Some(found)) => write!(f, "it is of version {found}, not {VERSION}"),
            Self::Version(None) => f.write_str("it names no version"),
            Self::Shape(e) => write!(f, "it can't be read: {e}"),
        }
    }
}

impl std::error::Error for Unread {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Shape(e) => Some(e),
            Self::Version(_) => None,
        }
    }
}

/// Reads a whole arrangement. The version comes first: another one may be built in any way.
pub(super) fn read(saved: &Value) -> Result<Saved, Unread> {
    let version = saved["version"].as_u64();
    if version != Some(VERSION.into()) {
        return Err(Unread::Version(version));
    }
    Saved::deserialize(saved).map_err(Unread::Shape)
}

/// What was not taken from a file. Written out it has their kinds and never their keys: a key can be the name of a file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct LeftOut {
    /// The program doesn't have them: how many there are of each kind.
    pub(super) foreign: BTreeMap<String, usize>,
    /// How many stood there already.
    pub(super) twice: usize,
    /// How many panels that closed long ago are forgotten.
    pub(super) forgotten: usize,
}

impl LeftOut {
    /// Whether every panel was taken.
    pub(super) fn is_whole(&self) -> bool {
        self.foreign.is_empty() && self.twice == 0
    }
}

/// The kind of what has no id that can be one.
const NAMELESS: &str = "(without an id)";
/// So many kinds are written out.
const NAMED: usize = 10;

impl std::fmt::Display for LeftOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let all: usize = self.foreign.values().sum();
        write!(f, "{all} that this program doesn't have")?;
        for (n, (kind, many)) in self.foreign.iter().take(NAMED).enumerate() {
            write!(f, "{}{many} x {kind}", if n == 0 { ": " } else { ", " })?;
        }
        if self.foreign.len() > NAMED {
            f.write_str(" and more kinds")?;
        }
        write!(
            f,
            "; {} that stood there twice; {} that closed long ago",
            self.twice, self.forgotten
        )
    }
}

/// Takes the panels one after the other: each once, and only those that the program has.
struct Taker<'a> {
    known: &'a dyn Fn(&str) -> bool,
    taken: BTreeSet<String>,
    drafts: &'a mut Drafts,
    out: LeftOut,
}

impl Taker<'_> {
    /// Takes a panel as it is in a file. What was typed in one that the program doesn't have stays with the drafts, until a program has it.
    fn panel(&mut self, panel: &Value) -> bool {
        let id = id_of(panel);
        if let Some(id) = id.filter(|id| !(self.known)(id) && Id::parse(id).is_ok()) {
            // Whether it belongs into a file isn't known here. It is nowhere else.
            let typed = Before::read(panel).typed.map_or(Typed::Nothing, Typed::OnlyHere);
            match (fate(Way::LeftOut, &typed), typed) {
                (Fate::Keep, Typed::Unsaved(text) | Typed::OnlyHere(text)) => self.drafts.keep(id, text),
                (Fate::Keep | Fate::Go | Fate::Ask, _) => {}
            }
        }
        self.take(id)
    }

    fn take(&mut self, id: Option<&str>) -> bool {
        let Some(id) = id.filter(|id| (self.known)(id)) else {
            // An id that is none has no kind.
            let kind = id
                .and_then(|id| Id::parse(id).ok())
                .map_or(NAMELESS.to_owned(), |id| id.view().to_owned());
            *self.out.foreign.entry(kind).or_default() += 1;
            return false;
        };
        let is_new = self.taken.insert(id.to_owned());
        self.out.twice += usize::from(!is_new);
        is_new
    }

    /// Whether this part of the dock still holds a panel.
    fn part(&mut self, part: &mut PanelState) -> bool {
        match &mut part.info {
            PanelInfo::Panel(panel) => {
                part.children.clear();
                // An empty group of an old GPUI Kit looks like a panel.
                if is_container(&part.panel_name) {
                    return false;
                }
                if part.panel_name == NAME {
                    self.panel(panel)
                } else {
                    self.take(None)
                }
            }
            PanelInfo::Tabs { active_index } => {
                let now = *active_index;
                let mut before = 0;
                let (children, mut at) = (&mut part.children, 0);
                children.retain_mut(|child| {
                    // In a group stand panels, or other groups. Nothing else can be drawn there.
                    let stays = !matches!(child.info, PanelInfo::Stack { .. }) && self.part(child);
                    before += usize::from(stays && at < now);
                    at += 1;
                    stays
                });
                *active_index = before.min(children.len().saturating_sub(1));
                !children.is_empty()
            }
            PanelInfo::Stack { sizes, .. } => {
                let mut stays = Vec::new();
                part.children.retain_mut(|child| {
                    let holds = self.part(child);
                    stays.push(holds);
                    holds
                });
                let mut all = stays.into_iter();
                // A size too many belongs to nobody.
                sizes.retain(|_| all.next().unwrap_or(false));
                !part.children.is_empty()
            }
        }
    }

    /// Whether the dock of a window still holds a panel.
    fn dock(&mut self, dock: &mut DockAreaState) -> bool {
        let holds = self.part(&mut dock.center);
        if !holds {
            // The middle may be empty: it is there all the same.
            dock.center = PanelState::new(SPLIT);
            dock.center.info = PanelInfo::stack(Vec::new(), Axis::Horizontal);
        }
        for edge in [&mut dock.left_dock, &mut dock.right_dock, &mut dock.bottom_dock] {
            self.edge(edge);
        }
        holds
            || [&dock.left_dock, &dock.right_dock, &dock.bottom_dock]
                .iter()
                .any(|edge| edge.is_some())
    }

    fn edge(&mut self, edge: &mut Option<DockState>) {
        *edge = edge.take().and_then(|dock| {
            let mut panel = dock.panel().clone();
            self.part(&mut panel)
                .then(|| DockState::new(panel, dock.placement(), dock.size(), dock.open()))
        });
    }
}

/// GPUI Kit's names for what holds panels, in a file.
const SPLIT: &str = "StackPanel";
const TABS: &str = "TabPanel";

fn is_container(name: &str) -> bool {
    matches!(name, SPLIT | TABS)
}

fn id_of(panel: &Value) -> Option<&str> {
    panel.get("id")?.as_str()
}

/// Brings a saved arrangement to the rule. What is in the dock counts before what is outside it, and what is open before what was closed.
pub(super) fn keep(saved: &mut Saved, known: &dyn Fn(&str) -> bool) -> LeftOut {
    let mut taker = Taker {
        known,
        taken: BTreeSet::new(),
        drafts: &mut saved.drafts,
        out: LeftOut::default(),
    };
    taker.dock(&mut saved.dock);
    saved.hidden.retain(|hidden| taker.panel(&hidden.panel));
    saved.windows.retain_mut(|window| taker.dock(&mut window.dock));
    saved.closed.retain(|closed| taker.take(Some(&closed.id)));
    taker.out.forgotten = forget_oldest(&mut saved.closed);
    taker.out
}

/// The panels in this dock, each as it was saved.
pub(super) fn open_in(dock: &DockAreaState) -> Vec<Value> {
    fn walk(part: &PanelState, found: &mut Vec<Value>) {
        if let PanelInfo::Panel(panel) = &part.info {
            found.push(panel.clone());
        }
        part.children.iter().for_each(|child| walk(child, found));
    }
    let mut found = Vec::new();
    walk(&dock.center, &mut found);
    for edge in [&dock.left_dock, &dock.right_dock, &dock.bottom_dock].into_iter().flatten() {
        walk(edge.panel(), &mut found);
    }
    found
}

/// The ids of the panels that are open in this arrangement.
pub(super) fn open(saved: &Saved) -> BTreeSet<String> {
    let docks = std::iter::once(&saved.dock).chain(saved.windows.iter().map(|window| &window.dock));
    let panels = docks
        .flat_map(open_in)
        .chain(saved.hidden.iter().map(|hidden| hidden.panel.clone()));
    panels.filter_map(|panel| id_of(&panel).map(str::to_owned)).collect()
}

/// A dock with these panels as the tabs of one group.
pub(super) fn tabs(panels: Vec<PanelState>, front: usize) -> DockAreaState {
    let (mut tabs, mut split) = (PanelState::new(TABS), PanelState::new(SPLIT));
    (tabs.children, tabs.info) = (panels, PanelInfo::tabs(front));
    (split.children, split.info) = (vec![tabs], PanelInfo::stack(Vec::new(), Axis::Horizontal));
    DockAreaState {
        center: split,
        ..Default::default()
    }
}

/// Only these panels are left in the dock.
pub(super) fn only(dock: &mut DockAreaState, ids: &BTreeSet<String>) {
    Taker {
        known: &|id| ids.contains(id),
        taken: BTreeSet::new(),
        // What was typed in the others is theirs.
        drafts: &mut Drafts::default(),
        out: LeftOut::default(),
    }
    .dock(dock);
}

/// The closed panels after another arrangement came. How each looked is known from `before`, which is newer, and where it was from `there`, for a
/// place belongs to its arrangement; one that isn't closed there gets its `first` place. `open`: these aren't closed.
pub(super) fn closed_now(
    before: Vec<Closed>,
    there: Vec<Closed>,
    open: &[String],
    first: impl Fn(&str) -> (Option<Away>, Anchor),
) -> Vec<Closed> {
    let place = |id: &str| {
        let there = there.iter().find(|closed| closed.id == id);
        there.map(|c| (c.away.clone(), c.anchor.clone(), c.near.clone()))
    };
    let only_there = there
        .iter()
        .filter(|closed| !before.iter().any(|other| other.id == closed.id))
        .cloned();
    let now = before.iter().map(|closed| {
        let (away, anchor, near) = place(&closed.id).unwrap_or_else(|| {
            let (away, anchor) = first(&closed.id);
            (away, anchor, None)
        });
        Closed {
            away,
            anchor,
            near,
            ..closed.clone()
        }
    });
    let mut all: Vec<_> = only_there.chain(now).filter(|closed| !open.contains(&closed.id)).collect();
    forget_oldest(&mut all);
    all
}

/// What is known of closed panels doesn't grow without end: each document that was ever open would leave something. The last one stays in any
/// case. What the person typed isn't among it. Says how many went.
pub(super) fn forget_oldest(closed: &mut Vec<Closed>) -> usize {
    let mut room = MOST_IN_CLOSED;
    let newest = closed.iter().rev().take(MOST_CLOSED).enumerate();
    let stay = newest.take_while(|(n, one)| {
        let takes = size(&one.state);
        let fits = *n == 0 || takes <= room;
        room = room.saturating_sub(takes);
        fits
    });
    let goes = closed.len() - stay.count();
    closed.drain(..goes);
    goes
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;
    use serde_json::json;

    fn panel(id: &str) -> Value {
        json!({ "panel_name": NAME, "children": [], "info": { "panel": { "id": id, "state": null } } })
    }

    fn tabs(ids: &[&str], active: usize) -> Value {
        let panels: Vec<_> = ids.iter().map(|id| panel(id)).collect();
        json!({ "panel_name": TABS, "children": panels, "info": { "tabs": { "active_index": active } } })
    }

    fn split(parts: &[Value], sizes: &[f32]) -> Value {
        json!({ "panel_name": SPLIT, "children": parts, "info": { "stack": { "sizes": sizes, "axis": 0 } } })
    }

    fn edge(part: Value) -> Value {
        json!({ "panel": part, "placement": "left", "size": 220.0, "open": true })
    }

    fn saved(center: Value, left: Value, away: &[&str], closed: &[&str]) -> Saved {
        let away: Vec<_> = away.iter().map(|id| json!({ "panel": { "id": id, "state": null } })).collect();
        let closed: Vec<_> = closed.iter().map(|id| json!({ "id": id })).collect();
        let dock = json!({ "center": center, "left_dock": left });
        read(&json!({ "version": VERSION, "dock": dock, "hidden": away, "closed": closed })).unwrap()
    }

    #[test]
    fn open_panels_are_those_in_the_dock_and_beside_it() {
        let center = split(&[tabs(&["a.a", "a.b"], 1), tabs(&["a.c"], 0)], &[300.0, 200.0]);
        let found = open(&saved(center, edge(tabs(&["a.d"], 0)), &["a.e"], &["a.f"]));
        assert_eq!(found.into_iter().collect::<Vec<_>>().join(" "), "a.a a.b a.c a.d a.e");
    }

    /// The program has everything but what begins with `old`.
    fn kept(mut saved: Saved) -> (Saved, LeftOut) {
        let out = keep(&mut saved, &|id| !id.starts_with("old") && Id::parse(id).is_ok());
        (saved, out)
    }

    fn left_out(foreign: &[(&str, usize)], twice: usize) -> LeftOut {
        LeftOut {
            foreign: foreign.iter().map(|(kind, many)| ((*kind).to_owned(), *many)).collect(),
            twice,
            forgotten: 0,
        }
    }

    #[test]
    fn what_the_program_has_stays_as_it_is() {
        let whole = saved(
            split(&[tabs(&["a.a", "a.b"], 1), tabs(&["a.c"], 0)], &[300.0, 200.0]),
            edge(tabs(&["a.d"], 0)),
            &["a.e"],
            &["a.f"],
        );
        assert_eq!(kept(whole.clone()), (whole, LeftOut::default()));
    }

    /// The panel goes, its group with it when it was alone there, and the size of that group. The others keep theirs.
    #[test]
    fn a_foreign_panel_goes_and_the_rest_stays() {
        let (now, out) = kept(saved(
            split(
                &[tabs(&["a.a", "old.a#letter.md", "a.b"], 2), tabs(&["old.b"], 0), tabs(&["a.c"], 0)],
                &[300.0, 90.0, 200.0],
            ),
            edge(tabs(&["old.c"], 0)),
            &["old.b#two", "a.e"],
            &["old.e", "a.f"],
        ));
        let center = split(&[tabs(&["a.a", "a.b"], 1), tabs(&["a.c"], 0)], &[300.0, 200.0]);
        assert_eq!(now, saved(center, Value::Null, &["a.e"], &["a.f"]));
        assert_eq!(out, left_out(&[("old.a", 1), ("old.b", 2), ("old.c", 1), ("old.e", 1)], 0));
    }

    /// The log says what went, and no name of a file.
    #[test]
    fn what_was_left_out_is_named_by_its_kind() {
        let (_, out) = kept(saved(
            split(&[tabs(&["old.text#letter.md", "old.text#prices.csv", "no id"], 0)], &[1.0]),
            Value::Null,
            &["old.tree"],
            &[],
        ));
        let said = "4 that this program doesn't have: 1 x (without an id), 2 x old.text, 1 x old.tree; 0 that stood there twice; 0 that closed long ago";
        assert_eq!(out.to_string(), said);
        let many: Vec<_> = (0..NAMED + 1).map(|n| (format!("old.k{n}"), 1)).collect();
        let many: Vec<_> = many.iter().map(|(kind, many)| (kind.as_str(), *many)).collect();
        let said = left_out(&many, 1).to_string();
        assert!(
            said.contains(", 1 x old.k8 and more kinds; 1 that") && !said.contains("old.k9"),
            "{said}"
        );
    }

    /// In the dock and beside it, and also what is no text. A closed one is among the drafts already. Once the program has the panel,
    /// nothing is foreign, and they are still there.
    #[test]
    fn what_was_typed_in_a_foreign_panel_stays() {
        let with = |id: &str, typed: Value| {
            let mut one = panel(id);
            one["info"]["panel"]["typed"] = typed;
            one
        };
        let four = [
            with("old.a#1", json!("one")),
            with("old.a#2", json!({ "b": 2 })),
            panel("old.a#3"),
            panel("a.a"),
        ];
        let group = json!({ "panel_name": TABS, "children": four, "info": { "tabs": { "active_index": 3 } } });
        let mut whole = saved(split(&[group], &[1.0]), Value::Null, &["old.b"], &["old.c"]);
        whole.hidden[0].panel = json!({ "id": "old.b", "state": null, "typed": "three" });
        whole.drafts.keep("old.c", "four".into());
        let (now, out) = kept(whole);
        assert!(!out.is_whole());
        let all = json!({ "old.a#1": "one", "old.a#2": "{\"b\":2}", "old.b": "three", "old.c": "four" });
        assert_eq!(json!(now.drafts), all);
        let (again, out) = kept(read(&json!(now)).unwrap());
        assert_eq!((json!(again.drafts), out), (all, LeftOut::default()));
    }

    /// Which tab shows after one of them went: the same as before, or the next, or the last.
    #[test]
    fn the_same_tab_stays_in_front() {
        for (ids, active, after) in [
            (["old.a", "a.b", "a.c"], 1, 0),
            (["old.a", "a.b", "a.c"], 2, 1),
            (["a.a", "old.b", "a.c"], 1, 1),
            (["a.a", "a.b", "old.c"], 2, 1),
            (["a.a", "a.b", "a.c"], 99, 2),
        ] {
            let (now, _) = kept(saved(split(&[tabs(&ids, active)], &[1.0]), Value::Null, &[], &[]));
            assert_eq!(now.dock.center.children[0].info.active_index(), Some(after), "{ids:?} {active}");
        }
    }

    #[test]
    fn a_panel_stands_once() {
        let (now, out) = kept(saved(
            split(&[tabs(&["a.a", "a.a"], 0)], &[1.0]),
            edge(tabs(&["a.a"], 0)),
            &["a.a", "a.b", "a.b"],
            &["a.a", "a.c", "a.c"],
        ));
        assert_eq!(now, saved(split(&[tabs(&["a.a"], 0)], &[1.0]), Value::Null, &["a.b"], &["a.c"]));
        assert_eq!(out, left_out(&[], 6));
    }

    /// A file may hold anything that JSON can say.
    #[test]
    fn a_damaged_part_is_no_panel() {
        let stack_in_tabs = json!({
            "panel_name": TABS, "children": [split(&[tabs(&["a.a"], 0)], &[1.0]), panel("a.b")],
            "info": { "tabs": { "active_index": 1 } }
        });
        let another = json!({ "panel_name": "another", "children": [], "info": { "panel": { "id": "a.c" } } });
        let nameless = json!({ "panel_name": NAME, "children": [], "info": { "panel": [1] } });
        let (now, out) = kept(saved(split(&[stack_in_tabs, another, nameless], &[1.0]), Value::Null, &[], &[]));
        // `a.a` stood where nothing can be drawn.
        assert_eq!(now, saved(split(&[tabs(&["a.b"], 0)], &[1.0]), Value::Null, &[], &[]));
        assert_eq!(out, left_out(&[(NAMELESS, 2)], 0));
    }

    /// Also one that stands alone in the middle, without a group around it.
    #[test]
    fn nothing_foreign_is_left_when_it_was_all_there_was() {
        for center in [panel("old.a"), tabs(&["old.a"], 0), split(&[tabs(&["old.a"], 0)], &[1.0])] {
            let (now, out) = kept(saved(center, Value::Null, &[], &[]));
            assert_eq!(now, saved(split(&[], &[]), Value::Null, &[], &[]));
            assert_eq!(out, left_out(&[("old.a", 1)], 0));
        }
    }

    #[test]
    fn another_version_is_not_read() {
        let mut one = serde_json::to_value(saved(split(&[], &[]), Value::Null, &[], &[])).unwrap();
        assert!(read(&one).is_ok());
        for (version, says) in [
            (json!(1), "version 1"),
            (json!(99), "version 99"),
            (Value::Null, "no version"),
            (json!("2"), "no version"),
        ] {
            one["version"] = version;
            assert!(read(&one).unwrap_err().to_string().contains(says), "{says}");
        }
        let shape = read(&json!({ "version": VERSION, "dock": [] }));
        assert!(matches!(shape, Err(Unread::Shape(_))));
    }

    #[test]
    fn only_so_many_closed_places_are_kept() {
        let ids: Vec<_> = (0..MOST_CLOSED + 3).map(|n| format!("a.text#{n}")).collect();
        let ids: Vec<_> = ids.iter().map(String::as_str).collect();
        let (now, out) = kept(saved(split(&[], &[]), Value::Null, &[], &ids));
        assert_eq!((now.closed.len(), now.closed[0].id.as_str()), (MOST_CLOSED, "a.text#3"));
        assert_eq!((out.forgotten, out.is_whole()), (3, true));
    }

    /// Where a closed panel was belongs to the arrangement, and how it looked to what was there last.
    #[test]
    fn closed_panels_keep_their_look_and_get_the_places_of_the_other_arrangement() {
        let one = |id: &str, area, state: &str| Closed {
            id: id.to_owned(),
            away: (state == "hidden").then_some(Away::Hidden),
            anchor: Anchor {
                area,
                ..Default::default()
            },
            near: None,
            state: state.into(),
        };
        use super::super::Area::{Bottom, Left, Right};
        let before = vec![one("a", Left, "new a"), one("b", Left, "new b"), one("c", Left, "new c")];
        let there = vec![one("a", Right, "old a"), one("d", Bottom, "hidden"), one("e", Right, "old e")];
        // The other arrangement has no place for "c" among its closed ones: it goes where that has it at first.
        let first = |id: &str| (None, one(id, Bottom, "").anchor);
        let now = closed_now(before, there, &["b".to_owned(), "e".to_owned()], first);
        assert_eq!(
            now,
            [one("d", Bottom, "hidden"), one("a", Right, "new a"), one("c", Bottom, "new c")]
        );
    }

    /// By the room that they take too. The newest stands at the end, and it stays however large it is.
    #[test]
    fn closed_panels_take_only_so_much_room() {
        let third = MOST_IN_CLOSED / 3;
        for (sizes, stay) in [
            (vec![third, third, third - 10], 3),
            (vec![10, third, third, third, third], 2),
            (vec![10, MOST_IN_CLOSED * 2], 1),
            (vec![MOST_IN_CLOSED * 2, 10, 10], 2),
            (vec![], 0),
        ] {
            let one = |(n, size): (usize, &usize)| Closed {
                id: format!("a.text#{n}"),
                away: None,
                anchor: Anchor::default(),
                near: None,
                state: "x".repeat(*size).into(),
            };
            let mut closed: Vec<_> = sizes.iter().enumerate().map(one).collect();
            let goes = forget_oldest(&mut closed);
            assert_eq!((closed.len(), goes), (stay, sizes.len() - stay), "{sizes:?}");
            assert!(closed.last().is_none_or(|last| last.id == format!("a.text#{}", sizes.len() - 1)));
        }
    }
}
