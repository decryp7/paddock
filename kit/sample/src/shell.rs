//! The main window: its frame, its places and the dialogs that it asks with.

use crate::card::{card, column, row, text};
use crate::health::{Parts, Work};
use crate::icons::Icons;
use crate::opened::Opened;
use crate::{Charts, Editor, NAME, Overview, Page, Tables, Workbench};
use gpui::button::{Button, Kind};
use gpui::component::IconName;
use gpui::component::input::{Input, InputState};
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::toggle::Checkbox;
use gpui::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, SharedString, Styled, Subscription, Window,
    div,
};
use jiff::tz::TimeZone;
use paddock_desktop::dialogs::{self, Choice, Question, ask, form};
use paddock_desktop::dock::Called;
use paddock_desktop::frame::{Activity, Frame};
use paddock_desktop::notices::List;
use paddock_desktop::save::save;
use paddock_desktop::windows::{self, OnClose};
use paddock_desktop::{health, jobs};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Parts,
    Tables,
    Workbench,
    Editor,
    Dialogs,
    Notices,
    Past,
    Charts,
    Health,
    Icons,
    Board,
}

/// The program wants the list of past messages to show.
pub struct ShowPast;

impl gpui::Global for ShowPast {}

/// What it means that the main window closes. A real program keeps it in its settings.
pub struct WhenClosed(pub OnClose);

impl gpui::Global for WhenClosed {}

/// The program goes on with its icon until the person wants to be asked.
pub(crate) fn start_closing(cx: &mut App) {
    cx.set_global(WhenClosed(OnClose::Tray));
    windows::on_last_close(|cx| cx.global::<WhenClosed>().0, |wants, cx| cx.set_global(WhenClosed(wants)), cx);
}

/// The main window.
pub struct Main {
    page: Entity<Page>,
    tables: Entity<Tables>,
    workbench: Entity<Workbench>,
    editor: Entity<Editor>,
    charts: Entity<Charts>,
    icons: Entity<Icons>,
    board: Entity<Overview>,
    /// The past messages, while the person looks at them.
    past: Option<Entity<List>>,
    /// The parts of the program and its work, while the person looks at them.
    parts: Option<Entity<Parts>>,
    faults: Entity<health::Status>,
    jobs: Entity<jobs::Status>,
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
        cx.observe_global::<ShowPast>(Self::show_past).detach();
        windows::main(window, cx);
        let work = Work::get(cx);
        let workbench = cx.new(|cx| Workbench::new(window, cx));
        // The Window menu is there on each page, and what it shows is on this one.
        let dock = workbench.read(cx).dock().clone();
        cx.subscribe(&dock, |main, _, _: &Called, cx| main.go(Place::Workbench, cx))
            .detach();
        let mut main = Self {
            page: cx.new(|cx| Page::new(window, cx)),
            tables: cx.new(Tables::new),
            workbench,
            editor: cx.new(|cx| Editor::new(window, cx)),
            charts: cx.new(Charts::new),
            icons: cx.new(|_| Icons::default()),
            board: cx.new(|cx| Overview::new(TimeZone::system(), window, cx)),
            past: None,
            parts: None,
            faults: cx.new(|cx| health::Status::new(&work.health, cx)),
            jobs: cx.new(|cx| jobs::Status::new(&work.jobs, cx)),
            place: Place::Parts,
            said: Opened::text(cx),
        };
        // It may have been asked for while there was no window.
        main.show_past(cx);
        main
    }

    fn show_past(&mut self, cx: &mut Context<Self>) {
        if cx.has_global::<ShowPast>() {
            cx.remove_global::<ShowPast>();
            self.go(Place::Past, cx);
        }
    }

    fn go(&mut self, place: Place, cx: &mut Context<Self>) {
        self.place = place;
        self.past = (place == Place::Past).then(|| cx.new(crate::notices::past));
        self.parts = (place == Place::Health).then(|| cx.new(Parts::of_this));
        cx.notify();
    }

    fn place(&self, place: Place, cx: &Context<Self>) -> Activity {
        let (id, icon, name) = match place {
            Place::Parts => ("parts", IconName::Palette, "Parts"),
            Place::Tables => ("tables", IconName::LayoutDashboard, "Tables"),
            Place::Workbench => ("workbench", IconName::PanelLeft, "Workbench"),
            Place::Editor => ("editor", IconName::File, "Editor"),
            Place::Dialogs => ("dialogs", IconName::Inbox, "Dialogs"),
            Place::Notices => ("notices", IconName::Bell, "Messages"),
            Place::Past => ("past", IconName::BookOpen, "Past messages"),
            Place::Charts => ("charts", IconName::ChartPie, "Charts"),
            Place::Health => ("health-place", IconName::Heart, "Health and jobs"),
            Place::Icons => ("icons", IconName::PanelBottom, "Icons"),
            Place::Board => ("board", IconName::Frame, "Board"),
        };
        let go = cx.listener(move |main, _, _, cx| main.go(place, cx));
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

    /// The work is done in the dialog, so what goes wrong is said there too.
    fn send(&mut self, window: &Window, cx: &mut Context<Self>) {
        let closed = dialogs::own(window.window_handle(), "Send notes.md", cx, |window, cx| {
            let to = cx.new(|cx| InputState::new(window, cx).placeholder("Name of the computer"));
            to.update(cx, |to, cx| to.focus(window, cx));
            cx.new(|cx| Send::new(to, cx))
        });
        self.wait(cx, async move |_| {
            closed.await?;
            Ok("The window to send a file was closed".into())
        });
    }

    fn export(&mut self, window: &Window, cx: &mut Context<Self>) {
        let content = || Ok("A report of the sample. Everything in it is invented.\n".into());
        let saved = save(window.window_handle(), "Report of the sample.txt", content, cx);
        self.wait(cx, async move |_| {
            Ok(match saved.await {
                Some(place) => format!("Saved {}", place.display()).into(),
                None => "Nothing was saved".into(),
            })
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
            gpui::if_there(main.update(cx, |main, cx| {
                main.said = said;
                cx.notify();
            }));
        })
        .detach();
    }

    fn dialogs(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let asks = Checkbox::new("asks-when-closed")
            .label("Ask what happens when this window closes")
            .checked(cx.try_global::<WhenClosed>().is_some_and(|when| when.0 == OnClose::Ask))
            .on_change(cx.listener(|_, on, _, cx| {
                cx.set_global(WhenClosed(if *on { OnClose::Ask } else { OnClose::Tray }));
                cx.notify();
            }));
        let hint = "Each question is a window of its own. This window waits for it, and others don't.";
        let buttons = row(t.space.s2)
            .child(Button::new("rename", Kind::Ordinary, "Rename file...").on_click(cx.listener(|m, _, w, cx| m.rename(w, cx))))
            .child(Button::new("send-file", Kind::Ordinary, "Send file...").on_click(cx.listener(|m, _, w, cx| m.send(w, cx))))
            .child(Button::new("export-file", Kind::Ordinary, "Export report...").on_click(cx.listener(|m, _, w, cx| m.export(w, cx))))
            .child(Button::new("delete-file", Kind::Danger, "Delete file...").on_click(cx.listener(|m, _, w, cx| m.delete(w, cx))));
        column(t.density.card_gap).p(t.space.s6).child(
            card("Dialogs", cx)
                .child(text(t.text.body).child(hint))
                .child(buttons)
                .child(div().debug_selector(|| "asks-when-closed".into()).child(asks)),
        )
    }
}

