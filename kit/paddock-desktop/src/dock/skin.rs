//! How the dock looks. Documents have their tabs above, as GPUI Kit draws them. Tools have their title above, over the whole width, and
//! their tabs below, when they are several. GPUI Kit draws the lines between the parts too.

use super::Dock;
use super::divider::{self, Splits};
use super::panel::DockPanel;
use gpui::base::ResizeHandleContext;
use gpui::button::IconButton;
use gpui::component::dock::{
    BasePanelView, DockArea, DockAreaRenderer, DockContext, DockPlacement, DockSkin, DragPanel, DropIndicator, NodeId, PaneNode, PaneRef,
    PanelHandle, PanelState, PanelStyle, TabGroupContext, TabGroupRenderer,
};
use gpui::component::tab::{Tab, TabBar};
use gpui::component::{ActiveTheme, IconName, Selectable};
use gpui::prelude::FluentBuilder;
use gpui::text::t;
use gpui::theme::Theme;
use gpui::tip::whole;
use gpui::{
    AnyElement, AnyView, App, AppContext, Axis, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement, Pixels, Point,
    Render, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement, Styled, WeakEntity, Window, div, px, size,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

/// The height of the title of a tool, and of the tabs below it: that of GPUI Kit's row of tabs, which stands beside it over a document.
const ROW: f32 = 26.0;
/// The width of what follows the pointer while a panel is dragged.
const DRAGGED: f32 = 120.0;

/// An empty dock that looks like this, and where its splits stand once it was drawn. `dock` moves its dividers.
pub(super) fn area(dock: WeakEntity<Dock>, window: &mut Window, cx: &mut App) -> (Entity<DockArea>, Splits) {
    let mut skin = None;
    let splits = Rc::new(RefCell::new(Vec::new()));
    let area = cx.new(|cx| {
        let (area, plain) = (cx.weak_entity(), DockSkin::new(cx));
        skin = Some(plain.clone());
        DockArea::new("dock", None, window, cx).with_renderer(Rc::new(Skin {
            area,
            plain,
            dock,
            splits: splits.clone(),
        }))
    });
    // One document has a tab too. This tells the area, so the area has to be there.
    if let Some(skin) = skin {
        skin.set_panel_style(PanelStyle::TabBar, cx);
    }
    (area, splits)
}

/// The row with the title of a tool, in the dock and beside it. What stands at its end is added to it.
pub(super) fn title_row(id: &SharedString, name: SharedString, before: Vec<IconButton>, cx: &App) -> Stateful<Div> {
    let theme = Theme::get(cx);
    let (selector, words) = (format!("title-{id}"), format!("name-{id}"));
    let name = div()
        .id("name")
        .debug_selector(move || words)
        .flex_1()
        .min_w(px(0.0))
        .truncate()
        .child(name.clone())
        .tooltip(whole(name));
    div()
        .id("title")
        .debug_selector(move || selector)
        .flex()
        .flex_none()
        .items_center()
        .gap(theme.space.s1)
        .h(px(ROW))
        .pl(theme.space.s3)
        .pr(theme.space.s1)
        .bg(theme.colors.surface_2)
        .border_b_1()
        .border_color(theme.colors.hairline)
        .children(before)
        .child(name)
}

/// GPUI Kit's look, but for the groups.
struct Skin {
    area: WeakEntity<DockArea>,
    plain: Rc<DockSkin>,
    dock: WeakEntity<Dock>,
    splits: Splits,
}

impl DockAreaRenderer for Skin {
    fn frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        // It is drawn first, and the splits note themselves anew.
        self.splits.borrow_mut().clear();
        self.plain.frame(window, cx)
    }

    fn split_frame(&self, node: NodeId, axis: Axis, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        let frame = self.plain.split_frame(node, axis, window, cx);
        frame.relative().child(divider::notes(&self.splits, node, axis))
    }

    fn center_frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.plain.center_frame(window, cx)
    }

    fn render_split_handle(&self, handle: &ResizeHandleContext, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let look = self.plain.render_split_handle(handle, window, cx);
        Some(divider::between(&self.dock, handle.axis(), look))
    }

    fn closed_dock_extent(&self, placement: DockPlacement) -> Pixels {
        self.plain.closed_dock_extent(placement)
    }

    fn render_dock(&self, dock: &DockContext, content: AnyElement, window: &mut Window, cx: &mut App) -> AnyElement {
        let drawn = self.plain.render_dock(dock, content, window, cx);
        divider::edge(&self.dock, dock, self.plain.closed_dock_extent(dock.placement()), drawn)
    }

    fn build_placeholder(&self, state: &PanelState, window: &mut Window, cx: &mut App) -> Option<Arc<dyn BasePanelView>> {
        self.plain.build_placeholder(state, window, cx)
    }

    fn tab_group_renderer(&self) -> Rc<dyn TabGroupRenderer> {
        Rc::new(Group {
            area: self.area.clone(),
            plain: self.plain.tab_group_renderer(),
            scroll: ScrollHandle::default(),
            front: Cell::new(None),
        })
    }
}

