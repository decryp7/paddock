//! What a change of the person means for the arrangement that the agent has at that moment.

use dyno_core::widgets::{DynoSurface, SurfaceEdit, SurfaceView};
use gpui::field::Entry;
use paddock_widgets::{Edit, KindInfo, LayoutView, Placement, PlacementId, Span, Widget};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::fmt::Debug;
use std::hash::Hash;

pub(super) type View<S> = LayoutView<DynoSurface, <S as Shelf>::Widget, Span, <S as Shelf>::Kind>;

/// A list of small views that the person arranges: the icons in the menu bar, or the widgets in the popup.
pub(super) trait Shelf: Sized + 'static {
    type Widget: Widget<Kind = Self::Kind> + Send + Sync;
    type Kind: Copy + Eq + Hash + Debug + Serialize + DeserializeOwned + Send + 'static;
    const SURFACE: DynoSurface;
    /// The section of the settings.
    const SECTION: &'static str;

    /// This arrangement, when it is the one of this list.
    fn view(all: SurfaceView) -> Option<View<Self>>;

    fn edit(edit: Edit<Self::Widget>) -> SurfaceEdit;

    /// A new one of this kind.
    fn new_one(kind: Self::Kind) -> Option<Self::Widget>;

    /// `widget` with another value in one of its fields.
    ///
    /// # Errors
    /// The value isn't allowed, and why.
    fn set(widget: &Self::Widget, field: &str, value: &str) -> Result<Self::Widget, String>;
}

/// What the person does.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Change<W> {
    Edit(Edit<W>),
    /// So many places down, or up when it is less than nothing.
    Move(PlacementId, i32),
    Set(PlacementId, &'static str, String),
    /// Takes the last change back, when the person still sees the newest arrangement.
    Undo {
        seen: u64,
    },
}

/// The edit that does it, or `None` when it is so already.
///
/// # Errors
/// It can't be done with this arrangement, and why.
pub(super) fn edit<S: Shelf>(change: &Change<S::Widget>, now: &View<S>) -> Result<Option<Edit<S::Widget>>, String> {
    let find = |id: &PlacementId| {
        let at = now.layout.placements.iter().position(|p| p.id == *id);
        at.ok_or("It was removed meanwhile, so nothing was changed.")
    };
    Ok(match change {
        Change::Edit(edit) => Some(edit.clone()),
        Change::Move(id, by) => {
            let at = i32::try_from(find(id)?).unwrap_or(i32::MAX);
            let last = i32::try_from(now.layout.placements.len()).unwrap_or(i32::MAX) - 1;
            let to = at.saturating_add(*by).clamp(0, last);
            let to = u16::try_from(to).ok().filter(|_| to != at);
            to.map(|to| Edit::Move { id: id.clone(), to })
        }
        Change::Set(id, field, value) => {
            let widget = &now.layout.placements[find(id)?].widget;
            let new = S::set(widget, field, value)?;
            let id = id.clone();
            if new == *widget {
                None
            } else if new.kind() == widget.kind() {
                Some(Edit::Replace { id, widget: new })
            } else {
                Some(Edit::ChangeKind { id, widget: new })
            }
        }
        Change::Undo { seen } if *seen == now.revision => Some(Edit::Undo),
        Change::Undo { .. } => {
            return Err("Something else was changed meanwhile, so nothing was undone. Look at it, and undo again.".into())
        }
    })
}

/// What a row lets the person choose.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Field {
    pub id: &'static str,
    pub label: &'static str,
    pub face: Face,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Face {
    Choice {
        entries: Vec<Entry>,
        now: String,
    },
    Text(String),
    /// Here is no choice, and this is what holds.
    Fixed(String),
}

pub(super) fn entry(value: impl Into<String>, label: impl Into<gpui::SharedString>) -> Entry {
    Entry {
        value: value.into(),
        label: label.into(),
    }
}

/// The name of a kind in the wire's form, for the name of its button.
pub(super) fn name(kind: impl Serialize) -> String {
    let name = serde_json::to_value(kind).ok();
    name.and_then(|n| n.as_str().map(ToOwned::to_owned)).unwrap_or_default()
}

/// Whether one more of a kind may come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Room {
    First,
    Another,
    /// As many as there may be of this kind.
    Enough,
}

pub(super) fn room<W: Widget>(kind: &KindInfo<W::Kind>, all: &[Placement<W>]) -> Room {
    let there = all.iter().filter(|p| p.widget.kind() == kind.kind).count();
    match there {
        n if n >= usize::from(kind.max_instances) => Room::Enough,
        0 => Room::First,
        _ => Room::Another,
    }
}
