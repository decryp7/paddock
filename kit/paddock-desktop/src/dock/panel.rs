//! A panel: one entity, wherever it is, so what is in it moves along.

use super::drafts::{Drafts, Fate, Typed, Way, fate};
use super::tiles::Tiles;
use super::{Changed, Dock, Place, Sizes, carry};
use gpui::button::IconButton;
use gpui::component::IconName;
use gpui::component::dock::{BasePanel, Panel, PanelControl, PanelEvent, PanelInfo, PanelState, panel_handle, register_panel};
use gpui::menu::{self, At, Entry};
use gpui::prelude::FluentBuilder;
use gpui::text::t;
use gpui::{
    AnyView, App, AppContext, Bounds, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, Global, InteractiveElement,
    IntoElement, ParentElement, Pixels, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, WeakEntity, Window,
    canvas, div, px,
};
use paddock_panels::Panel as Id;
use serde_json::{Value, json};
use std::cell::Cell;
use std::rc::Rc;

/// What stands in a panel.
///
/// Call `cx.notify()` when what it saves or its title changes. It is asked soon after that, not only at the end.
pub trait Content: Render + Focusable {
    /// What it needs to look the same when it opens again, after a new start and after it was closed, such as how far it was scrolled. What
    /// the person typed isn't part of it: [`Content::typed`] has that. Both are stored within 3 seconds after a change, for a log-off, a
    /// shutdown and a crash ask nobody, and what opens the panel ([`Kind::new`]) gets them back.
    ///
    /// All panels of a window together may be 1 MiB; more isn't stored, and the person is told. What was typed is kept until the panel
    /// opens again. This here the last closed panel keeps, and the ones before it do as long as there are no more than 64 and they take no
    /// more than a quarter of that room together.
    fn save(&self, _: &App) -> Value {
        Value::Null
    }

    /// What the person typed here that isn't saved anywhere else, with the text. Every panel answers this, tools and documents alike; one
    /// in which nobody can type says [`Typed::Nothing`]. Several fields can be written as one text, such as JSON. Nothing in it changes by
    /// itself: when it changes, the person is asked again.
    ///
    /// With [`Typed::Unsaved`] the person is asked before the panel closes, once for all panels that close, and again about what changes
    /// while they answer. With [`Typed::OnlyHere`] it closes without a question and opens with its text. Only when there is no room left to
    /// keep that, or no file, the person is asked too.
    fn typed(&self, cx: &App) -> Typed;

    /// The person wants to save that before the panel closes. Whoever has [`Typed::Unsaved`] has this too. False: it couldn't be saved, and
    /// the panel stays and comes to the front. The person must hear why from the panel itself.
    fn write(&mut self, _: &mut Context<Self>) -> Task<bool> {
        log::error!(
            "{} says that it has something unsaved, and can't save it",
            std::any::type_name::<Self>()
        );
        Task::ready(false)
    }

    /// The person gives that up, and the panel closes in this step. Whoever has [`Content::typed`] has this too: after it that is
    /// [`Typed::Nothing`]. What it still says is kept. Its dock is changing just now, so don't call that from here.
    fn discard(&mut self, _: &mut Context<Self>) {
        log::error!(
            "{} says that the person typed something, and can't give it up",
            std::any::type_name::<Self>()
        );
    }

    /// Its title when that isn't the one of its kind, such as the name of a file.
    fn title(&self, _: &App) -> Option<SharedString> {
        None
    }
}

/// What a panel was when it closed or the program ended.
#[derive(Debug, Clone, Default)]
pub struct Before {
    /// What [`Content::save`] gave, or null. It comes from a file, so it can be anything.
    pub state: Value,
    /// The text of [`Content::typed`] that nobody has saved yet. From now on the panel has it, and says so there: nobody else does.
    pub typed: Option<String>,
}

impl Before {
    /// As it is in a saved layout. What was typed is never lost there: if it isn't a text, it comes as the JSON that it is.
    pub(super) fn read(saved: &Value) -> Self {
        let typed = match saved.get("typed") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => Some(text.clone()),
            Some(other) => Some(other.to_string()),
        };
        Self {
            state: saved.get("state").cloned().unwrap_or_default(),
            typed,
        }
    }
}

type Open = Rc<dyn Fn(Option<&str>, &Before, &mut Window, &mut App) -> Rc<dyn Body>>;