/// The look of one group of tabs.
struct Group {
    area: WeakEntity<DockArea>,
    plain: Rc<dyn TabGroupRenderer>,
    /// How far its tabs below are scrolled.
    scroll: ScrollHandle,
    /// The tab that was in front when it was drawn last: another one comes into view.
    front: Cell<Option<usize>>,
}

/// The panels of a group of tools. `None`: a document is among them, or the part of the dock is closed and is only a strip of tabs.
fn tools(group: &TabGroupContext, cx: &App) -> Option<Vec<Entity<DockPanel>>> {
    if group.is_collapsed() {
        return None;
    }
    // conformance: dropped-error — the failure gives the view back: it is no panel of this kind
    let panels = group.panels().iter().map(|p| p.view().downcast::<DockPanel>().ok());
    panels
        .collect::<Option<Vec<_>>>()
        .filter(|all| !all.is_empty() && all.iter().all(|p| !p.read(cx).kind.is_document))
}

impl TabGroupRenderer for Group {
    fn frame(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        let frame = self.plain.frame(group, window, cx);
        // What the frame holds comes before the title. So the tabs take their place at its lower edge, and the content leaves it free.
        match tools(group, cx).filter(|all| all.len() > 1) {
            Some(panels) => frame.child(self.tabs(group, &panels, window, cx)),
            None => frame,
        }
    }

    fn content_frame(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        let has_tabs = tools(group, cx).is_some_and(|all| all.len() > 1);
        self.plain.content_frame(group, window, cx).when(has_tabs, |d| d.mb(px(ROW)))
    }

