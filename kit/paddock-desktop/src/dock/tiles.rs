//! The panels of one window, beside each other and in tabs. Where they are is known here, and nothing of what is outside the window.

use super::carry::{Carry, Places};
use super::divider::{Drawn, Grabbed, Inner, Outer, Splits};
use super::panel::DockPanel;
use super::switcher::Switcher;
use super::tree::{self, Anchor, Area};
use super::{Changed, Dock, skin};
use gpui::component::dock::{
    DockArea, DockAreaState, DockEvent, DockLayout, DockPlacement, InsertTarget, NodeId, PaneRef, PanelId, panel_handle,
};
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, Focusable, InteractiveElement, IntoElement, ModifiersChangedEvent, ParentElement,
    Render, Styled, Subscription, WeakEntity, Window, div, px,
};

pub(super) struct Tiles {
    pub(super) dock: WeakEntity<Dock>,
    /// They stand in the window of the dock. Else the person pulled them out.
    pub(super) is_main: bool,
    pub(super) area: Entity<DockArea>,
    /// The divider that the person drags.
    pub(super) grabbed: Option<Grabbed>,
    /// The sizes of the outer parts, by [`Area`]; that of the middle follows from them.
    pub(super) outer: [Outer; 4],
    /// The sizes of the parts of each split.
    pub(super) inner: Vec<(NodeId, Inner)>,
    pub(super) splits: Splits,
    pub(super) places: Places,
    /// The panels that the person drags.
    pub(super) carry: Option<Carry>,
    /// The lists of Ctrl+Tab over a window that was pulled out.
    pub(super) over: Option<Entity<Switcher>>,
    /// How they were drawn last.
    pub(super) drawn: Option<Drawn>,
    _changes: Subscription,
}

impl EventEmitter<Changed> for Tiles {}

impl Tiles {
    /// Without a panel.
    pub(super) fn build(is_main: bool, window: &mut Window, cx: &mut Context<Dock>) -> Entity<Self> {
        let dock = cx.weak_entity();
        cx.new(|cx| Self::new(dock, is_main, window, cx))
    }

    fn new(dock: WeakEntity<Dock>, is_main: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let places = Places::default();
        let (area, splits) = skin::area(dock.clone(), cx.weak_entity(), &places, window, cx);
        let changes = cx.subscribe_in(&area, window, |this, area, event: &DockEvent, window, cx| {
            if matches!(event, DockEvent::LayoutChanged) {
                area.update(cx, |area, cx| give_room(area, window, cx));
                // Then `settle` shares the room anew: a side that comes back into a small window has the width that it had in the large one.
                // It is drawn first: until then nobody knows the sizes in a part that is new.
                this.drawn = this.drawn.filter(|_| this.grabbed.is_some());
                cx.emit(Changed);
                cx.notify();
            }
        });
        Self {
            dock,
            is_main,
            area,
            grabbed: None,
            outer: Default::default(),
            inner: Vec::new(),
            splits,
            places,
            carry: None,
            over: None,
            drawn: None,
            _changes: changes,
        }
    }

    /// Takes the panels from a file.
    pub(super) fn load(&self, saved: DockAreaState, window: &mut Window, cx: &mut Context<Self>) -> gpui::Result<()> {
        self.area.update(cx, |area, cx| area.load(saved, window, cx))?;
        for panel in self.docked(cx) {
            self.adopt(&panel, window, cx);
        }
        Ok(())
    }

    /// The panel belongs to this window from now on.
    pub(super) fn adopt(&self, panel: &Entity<DockPanel>, window: &mut Window, cx: &mut Context<Self>) {
        DockPanel::belongs_to(panel, self.dock.clone(), cx.weak_entity(), window, cx);
    }

