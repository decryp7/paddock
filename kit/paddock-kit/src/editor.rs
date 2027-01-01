//! A field for a text of several lines, and one line with completion and colours.
//!
//! The program gives what depends on its language: where something is wrong ([`Mark`]), which part is what ([`Part`]), and what can stand at
//! the cursor ([`Suggestion`]). Each of them belongs to one text. For another text than the one that the person sees now it is not shown.
//!
//! ```text
//! let query = cx.new(|cx| Code::line("query", "", window, cx).suggests(|asked, cx| ask_the_engine(asked, cx), cx));
//! cx.subscribe(&query, |page, query, _: &Changed, cx| page.read_the_query(query.read(cx).text(cx), cx)).detach();
//! field(&query, "Query", cx)
//! ```

use crate::button::{Button, Kind};
use crate::field::Field;
use crate::text::t;
use crate::theme::Theme;
use crate::{if_there, keys};
use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement, Keystroke,
    ParentElement, Render, SharedString, Styled, Subscription, Task, Window, div, px,
};
use gpui_kit::component::highlighter::{HighlightTheme, HighlightThemeStyle};
use gpui_kit::component::input::{Editor, EditorState, Enter, GutterStyle, InputEvent, Rope, RopeExt};
use gpui_kit::component::theme::Theme as KitTheme;
use gpui_kit::component::{Icon, IconName, Sizable};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

mod marks;
mod one_line;
mod parts;
mod suggest;

pub use marks::{Mark, Severity};
pub use parts::{Kind as PartKind, Part};
pub use suggest::{Asked, Suggestion};

/// The person changed the text. What [`Code::set`] brings doesn't count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Changed;

/// The person is done and wants the text used: Enter in one line, Ctrl or Command and Enter in several.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sent;

/// What became of a text from outside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "the person's own text may have stayed"]
pub enum Came {
    /// It is the text now.
    Shown,
    /// The person has typed something that the program doesn't have yet. That stays, and the person can take the other text.
    Waits,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    Lines,
    Line,
}

/// What is known of the suggestions, where the person can't see it from the list.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Said {
    /// The person asked with the keys and nothing has come yet.
    Looks,
    /// The person asked with the keys and there are none.
    Nothing,
    /// Nobody could say, and why. It stays until somebody can.
    NoAnswer(SharedString),
}

/// The state of a text in a language: a file with settings, a query. It draws itself; one line also stands in a [`field`].
pub struct Code {
    id: SharedString,
    form: Form,
    editor: Entity<EditorState>,
    read_only: bool,
    /// The text that the program has.
    given: String,
    /// The one that came from outside and waits for the person.
    other: Option<String>,
    marks: Vec<Mark>,
    painted: parts::Painted,
    suggests: bool,
    said: Option<Said>,
    _hears: [Subscription; 3],
}

impl EventEmitter<Changed> for Code {}
impl EventEmitter<Sent> for Code {}

impl Focusable for Code {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

impl Code {
    /// Several lines with their numbers.
    pub fn lines(id: impl Into<SharedString>, text: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new(id.into(), Form::Lines, text, window, cx)
    }

    /// One line, whatever is typed, pasted or dictated. GPUI Kit has completion and colours only in its editor of several lines: this is that
    /// one, and each way in for a line break is closed here.
    pub fn line(id: impl Into<SharedString>, text: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new(id.into(), Form::Line, text, window, cx)
    }

