//! A panel: one entity, wherever it is, so what is in it moves along.

use super::{Changed, Dock, Place};
use gpui::button::IconButton;
use gpui::component::IconName;
use gpui::component::dock::{BasePanel, Panel, PanelControl, PanelEvent, PanelInfo, PanelState, panel_handle, register_panel};
use gpui::menu::{self, At, Entry};
use gpui::text::t;
use gpui::theme::Theme;
use gpui::{
    AnyView, App, AppContext, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, Global, InteractiveElement, IntoElement,
    ParentElement, Pixels, Render, SharedString, Styled, Subscription, WeakEntity, Window, canvas, div,
};
use paddock_panels::Panel as Id;
use serde_json::{Value, json};
use std::cell::Cell;
use std::rc::Rc;

/// What stands in a panel.
///
/// Call `cx.notify()` when what it saves or its title changes. It is asked soon after that, not only at the end.
pub trait Content: Render + Focusable {
    /// What it needs to look the same after a new start. All panels of a window together may be 1 MiB; more isn't stored, and the person is told.
    fn save(&self, _: &App) -> Value {
        Value::Null
    }

    /// Its title when that isn't the one of its kind, such as the name of a file.
    fn title(&self, _: &App) -> Option<SharedString> {
        None
    }
}

type Open = Rc<dyn Fn(Option<&str>, &Value, &mut Window, &mut App) -> Box<dyn Body>>;

/// A kind of panel that the program offers.
#[derive(Clone)]
pub struct Kind {
    pub(super) id: &'static str,
    pub(super) title: SharedString,
    pub(super) icon: IconName,
    open: Open,
}

impl Kind {
    /// `id` has a dot, such as `files.tree`. `open` gets the key of the panel, for a kind of which there are many (`files.text#notes.md`), and
    /// what [`Content::save`] gave, or null. It checks both: they come from a file.
    pub fn new<V: Content>(
        id: &'static str,
        title: impl Into<SharedString>,
        icon: IconName,
        open: impl Fn(Option<&str>, &Value, &mut Window, &mut App) -> Entity<V> + 'static,
    ) -> Self {
        Self {
            id,
            title: title.into(),
            icon,
            open: Rc::new(move |key, state, window, cx| Box::new(open(key, state, window, cx))),
        }
    }
}

/// A [`Content`] of any type.
trait Body {
    fn view(&self) -> AnyView;
    fn save(&self, cx: &App) -> Value;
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
            let _ = panel.dock.update(cx, |_, cx| cx.emit(Changed));
        })
    }
}

/// Stands in the place of a panel that this version of the program doesn't know, and keeps what was saved.
struct Missing {
    state: Value,
    focus: FocusHandle,
}

impl Render for Missing {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        div()
            .debug_selector(|| "missing-panel".into())
            .p(theme.space.s4)
            .text_color(theme.colors.text_muted)
            .child(t("dock-missing"))
    }
}

impl Focusable for Missing {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Content for Missing {
    fn save(&self, _: &App) -> Value {
        self.state.clone()
    }
}

#[derive(Default)]
struct Kinds(Rc<[Kind]>);

impl Global for Kinds {}

/// The name of our panels in GPUI Kit's saved layout. Once chosen, it never changes.
const NAME: &str = "paddock.panel";

/// Takes the kinds of panels that the program offers. Call it once, before the first [`Dock`].
pub fn start(kinds: Vec<Kind>, cx: &mut App) {
    cx.set_global(Kinds(kinds.into()));
    register_panel(cx, NAME, |built, window, cx| {
        let saved = match built.info() {
            PanelInfo::Panel(saved) => saved.clone(),
            _ => Value::Null,
        };
        let id = saved["id"].as_str().unwrap_or_default();
        panel_handle(DockPanel::open(id, &saved["state"], window, cx))
    });
}

/// The kinds of panels that the program offers.
pub(super) fn kinds(cx: &App) -> Rc<[Kind]> {
    cx.try_global::<Kinds>().map(|k| k.0.clone()).unwrap_or_default()
}

/// A panel.
pub(super) struct DockPanel {
    pub(super) id: SharedString,
    kind: Option<Kind>,
    body: Box<dyn Body>,
    pub(super) dock: WeakEntity<Dock>,
    menu: menu::Open,
    /// Where the button of its menu stands.
    button: Rc<Cell<Bounds<Pixels>>>,
    _changes: Subscription,
}

impl DockPanel {
    pub(super) fn open(id: &str, state: &Value, window: &mut Window, cx: &mut App) -> Entity<Self> {
        let parsed = Id::parse(id).ok();
        let kind = parsed.as_ref().and_then(|p| kinds(cx).iter().find(|k| k.id == p.view()).cloned());
        let body = match &kind {
            Some(kind) => (kind.open)(parsed.as_ref().and_then(Id::key), state, window, cx),
            None => {
                log::warn!("a saved panel is not one of this program");
                Box::new(cx.new(|cx| Missing {
                    state: state.clone(),
                    focus: cx.focus_handle(),
                }))
            }
        };
        cx.new(|cx| Self {
            _changes: body.observe(cx),
            id: id.to_owned().into(),
            kind,
            body,
            menu: None,
            button: Rc::default(),
            dock: WeakEntity::new_invalid(),
        })
    }

    /// Its title: its own, or the one of its kind.
    pub(super) fn name(&self, cx: &App) -> SharedString {
        let own = self.body.title(cx);
        own.or_else(|| self.kind.as_ref().map(|k| k.title.clone()))
            .unwrap_or_else(|| self.id.clone())
    }

    pub(super) fn icon(&self) -> IconName {
        self.kind.as_ref().map_or(IconName::Info, |k| k.icon.clone())
    }

    /// Its part of a saved layout.
    pub(super) fn save(&self, cx: &App) -> Value {
        json!({ "id": self.id.as_ref(), "state": self.body.save(cx) })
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
        div().debug_selector(move || format!("tab-{id}")).child(self.name(cx))
    }

    fn title_suffix(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (id, place) = (self.id.clone(), self.button.clone());
        let button = IconButton::new(SharedString::from(format!("menu-{id}")), IconName::Ellipsis, t("dock-menu"));
        let open = |panel: &mut Self, _: &gpui::ClickEvent, window: &mut Window, cx: &mut Context<Self>| {
            let full = panel.dock.upgrade().is_some_and(|d| d.read(cx).is_full());
            let to = |to: Place| {
                let (dock, id) = (panel.dock.clone(), panel.id.clone());
                Entry::new(super::label(to), move |window, cx| super::go(&dock, &id, to, window, cx)).off(to == Place::PoppedOut && full)
            };
            let entries = [
                to(Place::PoppedOut),
                to(Place::Floating),
                to(Place::Hidden),
                Entry::line(),
                to(Place::Closed),
            ];
            let at = At::Under(panel.button.get());
            menu::open(entries, at, None, |panel: &mut Self| &mut panel.menu, panel, window, cx);
        };
        let place = canvas(move |bounds, _, _| place.set(bounds), |_, (), _, _| {});
        let button = button.chosen(self.menu.is_some()).on_click(cx.listener(open));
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
