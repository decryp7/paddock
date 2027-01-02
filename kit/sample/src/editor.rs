//! The page with the editor: a file with settings in an invented form, and one line that adds a setting to it. The sample reads the text at each
//! change and tells the kit what is what in it, and what is wrong.

use crate::card::{column, row, text};
use gpui::button::{Button, Kind as Press};
use gpui::editor::{Changed, Code, Mark, Part, PartKind, Sent, Severity, Suggestion, field};
use gpui::theme::Theme;
use gpui::{AppContext, Context, Entity, FontWeight, IntoElement, ParentElement, Render, Styled, Task, Window, div, px};
use std::ops::Range;

/// The settings that the file can have, with a few words about each.
const KNOWN: [(&str, &str); 4] = [
    ("interval", "seconds between two readings"),
    ("level", "debug, info or warn"),
    ("name", "in quotes"),
    ("readers", "how many read at once"),
];
/// More readers than this only wait for each other.
const MANY: u32 = 64;
const FILE: &str = "\
# What the sample measures. Everything here is invented.
name = \"Studio\"
interval = 5
level = info
readers = 200
colour = blue
";

/// The page with the editor.
pub struct Editor {
    file: Entity<Code>,
    line: Entity<Code>,
}

impl Editor {
    /// The page with its first text.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let file = cx.new(|cx| Code::lines("config", FILE, window, cx));
        let suggest = |asked: gpui::editor::Asked, _: &mut gpui::App| Task::ready(Ok(suggestions(&asked.text, asked.at)));
        let line = cx.new(|cx| {
            Code::line("new-setting", "", window, cx)
                .suggests(suggest, cx)
                .example("level = warn", window, cx)
        });
        for code in [&file, &line] {
            cx.subscribe(code, |_, code, _: &Changed, cx| look(&code, cx)).detach();
            look(code, cx);
        }
        cx.subscribe_in(&line, window, |page, _, _: &Sent, window, cx| page.add(window, cx))
            .detach();
        Self { file, line }
    }

    /// Puts the line at the end of the file, when nothing is wrong in it.
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let new = self.line.read(cx).text(cx);
        if !may_add(&new) {
            return;
        }
        let mut all = self.file.read(cx).text(cx);
        if !all.is_empty() && !all.ends_with('\n') {
            all.push('\n');
        }
        all.push_str(new.trim());
        all.push('\n');
        for (code, text) in [(&self.file, all.as_str()), (&self.line, "")] {
            // The page takes every change at once, so no text of the person waits here.
            let _shown = code.update(cx, |code, cx| code.set(text, window, cx));
            look(code, cx);
        }
    }
}

/// Reads the text and says what is what in it. The page has taken it with that.
fn look(code: &Entity<Code>, cx: &mut Context<Editor>) {
    code.update(cx, |code, cx| {
        let text = code.text(cx);
        let (parts, marks) = read(&text);
        // Nobody types between these lines: both are of the text that is shown.
        code.paint(&text, &parts, cx);
        code.mark(&text, marks, cx);
        code.has(&text, cx);
    });
}

fn may_add(line: &str) -> bool {
    !line.trim().is_empty() && read(line).1.iter().all(|mark| mark.severity != Severity::Error)
}

/// The settings whose name begins with the word at the cursor.
fn suggestions(text: &str, at: usize) -> Vec<Suggestion> {
    let before = text.get(..at).unwrap_or_default();
    let begun = before.trim_start();
    if begun.contains(['=', ' ', '#']) {
        return Vec::new();
    }
    let suggestion = |(name, about): &(&'static str, &'static str)| Suggestion {
        label: (*name).into(),
        about: Some((*about).into()),
        takes: at - begun.len()..at,
        text: format!("{name} = "),
    };
    KNOWN.iter().filter(|(name, _)| name.starts_with(begun)).map(suggestion).collect()
}