    fn new(id: SharedString, form: Form, text: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let given = form.fits(text);
        let editor = cx.new(|cx| {
            let state = EditorState::new(window, cx).default_value(given.clone()).scroll_bounce(false);
            match form {
                Form::Lines => state.folding(false).active_line_only_when_focused(true),
                Form::Line => state
                    .line_number(false)
                    .folding(false)
                    .indent_guides(false)
                    .auto_close(false)
                    .smart_indent(false)
                    .searchable(false)
                    .soft_wrap(false)
                    .scroll_beyond_last_line(Some(0)),
            }
        });
        let painted = parts::Painted::new(&editor, cx);
        let hears = [
            cx.subscribe_in(&editor, window, Self::hears),
            cx.observe_global::<Theme>(|code, cx| code.painted.look_again(cx)),
            keys::first(&editor.focus_handle(cx), window, cx, Self::key),
        ];
        Self {
            id,
            form,
            editor,
            read_only: false,
            given,
            other: None,
            marks: Vec::new(),
            painted,
            suggests: false,
            said: None,
            _hears: hears,
        }
    }

    /// Where the choices at the cursor come from. It is asked at each text that is typed, and with Ctrl and Space. Look them up on another
    /// thread when that isn't done in an instant. An answer that comes when the text or the cursor is another one is not shown.
    pub fn suggests(
        mut self,
        ask: impl Fn(Asked, &mut App) -> Task<Result<Vec<Suggestion>, String>> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let code = cx.weak_entity();
        self.suggests = true;
        self.editor.update(cx, |state, _| {
            state.lsp_mut().completion_provider = Some(Rc::new(suggest::Provider::new(code, ask)));
        });
        self
    }

    /// What stands in it while it is empty.
    pub fn example(self, text: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        self.editor.update(cx, |state, cx| state.set_placeholder(text, window, cx));
        self
    }

    /// The text can be read, selected and copied, and not changed.
    pub fn read_only(&mut self, read_only: bool, cx: &mut Context<Self>) {
        self.read_only = read_only;
        cx.notify();
    }

    /// The text that the person sees.
    pub fn text(&self, cx: &App) -> String {
        self.editor.read(cx).text().to_string()
    }

    /// Whether the person has typed something that the program doesn't have yet.
    pub fn is_changed(&self, cx: &App) -> bool {
        self.text(cx) != self.given
    }

    /// A text from outside, such as the file's after another program changed it. What the person typed is never lost to it.
    pub fn set(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> Came {
        let text = self.form.fits(text);
        let now = self.text(cx);
        if now != text && now != self.given {
            self.other = Some(text);
            cx.notify();
            return Came::Waits;
        }
        if now != text {
            self.show(&text, window, cx);
        }
        (self.given, self.other) = (text, None);
        cx.notify();
        Came::Shown
    }

    /// The program has this text now: it saved it or used it. What the person has typed since then counts as changed.
    pub fn has(&mut self, text: &str, cx: &mut Context<Self>) {
        (self.given, self.other) = (self.form.fits(text), None);
        cx.notify();
    }

    /// The text from outside that waits because the person had typed something.
    pub fn other(&self) -> Option<&str> {
        self.other.as_deref()
    }

    /// Takes the text from outside. Undo brings back what the person had typed.
    pub fn take_other(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.other.take() {
            // It tells of the change, as typing does.
            self.editor.update(cx, |state, cx| state.replace_all(text.clone(), window, cx));
            self.given = text;
            cx.notify();
        }
    }

    /// What is wrong in `text`. `false`: the person sees another text by now, and nothing changes. With the next change all marks go, until
    /// the program has read the new text.
    pub fn mark(&mut self, text: &str, marks: Vec<Mark>, cx: &mut Context<Self>) -> bool {
        let same = self.text(cx) == text;
        if same {
            self.marks = marks::show(&self.editor, text, marks, cx);
            self.painted.marks(&self.marks, cx);
            cx.notify();
        }
        same
    }

    /// Which part of `text` is what; the kit gives the colours. `false`: the person sees another text by now, and nothing changes. While the
    /// person types, the colours move with the text.
    pub fn paint(&mut self, text: &str, parts: &[Part], cx: &mut Context<Self>) -> bool {
        let same = self.text(cx) == text;
        if same {
            self.painted.parts(text, parts, cx);
        }
        same
    }

    /// Without a way back to the earlier text. The cursor and what is in sight stay where they are.
    fn show(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.clear(cx);
        self.painted.clear(cx);
        self.editor.update(cx, |state, cx| {
            let (at, sight) = (state.text().offset_to_position(state.cursor()), state.scroll_offset());
            state.set_value(text.to_owned(), window, cx);
            let at = state.text().position_to_offset(&at);
            state.set_selected_range(at..at, cx);
            state.set_scroll_offset(sight, cx);
        });
    }

    /// What was said of the earlier text.
    fn clear(&mut self, cx: &mut Context<Self>) {
        self.marks.clear();
        self.painted.marks(&[], cx);
        if !matches!(self.said, Some(Said::NoAnswer(_))) {
            self.said = None;
        }
        cx.notify();
    }

    fn hears(&mut self, _: &Entity<EditorState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::Change => {
                self.clear(cx);
                self.stays_one_line(window, cx);
                if self.other.is_some() && self.other.as_deref() == Some(self.text(cx).as_str()) {
                    self.given = self.other.take().unwrap_or_default();
                }
                cx.emit(Changed);
            }
            InputEvent::PressEnter { secondary: true, .. } => cx.emit(Sent),
            _ => {}
        }
    }

