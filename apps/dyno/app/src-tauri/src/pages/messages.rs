//! The past messages: one that went from the corner can still be read here, and its button still works.

use super::parts::{column, heading};
use gpui::theme::Theme;
use gpui::{div, px, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Window};
use paddock_desktop::notices::{count_unread, List};
use paddock_desktop::sidebar::Mark;

/// The page's id.
pub const ID: &str = "messages";

/// The most that the mark in the sidebar counts.
const MOST: usize = 99;

/// The page. What the person saw on it counts as read when they leave.
pub struct Messages(Entity<List>);

impl Messages {
    /// The page with the list of this run.
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self(cx.new(List::new))
    }
}

/// How many are unread, for the page's line in the sidebar.
pub fn mark(cx: &gpui::App) -> Option<Mark> {
    says(count_unread(cx))
}

fn says(unread: usize) -> Option<Mark> {
    let text = match unread {
        0 => return None,
        more if more > MOST => format!("{MOST}+"),
        some => some.to_string(),
    };
    let says = if unread == 1 {
        "1 unread message".into()
    } else {
        format!("{text} unread messages")
    };
    Some(Mark {
        text: text.into(),
        says: says.into(),
    })
}

impl Render for Messages {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        column(t.space.s3)
            .size_full()
            .p(t.space.s4)
            .child(heading("Past messages", "What Dyno told you, also in earlier runs.", cx))
            .child(div().flex_1().min_h(px(0.0)).child(self.0.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mark_counts_what_is_unread() {
        let words = |n| says(n).map(|m| (m.text.to_string(), m.says.to_string()));
        let two = |a: &str, b: &str| Some((a.to_owned(), b.to_owned()));
        assert_eq!(words(0), None);
        assert_eq!(words(1), two("1", "1 unread message"));
        assert_eq!(words(99), two("99", "99 unread messages"));
        assert_eq!(words(100), two("99+", "99+ unread messages"));
    }
}
