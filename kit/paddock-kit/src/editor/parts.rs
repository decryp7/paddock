//! Which part of a text is what, in the kit's colours.

use super::is_of;
use crate::theme::Theme;
use gpui::{App, Entity, HighlightStyle, Hsla};
use gpui_kit::component::input::{EditorState, TextDecoration, TextDecorationCollection};
use std::ops::Range;

/// What a part of a text is. What is none of them has the colour of ordinary text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A word of the language itself: `and`, `where`.
    Keyword,
    /// The name of something: a field, a key.
    Name,
    /// A text in quotes.
    Quoted,
    /// A number, a date, `true`.
    Value,
    /// A bracket, an operator.
    Sign,
    /// What only people read.
    Comment,
}

impl Kind {
    /// All of them.
    pub const ALL: [Kind; 6] = [Kind::Keyword, Kind::Name, Kind::Quoted, Kind::Value, Kind::Sign, Kind::Comment];

    /// Its colour. Each can be read on a card and on the surface of code.
    pub fn color(self, t: &Theme) -> Hsla {
        let c = &t.colors;
        match self {
            Kind::Keyword => c.chart_5,
            Kind::Name => c.info,
            Kind::Quoted => c.success,
            Kind::Value => c.warning,
            Kind::Sign | Kind::Comment => c.text_muted,
        }
    }
}

/// A part of a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// Where, in bytes of the text.
    pub at: Range<usize>,
    /// What it is.
    pub kind: Kind,
}

/// The colours in an editor. GPUI Kit moves them with the text while the person types; each kind is apart, so that another look finds them.
pub(super) struct Painted([(Kind, TextDecorationCollection); 6]);

impl Painted {
    pub(super) fn new(editor: &Entity<EditorState>, cx: &mut App) -> Self {
        editor.update(cx, |state, cx| {
            Self(Kind::ALL.map(|kind| (kind, state.create_decorations_collection(Vec::new(), cx))))
        })
    }

    pub(super) fn set(&self, text: &str, parts: &[Part], cx: &mut App) {
        let wrong = parts.iter().filter(|part| !is_of(&part.at, text)).count();
        if wrong > 0 {
            log::warn!("{wrong} of {} coloured parts lie outside the text and are left out", parts.len());
        }
        for (kind, drawn) in &self.0 {
            let mine = parts.iter().filter(|part| part.kind == *kind && is_of(&part.at, text));
            draw(*kind, drawn, mine.map(|part| part.at.clone()).collect(), cx);
        }
    }

    pub(super) fn clear(&self, cx: &mut App) {
        for (_, drawn) in &self.0 {
            drawn.clear(cx);
        }
    }

    #[cfg(feature = "test-support")]
    pub(super) fn now(&self, cx: &App) -> Vec<Part> {
        let of = |(kind, drawn): &(Kind, TextDecorationCollection)| {
            let kind = *kind;
            drawn.get_ranges(cx).into_iter().map(move |at| Part { at, kind })
        };
        self.0.iter().flat_map(of).collect()
    }

    /// Another look: the same parts in its colours.
    pub(super) fn look_again(&self, cx: &mut App) {
        for (kind, drawn) in &self.0 {
            let at = drawn.get_ranges(cx);
            draw(*kind, drawn, at, cx);
        }
    }
}

fn draw(kind: Kind, drawn: &TextDecorationCollection, at: Vec<Range<usize>>, cx: &mut App) {
    let style = HighlightStyle::color(kind.color(Theme::get(cx)));
    drawn.set(at.into_iter().map(|at| TextDecoration::new(at, style)).collect(), cx);
}