impl Render for Main {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.place {
            Place::Parts => self.page.clone().into_any_element(),
            Place::Tables => self.tables.clone().into_any_element(),
            Place::Workbench => self.workbench.clone().into_any_element(),
            Place::Editor => self.editor.clone().into_any_element(),
            Place::Dialogs => self.dialogs(cx).into_any_element(),
            Place::Notices => crate::notices::place(cx).into_any_element(),
            Place::Past => div()
                .size_full()
                .p(Theme::get(cx).space.s6)
                .children(self.past.clone())
                .into_any_element(),
            Place::Charts => self.charts.clone().into_any_element(),
            Place::Health => div().size_full().children(self.parts.clone()).into_any_element(),
            Place::Icons => self.icons.clone().into_any_element(),
            Place::Board => self.board.clone().into_any_element(),
        };
        // A test finds it by its words.
        let said = self.said.clone();
        Frame::new(NAME)
            .with_menu()
            .activities(
                [
                    Place::Parts,
                    Place::Tables,
                    Place::Workbench,
                    Place::Editor,
                    Place::Dialogs,
                    Place::Notices,
                    Place::Past,
                    Place::Charts,
                    Place::Health,
                    Place::Icons,
                    Place::Board,
                ]
                .map(|p| self.place(p, cx)),
            )
            .status(
                div().debug_selector(move || said.to_string()).child(self.said.clone()),
                row(Theme::get(cx).space.s2)
                    .child(self.faults.clone())
                    .child(self.jobs.clone())
                    .child(format!("Region {}", Region::get(cx).name())),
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

/// A dialog that draws its own buttons: "Send file" is off without a name, and what fails is said here.
struct Send {
    to: Entity<InputState>,
    failed: bool,
    _typed: Subscription,
}

impl Send {
    fn new(to: Entity<InputState>, cx: &mut Context<Self>) -> Self {
        let _typed = cx.observe(&to, |_, _, cx| cx.notify());
        Self { to, failed: false, _typed }
    }

    fn is_off(&self, cx: &App) -> bool {
        self.to.read(cx).value().trim().is_empty()
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        self.failed = !self.is_off(cx);
        cx.notify();
    }
}

impl dialogs::OwnButtons for Send {
    fn inside(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let why = "This sample sends nothing. The dialog stays open and says so.";
        let why = self.failed.then(|| text(t.text.body).text_color(t.colors.danger).child(why));
        column(t.space.s3)
            .on_action(cx.listener(|v, _: &dialogs::Confirm, _, cx| v.send(cx)))
            .child(Styled::h(Input::new(&self.to), t.density.control_height).bg(t.colors.surface_1))
            .children(why.map(|d| d.debug_selector(|| "sent-nothing".into())))
    }

    fn buttons(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        row(Theme::get(cx).space.s2)
            .justify_end()
            .child(Button::new("close", Kind::Quiet, "Close").on_click(|_, window, _| window.remove_window()))
            .child(
                Button::new("send", Kind::Main, "Send file")
                    .off(self.is_off(cx))
                    .on_click(cx.listener(|v, _, _, cx| v.send(cx))),
            )
    }
}
