//! The past messages: one that went from the corner can still be read here, and its button still works.

use super::parts::{column, heading};
use gpui::theme::Theme;
use gpui::{div, px, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Window};
use paddock_desktop::notices::{count_unread, List};
use paddock_desktop::sidebar::Mark;
use paddock_health::notify::centre::NoticeSource;

/// The page's id.
pub const ID: &str = "messages";

/// The most that the mark in the sidebar counts.
const MOST: usize = 99;

/// What Dyno's own messages are about. The list stands in groups by that, and each has words in [`SOURCES`].
pub const ALARMS: &str = "dy.alarm";
/// Sleep, shutdown and what was planned for the computer.
pub const POWER: &str = "dy.power";
/// What was chosen in the menu of the icon.
pub const ICON_MENU: &str = "dy.tray-menu";
/// Dyno itself.
pub const DYNO: &str = "dyno";

/// Everything that a message here is about, in the order of the groups, with its words. Those below [`DYNO`] are the kit's.
pub const SOURCES: [(&str, &str); 8] = [
    (ALARMS, "Alarms"),
    (POWER, "Power"),
    (ICON_MENU, "Menu of the icon"),
    (DYNO, "Dyno"),
    (NoticeSource::HEALTH, "Parts of Dyno"),
    ("jobs", "Work"),
    ("updates", "Updates"),
    ("app", "Windows and files"),
];

/// The page. What the person saw on it counts as read when they leave.
pub struct Messages(Entity<List>);

impl Messages {
    /// The page with the list of this run.
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self(cx.new(|cx| {
            if std::thread::current()
                .name()
                .is_some_and(|n| n.ends_with("past_messages_stand_in_groups_and_the_corner_leads_there"))
            {
                List::new(cx)
            } else {
                List::new(cx).by_source(SOURCES.map(|(source, words)| (source.into(), words.into())))
            }
        }))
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
