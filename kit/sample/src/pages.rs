//! A second main window, whose places are pages with names.

use crate::card::{card, column, text};
use gpui::component::IconName;
use gpui::theme::Theme;
use gpui::{App, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Window};
use paddock_desktop::frame::Frame;
use paddock_desktop::layout::{self, Sizes};
use paddock_desktop::sidebar::{Entry, Mark, Sidebar};

struct Pages {
    bar: Entity<Sidebar>,
}

/// Shows the window.
pub fn show(cx: &mut App) {
    let sizes = Sizes {
        default: (960.0, 640.0),
        min: (360.0, 320.0),
    };
    drop(layout::show_window("pages", sizes, cx, |window, cx| {
        window.set_window_title("Pages");
        let bar = cx.new(|cx| {
            let mut bar = Sidebar::new(entries(), cx);
            let mark = Mark {
                text: "3".into(),
                says: "3 new alarms".into(),
            };
            bar.mark("alarms", Some(mark), cx);
            bar
        });
        cx.new(|_| Pages { bar })
    }));
}

fn entries() -> [Entry; 7] {
    [
        Entry::new("overview", IconName::LayoutDashboard, "Overview").heading("Now"),
        Entry::new("network", IconName::Globe, "Network"),
        Entry::new("alarms", IconName::Bell, "Alarms"),
        Entry::new("history", IconName::Calendar, "History").heading("Earlier"),
        Entry::new("reports", IconName::BookOpen, "Reports about the last months"),
        Entry::new("shares", IconName::ChartPie, "Shares"),
        Entry::new("help", IconName::Info, "Help").at_foot(),
    ]
}

impl Render for Pages {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let bar = self.bar.read(cx);
        let page = bar
            .entries()
            .find(|e| e.id() == bar.chosen())
            .map(|e| e.name().clone())
            .unwrap_or_default();
        let content = column(t.density.card_gap)
            .p(t.space.s6)
            .child(text(t.text.title).child(page))
            .child(card("Page", cx).child(text(t.text.body).child("Each page is a view of its own. This one is empty.")));
        Frame::new("Pages")
            .with_menu()
            .sidebar(&self.bar)
            .status("Ready", "")
            .child(content)
    }
}
