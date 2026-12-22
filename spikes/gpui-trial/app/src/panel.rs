//! A view of the workbench: the same entity in the dock, floating, auto-hidden or in its own window.

use crate::commands::{AUTO_HIDE, Command, DOCK, FLOAT, POP_OUT};
use crate::live::{LiveState, LiveView};
use crate::theme::{MONO, Pd, pd};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement, ParentElement,
    PathBuilder, Render, SharedString, Styled, Window, canvas, div, point, px,
};
use gpui_kit::component::dock::{BasePanel, Panel, PanelControl, PanelEvent, PanelInfo, PanelState, register_panel};
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::{IconName, h_flex, v_flex};
use serde_json::{Value, json};

/// The name of our panels in the Kit's saved layout.
pub const PANEL_NAME: &str = "paddock.view";

/// A view the workbench offers.
pub struct ViewSpec {
    pub id: &'static str,
    pub title: &'static str,
    pub icon: IconName,
}

pub const VIEWS: &[ViewSpec] = &[
    ViewSpec {
        id: "explorer",
        title: "Explorer",
        icon: IconName::Folder,
    },
    ViewSpec {
        id: "overview",
        title: "Overview",
        icon: IconName::LayoutDashboard,
    },
    ViewSpec {
        id: "live",
        title: "Live log",
        icon: IconName::SquareTerminal,
    },
    ViewSpec {
        id: "notes",
        title: "Notes",
        icon: IconName::File,
    },
    ViewSpec {
        id: "output",
        title: "Output",
        icon: IconName::PanelBottom,
    },
    ViewSpec {
        id: "inspector",
        title: "Inspector",
        icon: IconName::Info,
    },
];

pub fn view_spec(id: &str) -> Option<&'static ViewSpec> {
    VIEWS.iter().find(|v| v.id == id)
}

enum Body {
    Live(Entity<LiveView>),
    Notes(Entity<TextareaState>),
    Fixed,
}

pub struct WorkPanel {
    pub spec: &'static ViewSpec,
    title: SharedString,
    body: Body,
    focus: FocusHandle,
}

impl WorkPanel {
    /// Builds a view from its saved state (`Null` for a new one). `None` for a view this build does not know.
    pub fn open(id: &str, state: &Value, window: &mut Window, cx: &mut App) -> Option<Entity<Self>> {
        let spec = view_spec(id)?;
        let title = state["title"].as_str().unwrap_or(spec.title).to_string().into();
        let body = match id {
            "live" => {
                // Damaged state opens the view as new instead of not at all.
                let live = serde_json::from_value(state["live"].clone()).unwrap_or(LiveState {
                    follow: true,
                    ..Default::default()
                });
                Body::Live(cx.new(|cx| LiveView::new(live, cx)))
            }
            "notes" => {
                let text = state["text"].as_str().unwrap_or("Notes stay with this panel.").to_string();
                Body::Notes(cx.new(|cx| TextareaState::new(window, cx).default_value(text)))
            }
            _ => Body::Fixed,
        };
        Some(cx.new(|cx| Self {
            spec,
            title,
            body,
            focus: cx.focus_handle(),
        }))
    }

    pub fn title_text(&self) -> SharedString {
        self.title.clone()
    }

    pub fn rename(&mut self, title: &str, cx: &mut Context<Self>) {
        self.title = paddock_window::close::clean_title(title, self.spec.title).into();
        cx.notify();
    }

    pub fn live(&self) -> Option<&Entity<LiveView>> {
        match &self.body {
            Body::Live(l) => Some(l),
            _ => None,
        }
    }

    pub fn notes(&self) -> Option<&Entity<TextareaState>> {
        match &self.body {
            Body::Notes(n) => Some(n),
            _ => None,
        }
    }

    /// `{view, state}`, the panel's own part of a saved layout.
    pub fn save(&self, cx: &App) -> Value {
        let mut state = json!({ "title": self.title.as_ref() });
        match &self.body {
            Body::Live(l) => state["live"] = json!(l.read(cx).state()),
            Body::Notes(n) => state["text"] = json!(n.read(cx).value().to_string()),
            Body::Fixed => {}
        }
        json!({ "view": self.spec.id, "state": state })
    }
}

/// Makes our panels known to the Kit's saved layouts.
pub fn register(cx: &mut App) {
    register_panel(cx, PANEL_NAME, |built, window, cx| {
        let PanelInfo::Panel(saved) = built.info() else {
            return missing(cx);
        };
        let saved = saved.clone();
        match WorkPanel::open(saved["view"].as_str().unwrap_or_default(), &saved["state"], window, cx) {
            Some(p) => gpui_kit::component::dock::panel_handle(p),
            None => missing(cx),
        }
    });
}

