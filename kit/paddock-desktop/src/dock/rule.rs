//! What is true of every arrangement, without a window: each panel stands exactly once, no group is empty, and every panel is one that the
//! program has. A file is brought to that before anything is opened ([`keep`]).

use super::panel::NAME;
use super::tree::Anchor;
use super::{Away, MOST_CLOSED, VERSION};
use gpui::Axis;
use gpui::component::dock::{DockAreaState, DockState, PanelInfo, PanelState};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

/// A panel outside the dock, in a file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct SavedAway {
    pub(super) place: Away,
    pub(super) panel: Value,
    #[serde(default)]
    pub(super) anchor: Anchor,
}

impl SavedAway {
    /// The id of its panel, or nothing when the file has none there.
    pub(super) fn id(&self) -> &str {
        id_of(&self.panel).unwrap_or_default()
    }
}

/// Where a panel was when it closed. It opens there again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Closed {
    pub(super) id: String,
    /// `None`: in the dock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) away: Option<Away>,
    #[serde(default)]
    pub(super) anchor: Anchor,
}

/// The saved arrangement: GPUI Kit's own, and what is outside its dock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Saved {
    pub(super) version: u32,
    pub(super) dock: DockAreaState,
    #[serde(default)]
    pub(super) away: Vec<SavedAway>,
    /// The one that closed last stands at the end.
    #[serde(default)]
    pub(super) closed: Vec<Closed>,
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

/// How many panels of a file were not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct LeftOut {
    /// The program doesn't have them, or the file doesn't say which they are.
    pub(super) foreign: usize,
    /// They stood there already.
    pub(super) twice: usize,
}

/// Takes the panels one after the other: each once, and only those that the program has.
struct Taker<'a> {
    known: &'a dyn Fn(&str) -> bool,
    taken: BTreeSet<String>,
    out: LeftOut,
}

impl Taker<'_> {
    fn take(&mut self, id: Option<&str>) -> bool {
        let Some(id) = id.filter(|id| (self.known)(id)) else {
            self.out.foreign += 1;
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
                self.take(if part.panel_name == NAME { id_of(panel) } else { None })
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
        out: LeftOut::default(),
    };
    if !taker.part(&mut saved.dock.center) {
        // The middle may be empty: it is there all the same.
        let mut empty = PanelState::new(SPLIT);
        empty.info = PanelInfo::stack(Vec::new(), Axis::Horizontal);
        saved.dock.center = empty;
    }
    for edge in [&mut saved.dock.left_dock, &mut saved.dock.right_dock, &mut saved.dock.bottom_dock] {
        taker.edge(edge);
    }
    saved.away.retain(|away| taker.take(id_of(&away.panel)));
    let out = taker.out;
    // The places of closed panels are only a help: nothing is lost with one.
    saved.closed.retain(|closed| taker.take(Some(&closed.id)));
    forget_oldest(&mut saved.closed);
    out
}

/// The places of closed panels don't grow without end: each document that was ever open would leave one.
pub(super) fn forget_oldest(closed: &mut Vec<Closed>) {
    closed.drain(..closed.len().saturating_sub(MOST_CLOSED));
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
        let away: Vec<_> = away
            .iter()
            .map(|id| json!({ "place": { "kind": "hidden" }, "panel": { "id": id, "state": null } }))
            .collect();
        let closed: Vec<_> = closed.iter().map(|id| json!({ "id": id })).collect();
        let dock = json!({ "center": center, "left_dock": left });
        read(&json!({ "version": VERSION, "dock": dock, "away": away, "closed": closed })).unwrap()
    }

    /// The program has everything but what begins with `old`.
    fn kept(mut saved: Saved) -> (Saved, LeftOut) {
        let out = keep(&mut saved, &|id| !id.starts_with("old"));
        (saved, out)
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
                &[tabs(&["a.a", "old.a", "a.b"], 2), tabs(&["old.b"], 0), tabs(&["a.c"], 0)],
                &[300.0, 90.0, 200.0],
            ),
            edge(tabs(&["old.c"], 0)),
            &["old.d", "a.e"],
            &["old.e", "a.f"],
        ));
        let center = split(&[tabs(&["a.a", "a.b"], 1), tabs(&["a.c"], 0)], &[300.0, 200.0]);
        assert_eq!(now, saved(center, Value::Null, &["a.e"], &["a.f"]));
        assert_eq!(out, LeftOut { foreign: 4, twice: 0 });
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
        assert_eq!(out, LeftOut { foreign: 0, twice: 4 });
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
        assert_eq!(out.foreign, 2);
    }

    /// Also one that stands alone in the middle, without a group around it.
    #[test]
    fn nothing_foreign_is_left_when_it_was_all_there_was() {
        for center in [panel("old.a"), tabs(&["old.a"], 0), split(&[tabs(&["old.a"], 0)], &[1.0])] {
            let (now, out) = kept(saved(center, Value::Null, &[], &[]));
            assert_eq!(now, saved(split(&[], &[]), Value::Null, &[], &[]));
            assert_eq!(out.foreign, 1);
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
        let (now, _) = kept(saved(split(&[], &[]), Value::Null, &[], &ids));
        assert_eq!((now.closed.len(), now.closed[0].id.as_str()), (MOST_CLOSED, "a.text#3"));
    }
}