    /// For every way in that has no guard of its own: dictation, an input method when its word is finished, a suggestion. Undo ends here, because it would bring the
    /// line break back.
    fn stays_one_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.form == Form::Lines {
            return;
        }
        let text = self.text(cx);
        if let Some(flat) = one_line::flat(&text) {
            self.painted.clear(cx);
            self.editor.update(cx, |state, cx| {
                let at = one_line::place(&text, state.cursor());
                state.set_value(flat, window, cx);
                state.set_selected_range(at..at, cx);
            });
        }
    }

    /// `true`: GPUI Kit must not paste it, because it is done.
    fn pastes(editor: &Entity<EditorState>, item: &ClipboardItem, window: &mut Window, cx: &mut App) -> bool {
        let flat = item.text().and_then(|text| one_line::pasted(&text));
        let done = flat.is_some();
        if let Some(flat) = flat {
            editor.update(cx, |state, cx| state.replace(flat, window, cx));
        }
        done
    }

    /// The keys that the kit takes before GPUI Kit's editor does.
    fn key(&mut self, key: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let held = key.modifiers;
        let (only_shift, none) = (!(held.control || held.alt || held.platform || held.function), !held.modified());
        match key.key.as_str() {
            "space" if self.suggests && held.control && !(held.alt || held.platform || held.shift || held.function) => {
                self.asks(window, cx);
                true
            }
            // GPUI Kit's editor makes a new line of it, also of a plain one that it only tells of: the key goes on and types its character.
            "enter" if self.form == Form::Line => {
                if !self.list_takes_enter(window, cx) {
                    cx.emit(Sent);
                }
                true
            }
            // In one line Tab goes on to the next field, and doesn't move the text to the right.
            "tab" if self.form == Form::Line && only_shift => {
                match (none && self.list_takes_enter(window, cx), held.shift) {
                    (true, _) => {}
                    (false, false) => window.focus_next(cx),
                    (false, true) => window.focus_prev(cx),
                }
                true
            }
            _ => false,
        }
    }

    /// The open list of suggestions takes its chosen row. `false`: none is open.
    fn list_takes_enter(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let enter = Enter {
            secondary: false,
            shift: false,
        };
        self.editor
            .update(cx, |state, cx| state.route_overlay_action(Box::new(enter), window, cx))
    }

