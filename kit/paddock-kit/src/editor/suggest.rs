//! What can stand at the cursor. GPUI Kit says when to ask. The question, its answer and the list are the kit's, because GPUI Kit tells nobody
//! that it dropped a question, and its list shows neither that it was cut nor, but for a faint grey, which row is chosen.

use super::{Code, is_of, positions};
use crate::field::sentence;
use crate::first::First;
use crate::font::MONO;
use crate::if_there;
use crate::menu::{At, chosen, place};
use crate::press::Clicks;
use crate::theme::Theme;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Context, InteractiveElement, IntoElement, MouseMoveEvent, ParentElement, Pixels, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Task, WeakEntity, Window, canvas, deferred, div, px, size,
};
use gpui_kit::component::input::{CompletionProvider, EditorState, Rope};
use lsp_types::{CompletionContext, CompletionItem, CompletionResponse, CompletionTextEdit, CompletionTriggerKind, TextEdit};
use std::ops::Range;
use std::rc::Rc;

/// A list that a person reads isn't longer.
const MOST: usize = 200;
/// The height of a row.
const ROW: Pixels = px(26.0);
/// So many rows are seen at once.
const SEEN: f32 = 8.0;
/// The least and the greatest width.
const WIDTH: (Pixels, Pixels) = (px(160.0), px(480.0));

/// For which text suggestions are asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// The whole text.
    pub text: String,
    /// The cursor, in bytes of it.
    pub at: usize,
    /// The person asked with the keys; else they only typed.
    pub by_key: bool,
}

/// Something that can stand at the cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// What the list shows.
    pub label: SharedString,
    /// A few words about it, at the end of its row.
    pub about: Option<SharedString>,
    /// What it takes the place of, in bytes of the text: the word that was begun.
    pub takes: Range<usize>,
    /// What is written there.
    pub text: String,
}

/// What the program answers, or why it can't.
pub type Answer = Result<Vec<Suggestion>, String>;
type Ask = dyn Fn(Asked, &mut App) -> Task<Answer>;

pub(super) struct Provider {
    code: WeakEntity<Code>,
    ask: Rc<Ask>,
}

impl Provider {
    pub(super) fn new(code: WeakEntity<Code>, ask: impl Fn(Asked, &mut App) -> Task<Answer> + 'static) -> Self {
        Self { code, ask: Rc::new(ask) }
    }
}

impl CompletionProvider for Provider {
    /// Only tells that it is time to ask. GPUI Kit's own list stays empty, and so it is never open.
    fn completions(
        &self,
        text: &Rope,
        at: usize,
        why: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<gpui::Result<CompletionResponse>> {
        let asked = Asked {
            text: text.to_string(),
            at,
            by_key: why.trigger_kind == CompletionTriggerKind::INVOKED,
        };
        let (code, ask) = (self.code.clone(), self.ask.clone());
        // The editor is in the middle of its change.
        cx.defer(move |cx| {
            let answer = ask(asked.clone(), cx);
            if_there(code.update(cx, |code, cx| code.asked(asked, answer, cx)));
        });
        Task::ready(Ok(CompletionResponse::Array(Vec::new())))
    }

    fn is_completion_trigger(&self, _: usize, typed: &str, _: &mut App) -> bool {
        // Not for what is deleted, and not for a pasted text of many lines.
        !typed.is_empty() && !typed.contains('\n')
    }
}

/// The one question at a time. It is only given out while the text and the cursor are those it was asked for, so nothing old is shown or
/// written, whoever changed the text.
#[derive(Default)]
pub(super) struct Held(Option<Help>);

impl Held {
    /// The question, its answer or its list.
    pub(super) fn now(&self, editor: &EditorState) -> Option<&Help> {
        self.0.as_ref().filter(|help| help.fits(editor))
    }

    /// As [`Held::now`], to change it.
    pub(super) fn now_mut(&mut self, editor: &EditorState) -> Option<&mut Help> {
        self.0.as_mut().filter(|help| help.fits(editor))
    }

    /// Puts it in place of the one before, which ends. So does a question that is still open.
    pub(super) fn put(&mut self, help: Help) {
        self.0 = Some(help);
    }

    /// Takes it out, if it still fits.
    pub(super) fn take(&mut self, editor: &EditorState) -> Option<Help> {
        self.0.take().filter(|help| help.fits(editor))
    }

    /// Whether one is there that doesn't fit any more.
    pub(super) fn is_old(&self, editor: &EditorState) -> bool {
        self.0.is_some() && self.now(editor).is_none()
    }

    pub(super) fn end(&mut self) {
        self.0 = None;
    }
}

/// What is known for one text and one place of the cursor.
pub(super) struct Help {
    pub(super) asked: Asked,
    pub(super) knows: Knows,
}

pub(super) enum Knows {
    /// Nobody has answered yet.
    Open { _answer: Task<()> },
    /// There is nothing.
    Nothing,
    /// The person can choose.
    List(List),
}

impl Help {
    /// GPUI Kit has a number for the changes of a text, but shows it to nobody. The text itself says it as well, and it is only compared
    /// while there is a question.
    fn fits(&self, editor: &EditorState) -> bool {
        self.asked.at == editor.cursor() && *editor.text() == *self.asked.text
    }

    /// The open list.
    pub(super) fn list(&mut self) -> Option<&mut List> {
        match &mut self.knows {
            Knows::List(list) => Some(list),
            Knows::Open { .. } | Knows::Nothing => None,
        }
    }
}

/// The suggestions, and the row that the keyboard or the pointer is on.
pub(super) struct List {
    pub(super) rows: First<Suggestion>,
    now: usize,
    scroll: ScrollHandle,
}

impl List {
    /// Those that lie in the text. `None`: there is none.
    pub(super) fn new(mut items: Vec<Suggestion>, text: &str) -> Option<Self> {
        let all = items.len();
        items.retain(|item| is_of(&item.takes, text));
        if items.len() < all {
            log::warn!("{} of {all} suggestions are left out: they lie outside the text", all - items.len());
        }
        (!items.is_empty()).then(|| Self {
            rows: First::of(items, MOST),
            now: 0,
            scroll: ScrollHandle::new(),
        })
    }