fn missing(cx: &mut App) -> std::sync::Arc<dyn gpui_kit::component::dock::BasePanelView> {
    gpui_kit::component::dock::panel_handle(cx.new(|cx| WorkPanel {
        spec: &VIEWS[1],
        title: "Unknown view".into(),
        body: Body::Fixed,
        focus: cx.focus_handle(),
    }))
}

impl EventEmitter<PanelEvent> for WorkPanel {}

impl Focusable for WorkPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for WorkPanel {
    fn panel_name(&self) -> &'static str {
        PANEL_NAME
    }

    fn dump(&self, cx: &App) -> PanelState {
        let mut state = PanelState::new(PANEL_NAME);
        state.info = PanelInfo::Panel(self.save(cx));
        state
    }
}

/// The commands that move a view, for its menu wherever it is.
pub fn move_menu(menu: PopupMenu, view: &str, docked: bool) -> PopupMenu {
    let to = |c: &str| Box::new(Command::new(format!("{c}:{view}")));
    let menu = if docked { menu } else { menu.menu("Dock", to(DOCK)) };
    menu.menu("Pop out", to(POP_OUT))
        .menu("Float", to(FLOAT))
        .menu("Auto-hide", to(AUTO_HIDE))
}

impl Panel for WorkPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // The name a test finds the tab by.
        let id = self.spec.id;
        div()
            .id("title")
            .debug_selector(move || format!("tab-{id}"))
            .child(self.title.clone())
    }

    fn dropdown_menu(&mut self, menu: PopupMenu, _: &mut Window, _: &mut Context<Self>) -> PopupMenu {
        move_menu(menu, self.spec.id, true)
    }

    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        Some(PanelControl::Menu)
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

fn line(t: &Pd, name: &'static str, value: &'static str) -> impl IntoElement + use<> {
    h_flex()
        .gap_3()
        .child(div().w(px(96.0)).text_color(t.text_muted).child(name))
        .child(div().text_color(t.text).child(value))
}

/// Bars and a line, painted by hand: the drawing in the screenshot test.
fn drawing(t: Pd) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
            let at = |x: f32, y: f32| point(b.origin.x + px(x), b.origin.y + px(y));
            for i in 0..=4 {
                let y = (h / 4.0 * i as f32).min(h - 1.0).round();
                window.paint_quad(gpui::fill(
                    gpui::Bounds::new(at(0.0, y), gpui::size(b.size.width, px(1.0))),
                    t.hairline,
                ));
            }
            let mut path = PathBuilder::stroke(px(2.0));
            for i in 0..=48 {
                let x = i as f32 / 48.0;
                let y = 0.5 + 0.34 * (x * 9.0).sin() * (1.0 - 0.5 * x);
                if i == 0 {
                    path.move_to(at(0.0, y * h))
                } else {
                    path.line_to(at(x * w, y * h))
                }
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, t.chart_1);
            }
        },
    )
    .w_full()
    .h(px(140.0))
}

fn fixed(id: &str, t: &Pd) -> AnyElement {
    let body = v_flex().gap_2().p_3().size_full();
    match id {
        "explorer" => body
            .gap_1()
            .children(
                [
                    "paddock",
                    "  crates",
                    "    paddock-window",
                    "    paddock-dialogs",
                    "  ui",
                    "  apps",
                    "    debrief",
                ]
                .map(|n| {
                    let depth = (n.len() - n.trim_start().len()) as f32;
                    h_flex().h(px(22.0)).pl(px(depth * 7.0)).text_color(t.text).child(n.trim_start())
                }),
            )
            .into_any_element(),
        "overview" => body
            .p_4()
            .gap_3()
            .child(div().text_size(px(18.0)).font_weight(gpui::FontWeight::BOLD).child("Overview"))
            .child(line(t, "Shell", "Title bar, menus, dialogs, tray"))
            .child(line(t, "Workbench", "Dock, pop-out, float, auto-hide"))
            .child(div().pt_2().child(drawing(*t)))
            .into_any_element(),
        "output" => body
            .font_family(MONO)
            .text_size(px(12.0))
            .text_color(t.text_muted)
            .child("0 errors, 0 warnings")
            .child("Layout loaded")
            .into_any_element(),
        _ => body
            .child(line(t, "Name", "Live log"))
            .child(line(t, "Updates", "10 a second"))
            .child(line(t, "Rows kept", "5000"))
            .into_any_element(),
    }
}

impl Render for WorkPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = pd(cx);
        let id = self.spec.id;
        let body = match &self.body {
            Body::Live(l) => l.clone().into_any_element(),
            Body::Notes(n) => Textarea::new(n).appearance(false).h_full().into_any_element(),
            Body::Fixed => fixed(id, &t),
        };
        div()
            .id(id)
            .debug_selector(move || format!("panel-{id}"))
            .track_focus(&self.focus)
            .size_full()
            .overflow_hidden()
            .bg(t.surface_1)
            .text_color(t.text)
            .child(body)
    }
}
