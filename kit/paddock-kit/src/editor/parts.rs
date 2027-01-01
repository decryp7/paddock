//! Which part of a text is what, in the kit's colours.

use super::is_of;
use super::marks::{Mark, Severity};
use crate::theme::Theme;
use gpui::{App, Entity, HighlightStyle, Hsla, UnderlineStyle, px};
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

/// What is drawn on a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ink {
    Part(Kind),
    /// A wavy line. GPUI Kit draws the one of its own marks only where its own highlighter works, and the kit has none.
    Mark(Severity),
}

impl Ink {
    const ALL: [Ink; 8] = [
        Ink::Part(Kind::Keyword),
        Ink::Part(Kind::Name),
        Ink::Part(Kind::Quoted),
        Ink::Part(Kind::Value),
        Ink::Part(Kind::Sign),
        Ink::Part(Kind::Comment),
        Ink::Mark(Severity::Warning),
        // The last one stands over the others.
        Ink::Mark(Severity::Error),
    ];

    fn style(self, t: &Theme) -> HighlightStyle {
        let severity = match self {
            Ink::Part(kind) => return HighlightStyle::color(kind.color(t)),
            Ink::Mark(severity) => severity,
        };
        let line = UnderlineStyle {
            thickness: px(1.0),
            color: Some(severity.color(t)),
            wavy: true,
        };
        HighlightStyle {
            underline: Some(line),
            ..HighlightStyle::default()
        }
    }
}

/// What is drawn in an editor. GPUI Kit moves it with the text while the person types. Each ink is apart, so that another look finds it.
pub(super) struct Painted([(Ink, TextDecorationCollection); 8]);

impl Painted {
    pub(super) fn new(editor: &Entity<EditorState>, cx: &mut App) -> Self {
        editor.update(cx, |state, cx| {
            Self(Ink::ALL.map(|ink| (ink, state.create_decorations_collection(Vec::new(), cx))))
        })
    }

    pub(super) fn parts(&self, text: &str, parts: &[Part], cx: &mut App) {
        let wrong = parts.iter().filter(|part| !is_of(&part.at, text)).count();
        if wrong > 0 {
            log::warn!("{wrong} of {} coloured parts lie outside the text and are left out", parts.len());
        }
        for (ink, drawn) in &self.0 {
            if let Ink::Part(kind) = *ink {
                let mine = parts.iter().filter(|part| part.kind == kind && is_of(&part.at, text));
                draw(*ink, drawn, mine.map(|part| part.at.clone()).collect(), cx);
            }
        }
    }

    pub(super) fn marks(&self, marks: &[Mark], cx: &mut App) {
        for (ink, drawn) in &self.0 {
            if let Ink::Mark(severity) = *ink {
                let mine = marks.iter().filter(|mark| mark.severity == severity);
                draw(*ink, drawn, mine.map(|mark| mark.at.clone()).collect(), cx);
            }
        }
    }

    pub(super) fn clear(&self, cx: &mut App) {
        for (_, drawn) in &self.0 {
            drawn.clear(cx);
        }
    }

    #[cfg(feature = "test-support")]
    pub(super) fn now(&self, cx: &App) -> Vec<Part> {
        let of = |(ink, drawn): &(Ink, TextDecorationCollection)| {
            let at = match ink {
                Ink::Part(kind) => Some((*kind, drawn.get_ranges(cx))),
                Ink::Mark(_) => None,
            };
            at.into_iter()
                .flat_map(|(kind, at)| at.into_iter().map(move |at| Part { at, kind }))
        };
        self.0.iter().flat_map(of).collect()
    }

    /// Another look: the same ranges in its colours.
    pub(super) fn look_again(&self, cx: &mut App) {
        for (ink, drawn) in &self.0 {
            let at = drawn.get_ranges(cx);
            draw(*ink, drawn, at, cx);
        }
    }
}

fn draw(ink: Ink, drawn: &TextDecorationCollection, at: Vec<Range<usize>>, cx: &mut App) {
    let style = ink.style(Theme::get(cx));
    drawn.set(at.into_iter().map(|at| TextDecoration::new(at, style)).collect(), cx);
}