/// A kind of panel that the program offers.
#[derive(Clone)]
pub struct Kind {
    pub(super) id: &'static str,
    pub(super) title: SharedString,
    pub(super) icon: IconName,
    /// What the person works on, such as a file. The others are tools.
    pub(super) is_document: bool,
    pub(super) sizes: Sizes,
    open: Open,
}

impl Kind {
    /// `id` has a dot, such as `files.tree`. `open` gets the key of the panel, for a kind of which there are many (`files.text#notes.md`), and
    /// what was in it before. It checks both: they come from a file.
    pub fn new<V: Content>(
        id: &'static str,
        title: impl Into<SharedString>,
        icon: IconName,
        open: impl Fn(Option<&str>, &Before, &mut Window, &mut App) -> Entity<V> + 'static,
    ) -> Self {
        Self {
            id,
            title: title.into(),
            icon,
            is_document: false,
            sizes: Sizes::default(),
            open: Rc::new(move |key, before, window, cx| Rc::new(open(key, before, window, cx))),
        }
    }
}

impl Kind {
    /// Its panels are documents and not tools: a middle click on the tab closes one, its menu closes the others or all of them, and none hides at
    /// the side.
    pub fn document(mut self) -> Self {
        self.is_document = true;
        self
    }

    /// How much room its panels want, and how much they need: no divider makes one smaller than that.
    pub fn sizes(mut self, sizes: Sizes) -> Self {
        self.sizes = sizes;
        self
    }
}

/// A [`Content`] of any type.
pub(super) trait Body {
    fn view(&self) -> AnyView;
    fn save(&self, cx: &App) -> Value;
    fn typed(&self, cx: &App) -> Typed;
    fn write(&self, cx: &mut App) -> Task<bool>;
    fn discard(&self, cx: &mut App);
    fn title(&self, cx: &App) -> Option<SharedString>;
    fn focus(&self, cx: &App) -> FocusHandle;
    fn observe(&self, cx: &mut Context<DockPanel>) -> Subscription;
}

impl<V: Content> Body for Entity<V> {
    fn view(&self) -> AnyView {
        self.clone().into()
    }

    fn save(&self, cx: &App) -> Value {
        self.read(cx).save(cx)
    }

    fn typed(&self, cx: &App) -> Typed {
        self.read(cx).typed(cx)
    }

    fn write(&self, cx: &mut App) -> Task<bool> {
        self.update(cx, |content, cx| content.write(cx))
    }

    fn discard(&self, cx: &mut App) {
        self.update(cx, |content, cx| content.discard(cx));
    }

    fn title(&self, cx: &App) -> Option<SharedString> {
        self.read(cx).title(cx)
    }

    fn focus(&self, cx: &App) -> FocusHandle {
        self.read(cx).focus_handle(cx)
    }

    fn observe(&self, cx: &mut Context<DockPanel>) -> Subscription {
        cx.observe(self, |panel, _, cx| {
            cx.notify();
            // A panel that is just being opened has no dock yet.
            gpui::if_there(panel.dock.update(cx, |_, cx| cx.emit(Changed)));
        })
    }
}

#[derive(Default)]
struct Kinds(Rc<[Kind]>);

impl Global for Kinds {}

/// A longer title in a tab ends in "...".
const LONGEST: f32 = 200.0;

/// The name of our panels in GPUI Kit's saved layout. Once chosen, it never changes.
pub(super) const NAME: &str = "paddock.panel";

/// Takes the kinds of panels that the program offers. Call it once, before the first [`Dock`].
pub fn start(kinds: Vec<Kind>, cx: &mut App) {
    cx.set_global(Kinds(kinds.into()));
    register_panel(cx, NAME, |built, window, cx| {
        let saved = match built.info() {
            PanelInfo::Panel(saved) => saved.clone(),
            _ => Value::Null,
        };
        match DockPanel::open_saved(&saved, window, cx) {
            Some(panel) => panel_handle(panel),
            // `rule::keep` has looked at the whole arrangement before.
            None => unreachable!("a saved panel that the program doesn't have was not left out"),
        }
    });
}

/// What is there while another arrangement comes into an open window: GPUI Kit asks for the panels of a saved one only by what was saved.
pub(super) struct Live {
    panels: Vec<Entity<DockPanel>>,
    drafts: Drafts,
}

