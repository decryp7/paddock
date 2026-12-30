//! The main window: its frame, its places and the dialogs that it asks with.

use crate::card::{card, column, row, text};
use crate::opened::Opened;
use crate::{NAME, Page, Tables, Workbench};
use gpui::button::{Button, Kind};
use gpui::component::IconName;
use gpui::component::input::{Input, InputState};
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, SharedString, Styled, Window, div};
use paddock_desktop::dialogs::{Choice, Question, ask, form};
use paddock_desktop::frame::{Activity, Frame};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Parts,
    Tables,
    Workbench,
    Dialogs,
    Notices,
}

/// The main window.
pub struct Main {
    page: Entity<Page>,
    tables: Entity<Tables>,
    workbench: Entity<Workbench>,
    place: Place,
    /// What the last dialog came to.
    said: SharedString,
}

impl Main {
    /// The main window as it starts, with the first page.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Opened>(|main, cx| {
            main.said = Opened::text(cx);
            cx.notify();
        })
        .detach();
        Self {
            page: cx.new(|cx| Page::new(window, cx)),
            tables: cx.new(Tables::new),
            workbench: cx.new(|cx| Workbench::new(window, cx)),
            place: Place::Parts,
            said: Opened::text(cx),
        }
    }

    fn place(&self, place: Place, cx: &Context<Self>) -> Activity {
        let (id, icon, name) = match place {
            Place::Parts => ("parts", IconName::Palette, "Parts"),
            Place::Tables => ("tables", IconName::LayoutDashboard, "Tables"),
            Place::Workbench => ("workbench", IconName::PanelLeft, "Workbench"),
            Place::Dialogs => ("dialogs", IconName::Inbox, "Dialogs"),
            Place::Notices => ("notices", IconName::Bell, "Messages"),
        };
        let go = cx.listener(move |main, _, _, cx| {
            main.place = place;
            cx.notify();
        });
        Activity::new(id, icon, name, go).chosen(self.place == place)
    }

    fn delete(&mut self, window: &Window, cx: &mut Context<Self>) {
        let question = Question {
            title: "Delete notes.md?".into(),
            message: "The file goes to the trash. You can take it back from there.".into(),
            choices: vec![Choice::new("delete", "Delete file").destroys()],
        };
        let answer = ask(window.window_handle(), question, cx);
        self.wait(cx, async move |_| {
            Ok(match answer.await? {
                Some(_) => "Deleted notes.md".into(),
                None => "Nothing was deleted".into(),
            })
        });
    }

    fn rename(&mut self, window: &Window, cx: &mut Context<Self>) {
        let named = form(window.window_handle(), "Rename notes.md", "Rename file", cx, |window, cx| {
            let field = cx.new(|cx| InputState::new(window, cx).placeholder("New name"));
            field.update(cx, |field, cx| field.focus(window, cx));
            cx.new(|_| Name(field))
        });
        self.wait(cx, async move |cx| {
            let Some(view) = named.await? else {
                return Ok("Nothing was renamed".into());
            };
            let name = cx.update(|cx| view.read(cx).0.read(cx).value().to_string());
            Ok(format!("Renamed notes.md to {name}").into())
        });
    }

    /// Shows in the status bar what a dialog came to.
    fn wait(
        &self,
        cx: &Context<Self>,
        dialog: impl AsyncFnOnce(&mut gpui::AsyncApp) -> Result<SharedString, paddock_desktop::dialogs::NotAsked> + 'static,
    ) {
        cx.spawn(async move |main, cx| {
            let said = dialog(cx).await.unwrap_or_else(|e| e.to_string().into());
            // The main window may be closed by now.
            let _ = main.update(cx, |main, cx| {
                main.said = said;
                cx.notify();
            });
        })
        .detach();
    }

    fn dialogs(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let hint = "Each question is a window of its own. This window waits for it, and others don't.";
        let buttons = row(t.space.s2)
            .child(Button::new("rename", Kind::Ordinary, "Rename file...").on_click(cx.listener(|m, _, w, cx| m.rename(w, cx))))
            .child(Button::new("delete-file", Kind::Danger, "Delete file...").on_click(cx.listener(|m, _, w, cx| m.delete(w, cx))));
        column(t.density.card_gap)
            .p(t.space.s6)
            .child(card("Dialogs", cx).child(text(t.text.body).child(hint)).child(buttons))
    }
}

impl Render for Main {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.place {
            Place::Parts => self.page.clone().into_any_element(),
            Place::Tables => self.tables.clone().into_any_element(),
            Place::Workbench => self.workbench.clone().into_any_element(),
            Place::Dialogs => self.dialogs(cx).into_any_element(),
            Place::Notices => crate::notices::place(cx).into_any_element(),
        };
        // A test finds it by its words.
        let said = self.said.clone();
        Frame::new(NAME)
            .with_menu()
            .activities([Place::Parts, Place::Tables, Place::Workbench, Place::Dialogs, Place::Notices].map(|p| self.place(p, cx)))
            .status(
                div().debug_selector(move || said.to_string()).child(self.said.clone()),
                format!("Region {}", Region::get(cx).name()),
            )
            .child(content)
    }
}

/// A form with one field.
struct Name(Entity<InputState>);

impl Render for Name {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        div().child(Styled::h(Input::new(&self.0), t.density.control_height).bg(t.colors.surface_1))
    }
}