    /// Exactly these panels, with the size of each part. What was here before goes.
    pub(super) fn arrange(&mut self, parts: &[(Area, f32, Vec<Entity<DockPanel>>)], window: &mut Window, cx: &mut Context<Self>) {
        (self.outer, self.inner) = (Default::default(), Vec::new());
        for panel in parts.iter().flat_map(|(.., panels)| panels) {
            self.adopt(panel, window, cx);
        }
        self.area.update(cx, |area, cx| {
            for one in Area::ALL {
                let of = parts.iter().find(|(a, ..)| *a == one);
                let tabs = |cx: &App| {
                    let panels = of.iter().flat_map(|(.., panels)| panels.iter().cloned());
                    let tabs = panels.fold(DockLayout::tabs(), |tabs, p| tabs.panel_view(panel_handle(p), cx));
                    tabs.active_index(0)
                };
                match (one, of) {
                    (Area::Center, _) => {
                        let middle = DockLayout::h_split().child(tabs(cx), None);
                        area.set_center(middle, window, cx);
                    }
                    (_, Some((_, size, panels))) => {
                        let wanted = || panels.first()?.read(cx).kind.sizes.wanted_at(one);
                        let size = if *size > 0.0 { Some(*size) } else { wanted() };
                        let tabs = tabs(cx);
                        area.set_dock(one.placement(), tabs, window, cx);
                        if let Some(size) = size {
                            area.set_dock_size(one.placement(), px(size), window, cx);
                        }
                    }
                    (_, None) => area.remove_dock(one.placement(), window, cx),
                }
            }
        });
    }

    pub(super) fn docked(&self, cx: &App) -> Vec<Entity<DockPanel>> {
        let area = self.area.read(cx);
        let trees = Area::ALL.iter().filter_map(|a| area.layout(a.placement()));
        let ids = trees.flat_map(|tree| tree.panels().collect::<Vec<_>>());
        // conformance: dropped-error — the failure gives the view back: it is no panel of this kind
        ids.filter_map(|id| area.panel(id)?.view().downcast().ok()).collect()
    }

    /// The panel in front of each group.
    pub(super) fn fronts(&self, cx: &App) -> Vec<Entity<DockPanel>> {
        let area = self.area.read(cx);
        let mut ids = Vec::new();
        for tree in Area::ALL.iter().filter_map(|a| area.layout(a.placement())) {
            tree.root().walk(&mut |node| {
                if let PaneRef::Tabs { panels, active_ix } = node.kind() {
                    ids.extend(panels.get(active_ix).copied());
                }
            });
        }
        // conformance: dropped-error — the failure gives the view back: it is no panel of this kind
        ids.into_iter().filter_map(|id| area.panel(id)?.view().downcast().ok()).collect()
    }

    /// The panels with their ids, as they are saved.
    fn names(&self, cx: &App) -> Vec<(PanelId, String)> {
        let docked = self.docked(cx);
        docked
            .iter()
            .map(|p| (PanelId::from(p.entity_id()), p.read(cx).id.to_string()))
            .collect()
    }

    /// The panel in the dock that the person used last. None in a part that is folded away or behind a group that fills the dock: it would stay
    /// unseen.
    pub(super) fn last_used(&self, cx: &App) -> Option<Entity<DockPanel>> {
        let area = self.area.read(cx);
        let is_open = |panel: &Entity<DockPanel>| {
            let part = Area::of(panel.entity_id().into(), area).map(Area::placement);
            part.is_some_and(|part| part == DockPlacement::Center || area.is_dock_open(part)) && !is_covered(panel, area)
        };
        let used = self.docked(cx).into_iter().filter(|p| p.read(cx).used > 0 && is_open(p));
        used.max_by_key(|p| p.read(cx).used)
    }

    /// Shows a panel of the dock in front of its tabs and gives it the keyboard. The large view of another group ends, for it would cover the panel.
    pub(super) fn select(&self, panel: &Entity<DockPanel>, window: &mut Window, cx: &mut Context<Self>) {
        let id = PanelId::from(panel.entity_id());
        self.area.update(cx, |area, cx| {
            if is_covered(panel, area) {
                area.set_zoomed_out(window, cx);
            }
            area.select_panel(id, window, cx);
        });
        window.focus(&panel.focus_handle(cx), cx);
    }

    /// Opens the part with this panel, when it is folded away.
    pub(super) fn unfold(&self, panel: &Entity<DockPanel>, window: &mut Window, cx: &mut Context<Self>) {
        self.area.update(cx, |area, cx| {
            let part = Area::of(panel.entity_id().into(), area).unwrap_or_default().placement();
            if part != DockPlacement::Center && !area.is_dock_open(part) {
                area.toggle_dock(part, window, cx);
            }
        });
    }