impl Global for Live {}

impl Live {
    /// During `fill` a saved panel that is open is that one, and another one opens with what was typed in it last.
    pub(super) fn while_open<R>(
        panels: Vec<Entity<DockPanel>>,
        drafts: Drafts,
        cx: &mut Context<Dock>,
        fill: impl FnOnce(&mut Context<Dock>) -> R,
    ) -> R {
        cx.set_global(Self { panels, drafts });
        let filled = fill(cx);
        cx.remove_global::<Self>();
        filled
    }
}

/// The kinds of panels that the program offers.
pub(super) fn kinds(cx: &App) -> Rc<[Kind]> {
    cx.try_global::<Kinds>().map(|k| k.0.clone()).unwrap_or_default()
}

/// The kind of the panel with this id, and its key. `None`: the program has no such panel.
fn kind_of(id: &str, cx: &App) -> Option<(Kind, Id)> {
    // An id that is none belongs to no panel of this program.
    let id = Id::parse(id).ok()?;
    let kind = kinds(cx).iter().find(|k| k.id == id.view())?.clone();
    Some((kind, id))
}

/// Whether the program has this panel.
pub(super) fn is_known(id: &str, cx: &App) -> bool {
    kind_of(id, cx).is_some()
}

/// A panel.
pub(super) struct DockPanel {
    pub(super) id: SharedString,
    pub(super) kind: Kind,
    body: Rc<dyn Body>,
    pub(super) dock: WeakEntity<Dock>,
    /// Where it stands beside others. One that hides is in none.
    tiles: WeakEntity<Tiles>,
    /// The dock's count when the keyboard last came into it. 0: never.
    pub(super) used: u64,
    /// What tells the dock of that.
    heard: Option<Subscription>,
    menu: menu::Open,
    /// Where the button of its menu stands.
    button: Rc<Cell<Bounds<Pixels>>>,
    _changes: Subscription,
}

impl DockPanel {
    /// Opens a panel as it was saved ([`save`](Self::save)), or gives the one that is open ([`Live`]).
    pub(super) fn open_saved(saved: &Value, window: &mut Window, cx: &mut App) -> Option<Entity<Self>> {
        let id = saved["id"].as_str().unwrap_or_default();
        let mut before = Before::read(saved);
        if let Some(live) = cx.try_global::<Live>() {
            if let Some(open) = live.panels.iter().find(|panel| panel.read(cx).id == id) {
                return Some(open.clone());
            }
            before.typed = live.drafts.get(id).cloned();
        }
        Self::open(id, &before, window, cx)
    }

    /// Opens the panel `id` with what was in it. `None`: the program has no such panel.
    pub(super) fn open(id: &str, before: &Before, window: &mut Window, cx: &mut App) -> Option<Entity<Self>> {
        let (kind, parsed) = kind_of(id, cx)?;
        let body = (kind.open)(parsed.key(), before, window, cx);
        Some(cx.new(|cx| Self {
            _changes: body.observe(cx),
            id: id.to_owned().into(),
            kind,
            body,
            menu: None,
            button: Rc::default(),
            dock: WeakEntity::new_invalid(),
            tiles: WeakEntity::new_invalid(),
            used: 0,
            heard: None,
        }))
    }

    /// The panel stands in this window from now on, which hears when the keyboard comes into it.
    pub(super) fn belongs_to(panel: &Entity<Self>, dock: WeakEntity<Dock>, tiles: WeakEntity<Tiles>, window: &mut Window, cx: &mut App) {
        let (home, weak) = (dock.clone(), panel.downgrade());
        let heard = window.on_focus_in(&panel.focus_handle(cx), cx, move |_, cx| {
            let Some(dock) = home.upgrade() else { return };
            let now = dock.update(cx, |dock, _| dock.next_use());
            // One that closed just now needs no count.
            gpui::if_there(weak.update(cx, |panel, _| panel.used = now));
        });
        panel.update(cx, |panel, _| (panel.dock, panel.tiles, panel.heard) = (dock, tiles, Some(heard)));
    }

    /// Its title: its own, or the one of its kind.
    pub(super) fn name(&self, cx: &App) -> SharedString {
        self.body.title(cx).unwrap_or_else(|| self.kind.title.clone())
    }

