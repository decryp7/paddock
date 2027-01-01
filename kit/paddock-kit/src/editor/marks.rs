//! Where something is wrong in a text. GPUI Kit shows the words to the pointer.

use super::{is_of, positions};
use crate::theme::Theme;
use gpui::{App, Entity, Hsla, SharedString};
use gpui_kit::component::highlighter::{Diagnostic, DiagnosticSeverity};
use gpui_kit::component::input::EditorState;
use std::ops::Range;

/// So many are drawn. A text with more faults than this is another kind of text.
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

/// Takes the marks in place of the earlier ones, and gives back those that count, in the order of the text.
pub(super) fn show(editor: &Entity<EditorState>, text: &str, mut marks: Vec<Mark>, cx: &mut App) -> Vec<Mark> {
    let all = marks.len();
    marks.retain(|mark| is_of(&mark.at, text));
    marks.sort_by_key(|mark| mark.at.start);
    let kept = marks.len().min(MOST);
    if kept < all {
        log::warn!(
            "{} of {all} marks are left out: {} lie outside the text",
            all - kept,
            all - marks.len()
        );
    }
    marks.truncate(MOST);
    editor.update(cx, |state, cx| {
        let rope = state.text().clone();
        let drawn: Vec<_> = marks
            .iter()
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

/// The one that is told in words: the first error, else the first warning.
pub(super) fn first(marks: &[Mark]) -> Option<&Mark> {
    marks.iter().min_by_key(|mark| (mark.severity, mark.at.start))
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
    use super::{Mark, Severity, first, plain};

    #[test]
    fn markdown_in_a_message_is_plain_text() {
        assert_eq!(plain("[here](http://a) ä"), r"\[here\]\(http\:\/\/a\) ä");
    }

    #[test]
    fn an_error_is_told_before_a_warning() {
        let mark = |start, severity| Mark {
            at: start..start + 1,
            severity,
            text: "".into(),
        };
        let (early, late, warning) = (mark(4, Severity::Error), mark(9, Severity::Error), mark(1, Severity::Warning));
        assert_eq!(first(&[warning.clone(), late, early.clone()]), Some(&early));
        assert_eq!(first(std::slice::from_ref(&warning)), Some(&warning));
        assert_eq!(first(&[]), None);
    }
}