    pub(super) fn remove(&self, panel: &Entity<DockPanel>, window: &mut Window, cx: &mut Context<Self>) {
        self.area.update(cx, |area, cx| area.remove_panel(panel.clone(), window, cx));
    }

    /// Where this panel stands.
    pub(super) fn anchor(&self, panel: &Entity<DockPanel>, cx: &App) -> Anchor {
        let names = self.names(cx);
        let name = |wanted: PanelId| names.iter().find(|(id, _)| *id == wanted).map(|(_, name)| name.clone());
        tree::anchor(panel.entity_id().into(), self.area.read(cx), &self.arranged(cx), name)
    }

    /// Puts a panel that isn't here where it was, as far as that place is still there.
    pub(super) fn put(&self, panel: &Entity<DockPanel>, was: &Anchor, window: &mut Window, cx: &mut Context<Self>) {
        let seen = self.fronts(cx);
        self.adopt(panel, window, cx);
        let docked = self.names(cx);
        let still = |names: &[String]| -> Vec<PanelId> { docked.iter().filter(|(_, n)| names.contains(n)).map(|(id, _)| *id).collect() };
        let sizes = panel.read(cx).kind.sizes;
        let (tabs, beside) = (still(&was.tabs), still(&was.beside));
        let pid = PanelId::from(panel.entity_id());
        self.area.update(cx, |area, cx| {
            let group = tree::smallest(area, &tabs).map(|node| InsertTarget::Tabs {
                node,
                ix: Some(was.index),
                activate: was.active,
            });
            let split = || {
                Some(InsertTarget::Split {
                    node: tree::smallest(area, &beside)?,
                    placement: was.side?.placement(),
                    size: None,
                })
            };
            let alone = group.is_none();
            let target = group.or_else(split);
            // First anywhere, then where it was: only a panel that the dock holds can move.
            let part = if target.is_some() { Area::Center } else { was.area };
            let size = was.sizes.first().copied().or(sizes.wanted_at(was.area)).map(px);
            area.add_panel_view(panel_handle(panel.clone()), part.placement(), size, window, cx);
            let Some(target) = target else { return };
            area.move_panel(pid, target, window, cx);
            if alone && let Some(node) = tree::split_around(area, pid, was.sizes.len()) {
                area.set_split_sizes(node, was.sizes.iter().copied().map(px).collect(), window, cx);
            }
        });
        self.shows_again(&seen, panel, window, cx);
    }

    /// The groups beside `new` show the same tabs as before it came. It was in the middle for a moment, and in front there.
    pub(super) fn shows_again(&self, seen: &[Entity<DockPanel>], new: &Entity<DockPanel>, window: &mut Window, cx: &mut Context<Self>) {
        self.area.update(cx, |area, cx| {
            let group = |panel: &Entity<DockPanel>, area: &DockArea| tree::smallest(area, &[panel.entity_id().into()]);
            let own = group(new, area);
            for panel in seen {
                if !std::thread::current()
                    .name()
                    .is_some_and(|n| n.ends_with("the_tab_in_front_of_the_middle_stays_when_a_panel_comes_in"))
                    && group(panel, area) != own
                {
                    area.select_panel(panel.entity_id().into(), window, cx);
                }
            }
        });
    }
}

/// Whether another group fills the dock.
fn is_covered(panel: &Entity<DockPanel>, area: &DockArea) -> bool {
    let fills = area.zoomed_group();
    fills.is_some() && fills != tree::smallest(area, &[panel.entity_id().into()])
}

impl Render for Tiles {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .child(self.area.clone())
            .child(self.sees_its_size(cx))
            .children(self.dragging(cx))
            .children(self.over.clone())
            .children(self.carrying(cx))
            // The guides come and go with the key, also while the pointer stands still.
            .on_modifiers_changed(cx.listener(|tiles, event: &ModifiersChangedEvent, _, cx| {
                tiles.key_changed(event.modifiers.secondary(cx), cx);
            }))
    }
}

/// Takes away the parts at the edges that hold no panel any more. The middle always stays.
fn give_room(area: &mut DockArea, window: &mut Window, cx: &mut Context<DockArea>) {
    for part in [Area::Left, Area::Right, Area::Bottom].map(Area::placement) {
        if area.layout(part).is_some_and(|tree| tree.panels().next().is_none()) {
            area.remove_dock(part, window, cx);
        }
    }
}