/// What each part of the text is, and what is wrong in it. Each line is empty, a comment or `name = value`.
fn read(text: &str) -> (Vec<Part>, Vec<Mark>) {
    let (mut parts, mut marks, mut start) = (Vec::new(), Vec::new(), 0);
    for line in text.split_inclusive('\n') {
        let begin = start;
        start += line.len();
        let whole = within(line, 0..line.len(), begin);
        let mut part = |at: Range<usize>, kind| parts.push(Part { at, kind });
        let mut mark = |at, severity, text: String| {
            marks.push(Mark {
                at,
                severity,
                text: text.into(),
            })
        };
        if whole.is_empty() {
            continue;
        }
        if text[whole.clone()].starts_with('#') {
            part(whole, PartKind::Comment);
            continue;
        }
        let Some(sign) = line.find('=') else {
            mark(whole, Severity::Error, "Write it as name = value.".into());
            continue;
        };
        let (name, value) = (within(line, 0..sign, begin), within(line, sign + 1..line.len(), begin));
        let (key, chosen) = (&text[name.clone()], &text[value.clone()]);
        if name.is_empty() || value.is_empty() {
            mark(whole, Severity::Error, "Write it as name = value.".into());
        } else if !KNOWN.iter().any(|(known, _)| *known == key) {
            let known = KNOWN.map(|(known, _)| known).join(", ");
            mark(
                name.clone(),
                Severity::Error,
                format!("There is no setting \"{key}\". Use one of these: {known}."),
            );
        } else if key == "readers" && chosen.parse::<u32>().is_ok_and(|n| n > MANY) {
            mark(
                value.clone(),
                Severity::Warning,
                format!("More than {MANY} readers wait for each other."),
            );
        }
        let kind = match chosen {
            quoted if quoted.starts_with('"') => PartKind::Quoted,
            number if number.parse::<f64>().is_ok() => PartKind::Value,
            _ => PartKind::Keyword,
        };
        part(name, PartKind::Name);
        part(begin + sign..begin + sign + 1, PartKind::Sign);
        part(value, kind);
    }
    (parts, marks)
}

/// Where the words in this range of a line stand in the text, without the spaces around them.
fn within(line: &str, at: Range<usize>, begin: usize) -> Range<usize> {
    let words = &line[at.clone()];
    let first = begin + at.start + words.len() - words.trim_start().len();
    first..first + words.trim().len()
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let title = |words: &'static str| text(t.text.subtitle).font_weight(FontWeight::SEMIBOLD).child(words);
        let off = !may_add(&self.line.read(cx).text(cx));
        let add = Button::new("add-setting", Press::Ordinary, "Add setting")
            .off(off)
            .on_click(cx.listener(|page, _, window, cx| page.add(window, cx)));
        column(t.space.s3)
            .size_full()
            .p(t.space.s6)
            .bg(t.colors.bg)
            .text_color(t.colors.text)
            .child(title("Settings file"))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .border_1()
                    .border_color(t.colors.hairline)
                    .child(self.file.clone()),
            )
            .child(field(&self.line, "New setting", cx).on(t.colors.bg))
            .child(row(t.space.s2).child(add))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_line_is_read_by_itself() {
        let (parts, marks) = read(FILE);
        let of = |kind| {
            let of_it = parts.iter().filter(|p| p.kind == kind);
            of_it.map(|p| &FILE[p.at.clone()]).collect::<Vec<_>>()
        };
        assert_eq!(of(PartKind::Name), ["name", "interval", "level", "readers", "colour"]);
        assert_eq!(of(PartKind::Quoted), ["\"Studio\""]);
        assert_eq!(of(PartKind::Value), ["5", "200"]);
        assert_eq!(of(PartKind::Keyword), ["info", "blue"]);
        let wrong: Vec<_> = marks.iter().map(|m| (&FILE[m.at.clone()], m.severity)).collect();
        assert_eq!(wrong, [("200", Severity::Warning), ("colour", Severity::Error)]);
    }

    #[test]
    fn a_line_that_is_no_setting_is_an_error() {
        for line in ["level", "level =", "= 5", "  = ", " \t"] {
            assert!(!may_add(line), "{line}");
        }
        for line in ["  level = warn ", "readers=200", "# ä"] {
            assert!(may_add(line), "{line}");
        }
    }

    #[test]
    fn a_name_that_was_begun_is_suggested() {
        let labels = |text: &str| {
            suggestions(text, text.len())
                .iter()
                .map(|s| s.label.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(labels("  le"), ["level"]);
        assert_eq!(labels("").len(), KNOWN.len());
        assert!(labels("level = ").is_empty() && labels("x").is_empty());
        assert_eq!(suggestions("  le", 4)[0].takes, 2..4);
    }
}