    fn render_tab_bar(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> AnyElement {
        match tools(group, cx).and_then(|all| all.get(group.active_ix()).cloned()) {
            Some(panel) => self.title(group, &panel, window, cx).into_any_element(),
            None => self.plain.render_tab_bar(group, window, cx),
        }
    }

    fn render_active_panel(&self, panel: AnyView, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> AnyElement {
        self.plain.render_active_panel(panel, group, window, cx)
    }

    fn render_drop_indicator(&self, indicator: DropIndicator, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        self.plain.render_drop_indicator(indicator, window, cx)
    }

    fn render_empty(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        self.plain.render_empty(group, window, cx)
    }
}

impl Group {
    /// Whether its panels can be dragged away. GPUI Kit keeps the last panel of each part. Here only the middle keeps its last one: a part at an
    /// edge goes with it, as it does when the panel is hidden or closed.
    fn is_free(&self, group: &TabGroupContext, cx: &App) -> bool {
        let is_at_an_edge = || {
            let area = self.area.upgrade()?;
            let middle = area.read(cx).layout(DockPlacement::Center)?;
            Some(middle.find_node(group.node()).is_none())
        };
        group.is_draggable() || (!group.is_locked() && is_at_an_edge().unwrap_or(false))
    }

    /// The title of the panel in front, with the buttons that GPUI Kit has in a row of tabs. It can be dragged, and a panel dropped on it
    /// comes into the group.
    fn title(&self, group: &TabGroupContext, panel: &Entity<DockPanel>, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        let (id, name) = (panel.read(cx).id.clone(), panel.read(cx).name(cx));
        let handle = group.panels().get(group.active_ix()).and_then(PanelHandle::of);
        let menu = handle.and_then(|h| h.title_suffix(window, cx));
        let (size, icon, words) = match group.is_zoomed() {
            true => ("smaller", IconName::Minimize, t("dock-smaller")),
            false => ("larger", IconName::Maximize, t("dock-larger")),
        };
        let zoom = {
            let group = group.clone();
            IconButton::new(SharedString::from(format!("{size}-{id}")), icon, words)
                .small()
                .on_click(move |_, window, cx| group.toggle_zoom(window, cx))
        };
        let [left, right, bottom] =
            [DockPlacement::Left, DockPlacement::Right, DockPlacement::Bottom].map(|part| self.fold(part, group, cx));
        let before = [left, bottom].into_iter().flatten().collect::<Vec<_>>();
        let drag = self.is_free(group, cx).then(|| group.drag_panel(group.active_ix(), cx)).flatten();
        title_row(&id, name.clone(), before, cx)
            .children(menu)
            .child(zoom)
            .children(right)
            .when_some(drag, |d, drag| {
                d.on_drag(drag, move |drag, at, _, cx| Dragged::show(name.clone(), drag, at, cx))
            })
            .map(|d| takes(d, group, |_| None, cx))
    }

    /// The tabs of several tools. Each can be dragged to another place, and a panel dropped on one takes that place.
    fn tabs(&self, group: &TabGroupContext, panels: &[Entity<DockPanel>], window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
        let front = group.active_ix();
        if self.front.replace(Some(front)) != Some(front) {
            self.scroll.scroll_to_item(front);
        }
        let mut tabs = Vec::new();
        for (ix, (panel, shown)) in panels.iter().zip(group.panels()).enumerate() {
            let name = panel.read(cx).name(cx);
            let drag = self.is_free(group, cx).then(|| group.drag_panel(ix, cx)).flatten();
            let select = group.clone();
            let tab = Tab::new()
                .selected(ix == front)
                .children(PanelHandle::of(shown).map(|h| h.title(window, cx)))
                .on_click(move |_, window, cx| select.select_tab(ix, window, cx))
                .when_some(drag, |d, drag| {
                    d.on_drag(drag, move |drag, at, _, cx| Dragged::show(name.clone(), drag, at, cx))
                });
            tabs.push(takes(tab, group, move |_| Some(ix), cx));
        }
        let (node, last) = (group.node(), panels.len() - 1);
        let strip = div()
            .id("tabs-below")
            .debug_selector(|| "tabs-below".into())
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(px(ROW))
            .border_t_1()
            .border_color(Theme::get(cx).colors.hairline)
            .child(TabBar::new("tabs").h_full().track_scroll(&self.scroll).children(tabs));
        // Beside the tabs it takes the last place.
        takes(strip, group, move |drag| (drag.source() == node).then_some(last), cx)
    }

    /// The button that closes or opens an outer part of the dock. It stands in the one group where GPUI Kit has it too: for the left and the
    /// right part in the middle, at its upper corner on that side, because there it stays while the part is closed.
    fn fold(&self, part: DockPlacement, group: &TabGroupContext, cx: &App) -> Option<IconButton> {
        let area = self.area.upgrade()?;
        let area = area.read(cx);
        if group.is_zoomed() || !area.is_dock_collapsible(part) {
            return None;
        }
        let is_open = area.is_dock_open(part);
        let (holder, name, icon) = match (part, is_open) {
            (DockPlacement::Left, true) => (DockPlacement::Center, "left", IconName::PanelLeft),
            (DockPlacement::Left, false) => (DockPlacement::Center, "left", IconName::PanelLeftOpen),
            (DockPlacement::Right, true) => (DockPlacement::Center, "right", IconName::PanelRight),
            (DockPlacement::Right, false) => (DockPlacement::Center, "right", IconName::PanelRightOpen),
            // While it is closed, GPUI Kit draws its strip.
            (DockPlacement::Bottom, _) => (DockPlacement::Bottom, "bottom", IconName::PanelBottom),
            (DockPlacement::Center, _) => return None,
        };
        if upper_corner(area.layout(holder)?.root(), part == DockPlacement::Right) != Some(group.node()) {
            return None;
        }
        let words = if is_open { t("dock-collapse") } else { t("dock-expand") };
        let area = self.area.clone();
        let button = IconButton::new(SharedString::from(format!("fold-{name}")), icon, words);
        Some(button.small().on_click(move |_, window, cx| {
            // A dock that is gone has nothing to fold.
            gpui::if_there(area.update(cx, |area, cx| area.toggle_dock(part, window, cx)));
        }))
    }
}

/// The group at the upper left corner, or at the upper right one.
fn upper_corner(node: &PaneNode, is_right: bool) -> Option<NodeId> {
    match node.kind() {
        PaneRef::Tabs { .. } => Some(node.id()),
        PaneRef::Split { axis, children, .. } => {
            let at_the_end = is_right && axis == Axis::Horizontal;
            let next = if at_the_end { children.last() } else { children.first() };
            upper_corner(next?, is_right)
        }
    }
}

/// Lets a dragged panel come into the group here, at the place that `at` says. Without one it comes last.
fn takes<E: InteractiveElement>(element: E, group: &TabGroupContext, at: impl Fn(&DragPanel) -> Option<usize> + 'static, cx: &App) -> E {
    if !group.is_droppable() {
        return element;
    }
    let (group, mark) = (group.clone(), cx.theme().tokens.drop_target);
    element
        .drag_over::<DragPanel>(move |style, _, _, _| style.bg(mark))
        .on_drop(move |drag: &DragPanel, window, cx| group.drop_panel(drag.clone(), at(drag), true, window, cx))
}

/// What follows the pointer while a panel is dragged.
struct Dragged(SharedString);

impl Dragged {
    fn show(name: SharedString, drag: &DragPanel, at: Point<Pixels>, cx: &mut App) -> Entity<Self> {
        cx.stop_propagation();
        drag.set_drag_offset(at);
        drag.set_preview_size(size(px(DRAGGED), px(ROW)));
        cx.new(|_| Self(name))
    }
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        div()
            .flex()
            .items_center()
            .w(px(DRAGGED))
            .h(px(ROW))
            .px(theme.space.s3)
            .rounded(theme.radius.control)
            .border_1()
            .border_color(theme.colors.border_strong)
            .bg(theme.colors.surface_3)
            .opacity(0.75)
            .child(div().truncate().child(self.0.clone()))
    }
}