    /// The person asks for suggestions with the keys, so they are told also when there are none.
    fn asks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only || self.editor.read(cx).completion_menu_state().open {
            return;
        }
        self.said = Some(Said::Looks);
        self.editor.update(cx, |state, cx| state.show_completions(window, cx));
        cx.notify();
    }

    /// The program answered for the cursor at `at`.
    fn answered(&mut self, by_key: bool, at: usize, answer: Result<usize, &str>, cx: &mut Context<Self>) {
        let here = self.editor.read(cx).cursor() == at;
        self.said = match answer {
            Ok(0) if by_key && here => Some(Said::Nothing),
            Ok(_) => None,
            Err(why) => {
                log::warn!("the text {} gets no suggestions: {why}", self.id);
                Some(Said::NoAnswer(why.to_owned().into()))
            }
        };
        cx.notify();
    }

    /// The first mark in words, with its line where there are several.
    fn wrong(&self, cx: &App) -> Option<(Severity, SharedString)> {
        let first = marks::first(&self.marks)?;
        let mut words = first.text.to_string();
        if self.form == Form::Lines {
            let line = self.editor.read(cx).text().offset_to_position(first.at.start).line + 1;
            words = t("editor-at-line").replace("{line}", &line.to_string()).replace("{text}", &words);
        }
        if self.marks.len() > 1 {
            let more = (self.marks.len() - 1).to_string();
            words = t("editor-more").replace("{count}", &more).replace("{text}", &words);
        }
        Some((first.severity, words.into()))
    }

    /// What else there is to say about the text.
    fn note(&self) -> Option<SharedString> {
        if self.other.is_some() {
            return Some(t("editor-other"));
        }
        self.said.as_ref().map(|said| match said {
            Said::Looks => t("editor-looks"),
            Said::Nothing => t("editor-nothing"),
            Said::NoAnswer(why) => t("editor-no-answer").replace("{why}", why).into(),
        })
    }

    /// The button that takes the other text.
    fn take_button(&self, cx: &Context<Self>) -> Option<Button> {
        self.other.as_ref()?;
        let code = cx.weak_entity();
        let take = Button::new(SharedString::from(format!("{}-take", self.id)), Kind::Quiet, t("editor-take"));
        Some(take.on_click(move |_, window, cx| if_there(code.update(cx, |code, cx| code.take_other(window, cx)))))
    }

    fn control(&self, cx: &App) -> Editor {
        let t = Theme::get(cx);
        let numbers = GutterStyle::default()
            .with_gap(t.space.s3)
            .with_line_number_color(t.colors.text_subtle)
            .with_active_line_number_color(t.colors.text);
        let editor = Editor::new(&self.editor)
            .appearance(false)
            .bordered(false)
            .readonly(self.read_only)
            .text_size(t.text.body.size)
            .line_height(t.text.body.line);
        match self.form {
            Form::Lines => editor.gutter_style(numbers).h_full(),
            Form::Line => {
                let state = self.editor.clone();
                // The smallest one has no room above its text, and 4 pixels beside it.
                editor
                    .xsmall()
                    .gutter_style(numbers.with_gap(px(0.0)))
                    .on_paste(move |item, window, cx| Self::pastes(&state, item, window, cx))
            }
        }
    }
}

/// What a test sees of it.
#[cfg(feature = "test-support")]
impl Code {
    /// GPUI Kit's editor in it.
    pub fn inside(&self) -> &Entity<EditorState> {
        &self.editor
    }

    /// What it says about the text, apart from the marks.
    pub fn says(&self) -> Option<SharedString> {
        self.note()
    }

    /// What it says about the marks.
    pub fn says_wrong(&self, cx: &App) -> Option<SharedString> {
        self.wrong(cx).map(|(_, words)| words)
    }

    /// Which part is drawn as what.
    pub fn painted(&self, cx: &App) -> Vec<Part> {
        self.painted.now(cx)
    }
}

impl Form {
    /// The text as this form can hold it.
    fn fits(self, text: &str) -> String {
        match self {
            Self::Lines => None,
            Self::Line => one_line::flat(text),
        }
        .unwrap_or_else(|| text.to_owned())
    }
}

