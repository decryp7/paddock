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
use crate::field::{Field, sentence};
use crate::first::First;
use crate::number::Region;
use crate::text::t;
use crate::theme::Theme;
use crate::{if_there, keys};
use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement, Keystroke,
    ParentElement, Render, SharedString, Styled, Subscription, Task, Window, div, px,
};
use gpui_kit::component::highlighter::{HighlightTheme, HighlightThemeStyle};
use gpui_kit::component::input::{Editor, EditorState, GutterStyle, InputEvent, Rope, RopeExt};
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
pub use suggest::{Answer, Asked, Suggestion};
use suggest::{Help, Knows, List};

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
    /// What is wrong, in words, for the text that the person sees.
    wrong: Option<(Severity, SharedString)>,
    painted: parts::Painted,
    suggests: bool,
    help: Option<Help>,
    /// Why the program had no suggestions the last time. It stays until an answer comes.
    failed: Option<SharedString>,
    /// The next change is the program's, and it knows of it.
    quiet: bool,
    _hears: [Subscription; 4],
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
            cx.observe_in(&editor, window, Self::looks),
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
            wrong: None,
            painted,
            suggests: false,
            help: None,
            failed: None,
            quiet: false,
            _hears: hears,
        }
    }

    /// Where the choices at the cursor come from. It is asked at each text that is typed, and with Ctrl and Space. Look them up on another
    /// thread when that isn't done in an instant. With another text or another place of the cursor the question ends, and its task is dropped.
    pub fn suggests(mut self, ask: impl Fn(Asked, &mut App) -> Task<Answer> + 'static, cx: &mut Context<Self>) -> Self {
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

    /// The text can be read, selected and copied, and not changed. Undo ends here, and begins anew when the text can be changed again: this is
    /// for a text that isn't the person's to change, not for the moment of a save.
    pub fn read_only(&mut self, read_only: bool, cx: &mut Context<Self>) {
        self.read_only = read_only;
        if read_only {
            self.help = None;
        }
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

    /// A text from outside, such as the file's after another program changed it. What the person typed is never lost to it: what the program
    /// doesn't have yet stays, and undo brings back the rest. For another file make another `Code`, or undo leads into the one before.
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
        self.given = self.form.fits(text);
        // While the person types on, the save that ends now says nothing about the text that came meanwhile.
        if self.text(cx) == self.given {
            self.other = None;
        }
        cx.notify();
    }

    /// The text from outside that waits because the person had typed something.
    pub fn other(&self) -> Option<&str> {
        self.other.as_deref()
    }

    /// Takes the text from outside. Undo brings back what the person had typed, unless the text is read-only.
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
            let marks = marks::show(&self.editor, text, marks, cx);
            self.painted.marks(marks.shown(), cx);
            self.wrong = self.words(&marks, cx);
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

    /// Undo leads back to the earlier text, and nobody is told. The cursor and what is in sight stay where they are.
    fn show(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.clear(cx);
        self.painted.clear(cx);
        self.editor.update(cx, |state, cx| {
            let (at, sight) = (state.text().offset_to_position(state.cursor()), state.scroll_offset());
            state.replace_all(text.to_owned(), window, cx);
            let at = state.text().position_to_offset(&at);
            state.set_selected_range(at..at, cx);
            state.set_scroll_offset(sight, cx);
        });
        self.quiet = true;
    }

    /// What was said of the earlier text.
    fn clear(&mut self, cx: &mut Context<Self>) {
        self.wrong = None;
        self.painted.marks(&[], cx);
        // A question for the new text may be open already.
        if self
            .help
            .as_ref()
            .is_some_and(|help| *self.editor.read(cx).text() != *help.asked.text)
        {
            self.help = None;
        }
        cx.notify();
    }

    fn hears(&mut self, _: &Entity<EditorState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            // An observer isn't told of it: GPUI says it while it draws.
            InputEvent::Blur => self.unhelp(cx),
            InputEvent::Change if std::mem::take(&mut self.quiet) => {}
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

    /// Something changed in the editor. What is known of the suggestions holds only where the cursor was.
    fn looks(&mut self, editor: Entity<EditorState>, _: &mut Window, cx: &mut Context<Self>) {
        if self.help.as_ref().is_some_and(|help| help.asked.at != editor.read(cx).cursor()) {
            self.unhelp(cx);
        }
    }

    /// Ends the question or its list.
    fn unhelp(&mut self, cx: &mut Context<Self>) {
        self.help = None;
        cx.notify();
    }

    /// For every way in that has no guard of its own: dictation, an input method when its word is finished, a suggestion. Undo ends here,
    /// because it would bring the line break back.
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
        let list = self.help.as_mut().and_then(Help::list);
        match key.key.as_str() {
            way @ ("up" | "down") if none && let Some(list) = list => {
                list.step(way == "down");
                cx.notify();
                true
            }
            "enter" if none && self.form == Form::Lines => self.accepts(window, cx),
            // It closes the list and nothing else. An open question ends, and the key goes on.
            "escape" if none && self.help.is_some() => {
                let closes = self.help.as_mut().and_then(Help::list).is_some();
                self.unhelp(cx);
                closes
            }
            "space" if self.suggests && held.control && !(held.alt || held.platform || held.shift || held.function) => {
                self.asks(window, cx);
                true
            }
            // GPUI Kit's editor makes a new line of it, also of a plain one that it only tells of: the key goes on and types its character.
            "enter" if self.form == Form::Line => {
                if !self.accepts(window, cx) {
                    cx.emit(Sent);
                }
                true
            }
            // In one line Tab goes on to the next field, and doesn't move the text to the right.
            "tab" if self.form == Form::Line && only_shift => {
                match (none && self.accepts(window, cx), held.shift) {
                    (true, _) => {}
                    (false, false) => window.focus_next(cx),
                    (false, true) => window.focus_prev(cx),
                }
                true
            }
            _ => false,
        }
    }

    /// The chosen suggestion is written. `false`: no list is open.
    fn accepts(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(one) = self.help.as_mut().and_then(Help::list).and_then(|list| {
            let text = self.editor.read(cx).text();
            list.takes(text)
        }) else {
            return false;
        };
        self.unhelp(cx);
        // The place is in the suggestion; the other one is for those that have none.
        self.editor.update(cx, |state, cx| state.insert_completion(&one, 0..0, window, cx));
        true
    }

    /// The person asks for suggestions with the keys, so they are told also when there are none.
    fn asks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.help.as_mut().and_then(Help::list).is_none() {
            self.editor.update(cx, |state, cx| state.show_completions(window, cx));
        }
    }

    /// The program was asked. An earlier question ends: nobody waits for its answer any more.
    fn asked(&mut self, asked: Asked, answer: Task<Answer>, cx: &mut Context<Self>) {
        let _answer = cx.spawn(async move |code, cx| {
            let answer = answer.await;
            if_there(code.update(cx, |code, cx| code.answered(answer, cx)));
        });
        self.help = Some(Help {
            asked,
            knows: Knows::Open { _answer },
        });
        cx.notify();
    }

    /// The open question has its answer. It comes only while the text and the cursor are those of the question.
    fn answered(&mut self, answer: Answer, cx: &mut Context<Self>) {
        let Some(help) = self.help.take() else { return };
        self.failed = None;
        match answer.map(|items| List::new(items, &help.asked.text)) {
            Ok(Some(list)) => {
                self.help = Some(Help {
                    knows: Knows::List(list),
                    ..help
                })
            }
            Ok(None) if help.asked.by_key => {
                self.help = Some(Help {
                    knows: Knows::Nothing,
                    ..help
                })
            }
            Ok(None) => {}
            Err(why) => {
                log::warn!("the text {} gets no suggestions: {why}", self.id);
                self.failed = Some(why.into());
            }
        }
        cx.notify();
    }

    /// The first error in words, else the first warning, with its line where there are several.
    fn words(&self, marks: &First<Mark>, cx: &App) -> Option<(Severity, SharedString)> {
        let first = marks.shown().first()?;
        let mut words = first.text.to_string();
        if self.form == Form::Lines {
            let line = self.editor.read(cx).text().offset_to_position(first.at.start).line + 1;
            words = t("editor-at-line").replace("{line}", &line.to_string()).replace("{text}", &words);
        }
        if marks.all() > 1 {
            let more = Region::get(cx).number((marks.all() - 1) as f64, 0);
            words = t("editor-more").replace("{count}", &more).replace("{text}", &words);
        }
        Some((first.severity, words.into()))
    }

    /// That another text waits.
    fn waits(&self) -> Option<SharedString> {
        self.other.as_ref().map(|_| t("editor-other"))
    }

    /// What there is to say about the suggestions, where the person can't see it from the list.
    fn note(&self) -> Option<SharedString> {
        match &self.help {
            Some(Help {
                asked: Asked { by_key: true, .. },
                knows: Knows::Open { .. },
            }) => Some(t("editor-looks")),
            Some(Help { knows: Knows::Nothing, .. }) => Some(t("editor-nothing")),
            _ => {
                let why = self.failed.as_ref()?;
                Some(t("editor-no-answer").replace("{why}", why).into())
            }
        }
    }

    /// The button that takes the other text.
    fn take_button(&self, cx: &Context<Self>) -> Option<Button> {
        // Without undo nothing would bring back what was typed.
        if self.other.is_none() || self.read_only {
            return None;
        }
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
        self.waits().or_else(|| self.note())
    }

    /// What it says about the marks.
    pub fn says_wrong(&self) -> Option<SharedString> {
        self.wrong.as_ref().map(|(_, words)| words.clone())
    }

    /// What the open list offers, and how many there are.
    pub fn offers(&self) -> Option<(Vec<SharedString>, usize)> {
        match &self.help.as_ref()?.knows {
            Knows::List(list) => Some((list.rows.shown().iter().map(|one| one.label.clone()).collect(), list.rows.all())),
            Knows::Open { .. } | Knows::Nothing => None,
        }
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
            let list = suggest::draw(self, cx);
            return text.h(t.text.body.line).ml(-t.space.s1).child(self.control(cx)).children(list);
        }
        let wrong = self.wrong.clone().map(|(severity, words)| {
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
                .child(sentence(words).min_w(px(0.0)).line_clamp(3))
        });
        let note = self.waits().or_else(|| self.note()).map(|words| {
            let id = self.id.clone();
            div()
                .debug_selector(move || format!("{id}-note"))
                .flex()
                .items_center()
                .gap(t.space.s2)
                .text_color(t.colors.text_muted)
                .child(sentence(words).flex_1().min_w(px(0.0)).line_clamp(3))
                .children(self.take_button(cx))
        });
        let list = suggest::draw(self, cx);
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
            .child(text.flex_1().min_h(px(0.0)).child(self.control(cx)).children(list))
            .children(below)
    }
}

/// One line of it as a field of a form, with what is wrong with it below.
pub fn field(code: &Entity<Code>, label: impl Into<SharedString>, cx: &mut App) -> Field {
    let (id, wrong) = (code.read(cx).id.clone(), code.read(cx).wrong.clone());
    let (waits, note) = (code.read(cx).waits(), code.read(cx).note());
    let take = code.update(cx, |code, cx| code.take_button(cx));
    let focus = code.focus_handle(cx);
    // A field is red only for what can't be used. A warning stands below it in words.
    let (wrong, note) = match wrong {
        Some((Severity::Warning, words)) => (None, Some(words)),
        Some((Severity::Error, words)) => (Some(words), note),
        None => (None, note),
    };
    Field::around(id, label, focus, code.clone())
        .when_some(waits, Field::also)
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