    pub(super) fn icon(&self) -> IconName {
        self.kind.icon.clone()
    }

    pub(super) fn typed(&self, cx: &App) -> Typed {
        self.body.typed(cx)
    }

    /// What saves what was typed in it, or gives it up. It is called on its own: what is in the panel may ask the panel.
    pub(super) fn body(&self) -> Rc<dyn Body> {
        self.body.clone()
    }

    /// How it looks, to open it again.
    pub(super) fn state(&self, cx: &App) -> Value {
        self.body.save(cx)
    }

    /// Its part of a saved layout. What the person typed stands beside the rest: it stays also in a program that has no such panel.
    pub(super) fn save(&self, cx: &App) -> Value {
        let mut saved = json!({ "id": self.id.as_ref(), "state": self.state(cx) });
        let typed = self.typed(cx);
        if fate(Way::Unasked, &typed) == Fate::Keep {
            saved["typed"] = json!(typed.text());
        }
        saved
    }
}

impl EventEmitter<PanelEvent> for DockPanel {}

impl Focusable for DockPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.body.focus(cx)
    }
}

impl BasePanel for DockPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }

    /// Its own menu has "Close".
    fn closable(&self, _: &App) -> bool {
        false
    }

    fn dump(&self, cx: &App) -> PanelState {
        let mut state = PanelState::new(NAME);
        state.info = PanelInfo::Panel(self.save(cx));
        state
    }
}

impl Panel for DockPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let id = self.id.clone();
        let tab = div()
            .id(SharedString::from(format!("title-of-{id}")))
            .debug_selector(move || format!("tab-{id}"))
            .max_w(px(LONGEST))
            .truncate()
            .child(self.name(cx));
        // Around the text, which hides what stands beside it.
        let tab = div().relative().child(carry::notes_tab(&self.tiles, &self.id)).child(tab);
        let tab = tab.id("tab");
        let middle = cx.listener(|panel, event: &ClickEvent, _, cx| {
            if event.is_middle_click() {
                super::go(&panel.dock, &panel.id, Place::Closed, cx);
            }
        });
        tab.when(self.kind.is_document, |tab| tab.on_aux_click(middle))
    }

    fn title_suffix(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (id, place) = (self.id.clone(), self.button.clone());
        let button = IconButton::new(SharedString::from(format!("menu-{id}")), IconName::Ellipsis, t("dock-menu"));
        let open = |panel: &mut Self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>| {
            let full = panel.dock.upgrade().is_some_and(|d| d.read(cx).is_full());
            let to = |to: Place| {
                let (dock, id) = (panel.dock.clone(), panel.id.clone());
                Entry::new(super::label(to), move |_, cx| super::go(&dock, &id, to, cx)).off(to == Place::PoppedOut && full)
            };
            let is_docked = panel.tiles.upgrade().is_none_or(|tiles| tiles.read(cx).is_main);
            let mut entries = vec![to(if is_docked { Place::PoppedOut } else { Place::Docked })];
            if !panel.kind.is_document {
                entries.push(to(Place::Hidden));
            }
            entries.extend([Entry::line(), to(Place::Closed)]);
            if panel.kind.is_document {
                let close = |label: SharedString, but: Option<SharedString>| {
                    let dock = panel.dock.clone();
                    Entry::new(label, move |_, cx| super::close_documents(&dock, but.as_ref(), cx))
                };
                entries.extend([
                    close(t("dock-close-others"), Some(panel.id.clone())),
                    close(t("dock-close-all"), None),
                ]);
            }
            let at = At::Under(panel.button.get());
            menu::open(entries, at, None, |panel: &mut Self| &mut panel.menu, panel, window, cx);
        };
        let place = canvas(move |bounds, _, _| place.set(bounds), |_, (), _, _| {});
        let button = button.small().chosen(self.menu.is_some()).on_click(cx.listener(open));
        Some(
            div()
                .relative()
                .child(place.absolute().inset_0())
                .child(button)
                .children(menu::shown(&self.menu)),
        )
    }

    /// In the toolbar: one in the menu would be GPUI Kit's own menu, beside ours.
    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        Some(PanelControl::Toolbar)
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl Render for DockPanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let id = self.id.clone();
        div()
            .size_full()
            .debug_selector(move || format!("panel-{id}"))
            .child(self.body.view())
    }
}