impl Render for Code {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let id = self.id.clone();
        let text = div().debug_selector(move || format!("{id}-text")).w_full().overflow_hidden();
        if self.form == Form::Line {
            // GPUI Kit's editor is never lower than two lines; the second one is cut off.
            return text.h(t.text.body.line).ml(-t.space.s1).child(self.control(cx));
        }
        let wrong = self.wrong(cx).map(|(severity, words)| {
            let icon = match severity {
                Severity::Error => IconName::CircleX,
                Severity::Warning => IconName::TriangleAlert,
            };
            let id = self.id.clone();
            div()
                .debug_selector(move || format!("{id}-wrong"))
                .flex()
                .gap(t.space.s1)
                .text_color(severity.color(&t))
                .child(Icon::new(icon).size(px(14.0)).flex_none())
                .child(div().min_w(px(0.0)).line_clamp(3).child(words))
        });
        let note = self.note().map(|words| {
            let id = self.id.clone();
            div()
                .debug_selector(move || format!("{id}-note"))
                .flex()
                .items_center()
                .gap(t.space.s2)
                .text_color(t.colors.text_muted)
                .child(div().flex_1().min_w(px(0.0)).line_clamp(3).child(words))
                .children(self.take_button(cx))
        });
        let below = (wrong.is_some() || note.is_some()).then(|| {
            div()
                .flex_none()
                .border_t_1()
                .border_color(t.colors.hairline)
                .bg(t.colors.surface_1)
                .px(t.space.s3)
                .py(t.space.s1)
                .flex()
                .flex_col()
                .gap(t.space.s1)
                .text_size(t.text.label.size)
                .line_height(t.text.label.line)
                .children(wrong)
                .children(note)
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.colors.surface_code)
            .child(text.flex_1().min_h(px(0.0)).child(self.control(cx)))
            .children(below)
    }
}

/// One line of it as a field of a form, with what is wrong with it below.
pub fn field(code: &Entity<Code>, label: impl Into<SharedString>, cx: &mut App) -> Field {
    let (id, wrong, note, take) = code.update(cx, |code, cx| (code.id.clone(), code.wrong(cx), code.note(), code.take_button(cx)));
    let focus = code.focus_handle(cx);
    // A field is red only for what can't be used. A warning stands below it in words, when there is nothing else to say.
    let (wrong, note) = match wrong {
        Some((Severity::Warning, words)) => (None, note.or(Some(words))),
        Some((Severity::Error, words)) => (Some(words), note),
        None => (None, note),
    };
    Field::around(id, label, focus, code.clone())
        .wrong(wrong)
        .when_some(note, Field::about)
        .when_some(take, Field::end)
}

/// The colours that GPUI Kit's editor takes from its own theme. Without this its active line has another grey than the kit.
pub(crate) fn surface(t: &Theme, kit: &mut KitTheme) {
    let mut look = HighlightTheme::clone(&kit.highlight_theme);
    let (c, none) = (&t.colors, gpui::transparent_black());
    // Opaque: GPUI Kit draws it twice under the line numbers.
    let active = c.surface_code.blend(c.hover);
    look.style = HighlightThemeStyle::default();
    (look.style.editor_background, look.style.editor_gutter_background) = (Some(none), Some(none));
    (look.style.editor_foreground, look.style.editor_active_line) = (Some(c.text), Some(active));
    (look.style.editor_line_number, look.style.editor_active_line_number) = (Some(c.text_subtle), Some(c.text));
    look.style.editor_invisible = Some(c.text_subtle);
    kit.highlight_theme = Arc::new(look);
}

/// A range of bytes of this text that holds whole characters.
fn is_of(at: &Range<usize>, text: &str) -> bool {
    at.start <= at.end && text.is_char_boundary(at.start) && text.is_char_boundary(at.end)
}

/// The same place as GPUI Kit names it.
fn positions(at: &Range<usize>, text: &Rope) -> Range<gpui_kit::component::input::Position> {
    text.offset_to_position(at.start)..text.offset_to_position(at.end)
}
