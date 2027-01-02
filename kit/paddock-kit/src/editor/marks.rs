//! Where something is wrong in a text. GPUI Kit shows the words to the pointer.

use super::{is_of, positions};
use crate::first::First;
use crate::theme::Theme;
use gpui::{App, Entity, Hsla, SharedString};
use gpui_kit::component::highlighter::{Diagnostic, DiagnosticSeverity};
use gpui_kit::component::input::EditorState;
use std::ops::Range;

/// So many are drawn, the errors first. A text with more faults than this is another kind of text.
const MOST: usize = 1000;

/// How bad it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// The text can't be used like this.
    Error,
    /// It can be used, and probably isn't meant like this.
    Warning,
}

impl Severity {
    pub(super) fn color(self, t: &Theme) -> Hsla {
        match self {
            Self::Error => t.colors.danger,
            Self::Warning => t.colors.warning,
        }
    }
}

/// Something that is wrong in a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    /// Where, in bytes of the text.
    pub at: Range<usize>,
    /// How bad it is.
    pub severity: Severity,
    /// What is wrong and what to do.
    pub text: SharedString,
}

/// Takes the marks in place of the earlier ones, and gives back those that count, the worst first.
pub(super) fn show(editor: &Entity<EditorState>, text: &str, mut marks: Vec<Mark>, cx: &mut App) -> First<Mark> {
    let all = marks.len();
    marks.retain(|mark| is_of(&mark.at, text));
    marks.sort_by_key(|mark| (mark.severity, mark.at.start));
    let outside = all - marks.len();
    let marks = First::of(marks, MOST);
    if outside > 0 || marks.shown().len() < marks.all() {
        log::warn!("of {all} marks {} are drawn; {outside} lie outside the text", marks.shown().len());
    }
    editor.update(cx, |state, cx| {
        let rope = state.text().clone();
        // GPUI Kit looks for the mark under the pointer as in a list in the order of the text.
        let mut in_place: Vec<_> = marks.shown().iter().collect();
        in_place.sort_by_key(|mark| mark.at.start);
        let drawn: Vec<_> = in_place
            .into_iter()
            .map(|mark| {
                let severity = match mark.severity {
                    Severity::Error => DiagnosticSeverity::Error,
                    Severity::Warning => DiagnosticSeverity::Warning,
                };
                Diagnostic::new(positions(&mark.at, &rope), plain(&mark.text)).with_severity(severity)
            })
            .collect();
        match state.diagnostics_mut() {
            Some(set) => {
                set.reset(&rope);
                for one in drawn {
                    set.push(one);
                }
            }
            None => log::error!("GPUI Kit's editor has no place for marks"),
        }
        cx.notify();
    });
    marks
}

/// GPUI Kit reads the words as Markdown, where a text from a file could make a link or a heading.
fn plain(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii_punctuation() {
            plain.push('\\');
        }
        plain.push(c);
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::plain;

    #[test]
    fn markdown_in_a_message_is_plain_text() {
        assert_eq!(plain("[here](http://a) ä"), r"\[here\]\(http\:\/\/a\) ä");
    }
}