    /// To the row above or below, and round at the ends.
    pub(super) fn step(&mut self, down: bool) {
        let many = self.rows.shown().len();
        self.now = (self.now + if down { 1 } else { many - 1 }) % many;
        self.scroll.scroll_to_item(self.now);
    }

    /// The chosen one, as GPUI Kit's editor takes it.
    pub(super) fn takes(&self, text: &Rope) -> Option<CompletionItem> {
        let one = self.rows.shown().get(self.now)?;
        let at = positions(&one.takes, text);
        let edit = TextEdit::new(lsp_types::Range::new(at.start, at.end), one.text.clone());
        Some(CompletionItem {
            label: one.label.to_string(),
            text_edit: Some(CompletionTextEdit::Edit(edit)),
            ..CompletionItem::default()
        })
    }
}

/// The open list under the cursor.
pub(super) fn draw(code: &mut Code, cx: &mut Context<Code>) -> Option<AnyElement> {
    code.help.now_mut(code.editor.read(cx))?.list()?;
    let (this, editor) = (cx.weak_entity(), code.editor.clone());
    // Where the cursor is stands fixed only when the editor has its place in this frame.
    let under = canvas(
        move |_, window, cx| {
            let at = caret(editor.read(cx))?;
            // conformance: dropped-error — a text that is gone has no list
            let build = |high: Pixels, cx: &mut App| this.update(cx, |code, cx| rows(code, high, cx)).ok().flatten();
            let mut list = build(ROW * SEEN, cx)?;
            let wants = list.layout_as_root(AvailableSpace::min_size(), window, cx);
            let to = place(At::Under(at), wants, window.viewport_size());
            if to.size.height < wants.height {
                // Without the line below the rows and the padding.
                list = build((to.size.height - (wants.height - ROW * SEEN)).max(ROW), cx)?;
                list.layout_as_root(AvailableSpace::min_size(), window, cx);
            }
            list.prepaint_at(to.origin, window, cx);
            Some(list)
        },
        |_, list, window, cx| {
            if let Some(mut list) = list {
                list.paint(window, cx);
            }
        },
    );
    Some(
        deferred(under.absolute().size_0())
            .with_priority(gpui_kit::base::POPUP_PRIORITY)
            .into_any_element(),
    )
}

/// The line of the cursor in the window.
fn caret(editor: &EditorState) -> Option<Bounds<Pixels>> {
    let caret = editor.prepaint_caret_geometry()?;
    let mut origin = caret.cursor_bounds().origin;
    origin.y += caret.scroll_offset().y;
    Some(Bounds::new(origin, size(px(1.0), caret.line_height())))
}

fn rows(code: &mut Code, high: Pixels, cx: &mut Context<Code>) -> Option<AnyElement> {
    let look = *Theme::get(cx);
    let (c, id) = (look.colors, code.id.clone());
    let list = code.help.now_mut(code.editor.read(cx))?.list()?;
    let words = list.rows.words(cx);
    let row = |(i, one): (usize, &Suggestion)| {
        let label = one.label.clone();
        div()
            .id(("suggestion", i))
            .debug_selector(move || format!("suggestion-{label}"))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(look.space.s3)
            .h(ROW)
            .px(look.space.s3)
            .rounded(look.radius.tag)
            .when(i == list.now, |d| chosen(d, &look))
            .on_mouse_move(cx.listener(move |code, _: &MouseMoveEvent, _, cx| code.points(i, cx)))
            .clicks(
                format!("{} {i}", one.label),
                cx.listener(move |code, _, window, cx| {
                    code.points(i, cx);
                    code.accepts(window, cx);
                }),
            )
            // The name stays, and the words about it get what is left.
            .child(sentence(one.label.clone()).flex_none().max_w_full().truncate())
            .children(
                one.about
                    .clone()
                    .map(|about| sentence(about).min_w(px(0.0)).truncate().text_color(c.text_muted)),
            )
    };
    let all = div()
        .id("suggestions")
        .debug_selector(move || format!("{id}-list"))
        .min_w(WIDTH.0)
        .max_w(WIDTH.1)
        .p(px(4.0))
        .flex()
        .flex_col()
        .occlude()
        .rounded(look.radius.control)
        .border_1()
        .border_color(c.border_strong)
        .bg(look.menu_fill())
        .shadow_lg()
        .text_color(c.text)
        .text_size(look.text.body.size)
        .line_height(look.text.body.line)
        .on_mouse_down_out(cx.listener(|code, _, _, cx| code.unhelp(cx)))
        .child(
            div()
                .id("rows")
                .max_h(high)
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .track_scroll(&list.scroll)
                .font_family(MONO)
                .children(list.rows.shown().iter().enumerate().map(row)),
        )
        .children(words.map(|words| {
            div()
                .px(look.space.s3)
                .pt(look.space.s1)
                .text_size(look.text.label.size)
                .line_height(look.text.label.line)
                .text_color(c.text_muted)
                .child(sentence(words))
        }));
    Some(all.into_any_element())
}

impl Code {
    /// The pointer moved over a row. One that lies where the list opens chooses nothing.
    fn points(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(list) = self.help.now_mut(self.editor.read(cx)).and_then(Help::list)
            && list.now != row
        {
            list.now = row;
            cx.notify();
        }
    }
}
