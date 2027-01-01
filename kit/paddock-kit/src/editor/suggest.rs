//! What can stand at the cursor. The program is asked; GPUI Kit drops an answer when the text, the cursor or the keyboard is elsewhere by
//! then, and the next question ends the wait for the one before.

use super::{Code, is_of, positions};
use crate::if_there;
use gpui::{App, AsyncApp, SharedString, Task, WeakEntity, Window};
use gpui_kit::component::input::{CompletionProvider, Rope};
use lsp_types::{CompletionContext, CompletionItem, CompletionResponse, CompletionTextEdit, CompletionTriggerKind, TextEdit};
use std::ops::Range;
use std::rc::Rc;

/// A list that a person reads isn't longer. They type on, and it gets shorter.
const MOST: usize = 200;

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

type Ask = dyn Fn(Asked, &mut App) -> Task<Result<Vec<Suggestion>, String>>;

pub(super) struct Provider {
    code: WeakEntity<Code>,
    ask: Rc<Ask>,
}

impl Provider {
    pub(super) fn new(code: WeakEntity<Code>, ask: impl Fn(Asked, &mut App) -> Task<Result<Vec<Suggestion>, String>> + 'static) -> Self {
        Self { code, ask: Rc::new(ask) }
    }
}

impl CompletionProvider for Provider {
    fn completions(
        &self,
        text: &Rope,
        at: usize,
        why: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<gpui::Result<CompletionResponse>> {
        let by_key = why.trigger_kind == CompletionTriggerKind::INVOKED;
        let (rope, text, code) = (text.clone(), text.to_string(), self.code.clone());
        let answer = (self.ask)(
            Asked {
                text: text.clone(),
                at,
                by_key,
            },
            cx,
        );
        cx.spawn(async move |cx: &mut AsyncApp| {
            let answer = answer.await;
            // The editor itself makes an empty list of a failure, so it is said here.
            let count = answer.as_ref().map(Vec::len).map_err(String::as_str);
            if_there(code.update(cx, |code, cx| code.answered(by_key, at, count, cx)));
            // conformance: dropped-error — `answered` has just told the person why; the list itself is then empty.
            let items = answer.unwrap_or_default();
            Ok(CompletionResponse::Array(rows(items, &text, &rope)))
        })
    }

    fn is_completion_trigger(&self, _: usize, typed: &str, _: &mut App) -> bool {
        // Not for what is deleted, and not for a pasted text of many lines.
        !typed.is_empty() && !typed.contains('\n')
    }
}

/// The rows of GPUI Kit's list.
fn rows(items: Vec<Suggestion>, text: &str, rope: &Rope) -> Vec<CompletionItem> {
    let all = items.len();
    let rows: Vec<_> = items.into_iter().filter(|item| is_of(&item.takes, text)).take(MOST).collect();
    if rows.len() < all {
        log::warn!(
            "{} of {all} suggestions are left out: the list has room for {MOST}, and each must lie in the text",
            all - rows.len()
        );
    }
    rows.into_iter()
        .map(|item| {
            let at = positions(&item.takes, rope);
            let edit = TextEdit::new(lsp_types::Range::new(at.start, at.end), item.text);
            CompletionItem {
                label: item.label.into(),
                detail: item.about.map(Into::into),
                text_edit: Some(CompletionTextEdit::Edit(edit)),
                ..CompletionItem::default()
            }
        })
        .collect()
}
