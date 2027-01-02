//! The workbench of the sample: five panels with invented content.

use crate::card::{column, row, text};
use gpui::button::{Button, Kind as Press};
use gpui::component::IconName;
use gpui::component::input::{InputEvent, Textarea, TextareaState};
use gpui::theme::Theme;
use gpui::{
    App, AppContext, Context, Entity, FocusHandle, Focusable, Global, InteractiveElement, IntoElement, ParentElement, Render, Styled,
    Subscription, WeakEntity, Window, div, px,
};
use paddock_desktop::dock::{self, Area, Content, Dock, Kind, Start, Typed};
use paddock_desktop::menus::Entry;

/// The panel to write in.
pub const NOTES: &str = "sample.notes";
const FILES: &str = "sample.files";
const LOG: &str = "sample.log";
const HINTS: &str = "sample.hints";
const PROBLEMS: &str = "sample.problems";

const NAMES: [&str; 5] = ["Reports", "archive.zip", "letters.md", "notes.md", "prices.csv"];
const LINES: [&str; 4] = [
    "15:04:00  Opened the folder Reports",
    "15:04:01  Read 5 files",
    "15:04:02  Checked archive.zip",
    "15:04:02  Ready",
];
const WRONG: [&str; 2] = ["prices.csv: row 14 has no price", "archive.zip: one file in it is damaged"];
const ADVICE: [&str; 3] = [
    "Drag a panel by its title or its tab to another place.",
    "The menu in the title has more places.",
    "Close a panel, and \"Reset panels\" brings it back with what was in it.",
];
const FIRST: &str = "Prices go up on 4 January. Write to the suppliers before that.";

/// Tells the kit which panels there are.
pub fn start(cx: &mut App) {
    let list = |id, title: &'static str, icon, lines: &'static [&'static str]| {
        Kind::new(id, title, icon, move |_, _, _, cx| {
            cx.new(|cx| List {
                lines,
                focus: cx.focus_handle(),
            })
        })
    };
    let notes = Kind::new(NOTES, "Notes", IconName::File, |_, saved, window, cx| {
        let words = saved.typed.clone().unwrap_or_else(|| FIRST.to_owned());
        let field = cx.new(|cx| TextareaState::new(window, cx).default_value(words));
        cx.new(|cx| {
            // Not at everything that happens in the field: its cursor blinks.
            let typed = cx.subscribe(&field, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            Notes {
                field,
                given_up: false,
                _typed: typed,
            }
        })
    })
    .document();
    let kinds = vec![
        list(FILES, "Files", IconName::Folder, &NAMES),
        notes,
        list(LOG, "Log", IconName::SquareTerminal, &LINES),
        list(PROBLEMS, "Problems", IconName::TriangleAlert, &WRONG),
        list(HINTS, "Hints", IconName::Info, &ADVICE),
    ];
    dock::start(kinds, cx);
}

/// The panels that the Window menu is for.
struct Open(WeakEntity<Dock>);

impl Global for Open {}

/// The lines of the Window menu, once there are panels.
pub fn commands(cx: &App) -> Vec<Entry> {
    cx.try_global::<Open>().map(|open| dock::commands(&open.0, cx)).unwrap_or_default()
}

/// Calls this when there are panels.
pub fn on_open(act: impl FnMut(&mut App) + 'static, cx: &mut App) {
    cx.observe_global::<Open>(act).detach();
}

/// The page with the panels.
pub struct Workbench {
    dock: Entity<Dock>,
}

impl Workbench {
    /// The page with its panels where they were the last time.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let part = |area, size, panels: &[&'static str], hidden| Start {
            area,
            size,
            panels: panels.to_vec(),
            hidden,
        };
        let start = vec![
            part(Area::Left, 220.0, &[FILES], false),
            part(Area::Center, 0.0, &[NOTES], false),
            part(Area::Bottom, 170.0, &[LOG, PROBLEMS], false),
            part(Area::Right, 280.0, &[HINTS], true),
        ];
        let dock = cx.new(|cx| Dock::kept("main", start, window, cx));
        cx.set_global(Open(dock.downgrade()));
        Self { dock }
    }

    /// Its panels.
    pub fn dock(&self) -> &Entity<Dock> {
        &self.dock
    }
}

impl Render for Workbench {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let reset = cx.listener(|page, _, window, cx| page.dock.update(cx, |dock, cx| dock.ask_to_reset(window, cx)));
        column(px(0.0))
            .size_full()
            .bg(t.colors.bg)
            .child(
                row(t.space.s2)
                    .flex_none()
                    .px(t.space.s3)
                    .py(t.space.s2)
                    .border_b_1()
                    .border_color(t.colors.hairline)
                    .child(Button::new("reset-panels", Press::Ordinary, "Reset panels").on_click(reset)),
            )
            .child(div().flex_1().min_h(px(0.0)).child(self.dock.clone()))
    }
}

/// Lines of text.
struct List {
    lines: &'static [&'static str],
    focus: FocusHandle,
}

impl Render for List {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        column(t.space.s1)
            .size_full()
            .track_focus(&self.focus)
            .p(t.space.s3)
            .overflow_hidden()
            .bg(t.colors.surface_1)
            .text_color(t.colors.text)
            .children(self.lines.iter().map(|line| text(t.text.body).child(*line)))
    }
}

impl Focusable for List {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Content for List {
    fn typed(&self, _: &App) -> Typed {
        Typed::Nothing
    }
}

/// A text to change.
struct Notes {
    field: Entity<TextareaState>,
    /// The person doesn't want the text any more, and the panel closes.
    given_up: bool,
    _typed: Subscription,
}

impl Render for Notes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        div()
            .size_full()
            .p(t.space.s3)
            .bg(t.colors.surface_1)
            .child(Textarea::new(&self.field).h_full().bg(t.colors.surface_1))
    }
}

impl Focusable for Notes {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl Content for Notes {
    /// The notes are in no file, so the panel keeps them.
    fn typed(&self, cx: &App) -> Typed {
        let text = self.field.read(cx).value();
        if self.given_up || text.as_ref() == FIRST {
            return Typed::Nothing;
        }
        Typed::OnlyHere(text.as_ref().to_owned())
    }

    fn discard(&mut self, _: &mut Context<Self>) {
        self.given_up = true;
    }
}
