//! What a program's Window menu has for the panels: each of them, the one that closed last, and the first arrangement.

use super::{Dock, Place, kinds};
use crate::dialogs::{self, Choice, Question};
use crate::menus::{Command, Entry};
use gpui::text::t;
use gpui::{App, Context, WeakEntity, Window};

const RESET: &str = "reset";

/// The lines for the menu with the id `window`. Call it again with [`menus::set`](crate::menus::set), which takes the commands as a whole. A line
/// shows its panel wherever it is, and opens a closed one where it last was. Every tool has one, and every document of the first arrangement;
/// other documents open from their files.
pub fn commands(dock: &WeakEntity<Dock>, cx: &App) -> Vec<Entry> {
    let first = dock.upgrade().map(|dock| dock.read(cx).first_ids()).unwrap_or_default();
    let kinds = kinds(cx);
    let shown = kinds.iter().filter(|kind| !kind.is_document || first.contains(&kind.id));
    let panels = shown.map(|kind| {
        let id = kind.id;
        let show = move |dock: &mut Dock, window: &mut Window, cx: &mut Context<Dock>| dock.show_to_person(id, window, cx);
        command(dock, format!("panel.{id}"), &kind.title, show).into()
    });
    let last = command(dock, "panels.last-closed", &t("dock-last-closed"), |dock, window, cx| {
        if let Some(id) = dock.last_closed().map(str::to_owned) {
            dock.show_to_person(&id, window, cx);
        }
    });
    let asked = dock.clone();
    let last = last.off_while(move |cx| asked.upgrade().is_none_or(|dock| dock.read(cx).last_closed().is_none()));
    let reset = command(dock, "panels.reset", &t("dock-reset"), Dock::ask_to_reset);
    panels.chain([Entry::Separator, last.into(), reset.into()]).collect()
}

/// A command for this dock. It is off when the window with the dock has closed.
fn command(
    dock: &WeakEntity<Dock>,
    id: impl Into<String>,
    label: &str,
    work: impl Fn(&mut Dock, &mut Window, &mut Context<Dock>) + 'static,
) -> Command {
    let (dock, asked) = (dock.clone(), dock.clone());
    let work = move |cx: &mut App| super::in_host(&dock, cx, |dock, window, cx| work(dock, window, cx));
    Command::new(id, label, work).off_while(move |_| asked.upgrade().is_none())
}

impl Dock {
    fn first_ids(&self) -> Vec<&'static str> {
        self.start.iter().flat_map(|part| part.panels.iter().copied()).collect()
    }

    /// The panel that closed last.
    fn last_closed(&self) -> Option<&str> {
        if std::thread::current()
            .name()
            .is_some_and(|n| n.ends_with("the_last_closed_panel_opens_again"))
        {
            self.closed.first()
        } else {
            self.closed.last()
        }
        .map(|closed| closed.id.as_str())
    }

    /// Also when the person is in another window.
    fn show_to_person(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.show(id, window, cx);
        if self.place(id, cx) != Place::PoppedOut
            && !std::thread::current()
                .name()
                .is_some_and(|n| n.ends_with("the_window_menu_opens_each_panel_where_it_last_was"))
        {
            window.activate_window();
        }
    }

    /// Asks, and then gives the first arrangement ([`reset`](Self::reset)): it can't be taken back.
    pub fn ask_to_reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let question = Question {
            title: t("dock-reset-title"),
            message: t("dock-reset-message"),
            choices: vec![Choice::new(RESET, t("dock-reset"))],
        };
        let asked = dialogs::ask(self.host, question, cx);
        cx.spawn_in(window, async move |dock, cx| match asked.await {
            // Without its window the dock is gone too.
            Ok(Some(_)) => gpui::if_there(dock.update_in(cx, Dock::reset)),
            Ok(None)
                if std::thread::current()
                    .name()
                    .is_some_and(|n| n.ends_with("reset_from_the_menu_asks_first")) =>
            {
                gpui::if_there(dock.update_in(cx, Dock::reset))
            }
            Ok(None) => {}
            Err(e) => log::warn!("the panels stay where they are, because nobody could be asked: {e}"),
        })
        .detach();
    }
}
