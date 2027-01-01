//! AI access, as a page of the settings: the switch, what a program may ask, the keys and what was asked.
//!
//! The page decides nothing. [`McpControl`] saves, checks and serves; the page shows what it says and hands it what the person wants. Its work
//! reads and writes files and may wait for its listener, so it runs off the windows' thread.

use crate::data;
use dyno_core::names;
use futures::channel::mpsc;
use futures::StreamExt;
use gpui::button::{Button, Kind};
use gpui::component::input::InputState;
use gpui::component::Disableable;
use gpui::field::Field;
use gpui::number::{Region, Thousand};
use gpui::select::selectable;
use gpui::table::{Column, Rows, Table, Width};
use gpui::text::heard;
use gpui::theme::Theme;
use gpui::toggle::Checkbox;
use gpui::toggle::Switch;
use gpui::{
    div, px, App, AppContext, ClipboardItem, Context, Div, Entity, FontWeight, Global, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, Styled, Window,
};
use jiff::{tz::TimeZone, Timestamp};
use paddock_desktop::dialogs::{self, Choice, Question};
use paddock_desktop::settings::store::{SectionOwner, SettingsSection};
use paddock_desktop::settings::{self, Part};
use paddock_desktop::state::Instead;
use paddock_mcp::listener::ListenerView;
use paddock_mcp::{AuditRow, Emit, IssuedKey, KeyInfo, McpControl, McpError, McpSettings, McpView, Outcome, ToolInfo};
use std::sync::{Arc, Mutex, PoisonError};

mod program;
pub use program::Program;

/// The section of the settings that [`start`] fills.
pub const SECTION: &str = "ai-access";

/// The section for the program's settings. It holds no value of its own.
pub fn section() -> SettingsSection {
    let kept = crate::mcp::KEPT_QUESTIONS;
    SettingsSection::new(SECTION, "AI access", SectionOwner::App).describe(format!(
        "Lets a program on this computer, such as an AI assistant, ask Dyno questions over the Model Context Protocol (MCP). It is off until you turn it on. It works only on this computer. The last {kept} questions since Dyno was opened are listed below."
    ))
}

/// The control, once it is there, and what other programs start. Whoever observes it hears of every question.
struct Access {
    now: Now,
    /// Makes both. It reads files, so it runs on a thread of its own, and again when the person asks for that.
    make: Arc<dyn Fn(Emit) -> Made + Send + Sync>,
}

enum Now {
    Waits,
    Made(Made),
    /// It could not be made, and why.
    Failed(SharedString),
}

#[derive(Clone)]
struct Made {
    control: Arc<McpControl>,
    program: Result<Program, SharedString>,
}

impl Global for Access {}

impl Access {
    fn made(&self) -> Option<&Made> {
        match &self.now {
            Now::Made(made) => Some(made),
            Now::Waits | Now::Failed(_) => None,
        }
    }
}

/// Makes the control and puts the page into the [`section`], which the settings must have. `make` reads files and may begin to listen; `find`
/// looks for the program that others start. Both come again when they ended without an answer and the person tries it again.
pub fn start(
    find: impl Fn() -> Result<Program, String> + Send + Sync + 'static,
    make: impl Fn(Emit) -> Arc<McpControl> + Send + Sync + 'static,
    cx: &mut App,
) {
    let make = move |emit| Made {
        control: make(emit),
        program: find().map_err(Into::into),
    };
    cx.set_global(Access {
        now: Now::Waits,
        make: Arc::new(make),
    });
    make_it(cx);
    settings::add_part(SECTION, "AI access, MCP, key, client, tool, action, Claude", cx, |window, cx| {
        cx.new(|cx| Page::new(window, cx))
    });
}

/// Makes the control, and tells the page of every question from then on.
fn make_it(cx: &mut App) {
    // One place is enough: whoever hears it reads everything that is there.
    let (tell, mut told) = mpsc::channel(0);
    let tell = Mutex::new(tell);
    let emit: Emit = Arc::new(move |_| {
        if let Err(e) = tell.lock().unwrap_or_else(PoisonError::into_inner).try_send(()) {
            // Full: the page looks again anyway.
            if e.is_disconnected() {
                log::debug!("AI access: the program ends, so the page hears nothing more");
            }
        }
    });
    let access = cx.global_mut::<Access>();
    access.now = Now::Waits;
    let make = access.make.clone();
    let made = data::beside(cx, move || Ok(make(emit)));
    cx.spawn(async move |cx| {
        let now = match made.await {
            Ok(made) => Now::Made(made),
            Err(e) => {
                log::error!("AI access is not there: {}", e.message);
                Now::Failed(e.message.into())
            }
        };
        let is_made = matches!(now, Now::Made(_));
        cx.update(|cx| cx.global_mut::<Access>().now = now);
        while is_made && told.next().await.is_some() {
            cx.update(|cx| {
                cx.global_mut::<Access>();
            });
        }
    })
    .detach();
}

struct Page {
    /// What was read last.
    seen: Option<McpView>,
    calls: Entity<Table<Calls>>,
    /// The name of a new client.
    client: Entity<InputState>,
    /// A key that was just made. It stands nowhere else.
    issued: Option<IssuedKey>,
    /// What was copied last.
    copied: Option<Copied>,
    /// Why the last change was not made.
    wrong: Option<SharedString>,
    /// Why no key was made.
    no_key: Option<SharedString>,
    busy: bool,
    /// Something was asked while the page was reading.
    again: bool,
}

/// What can be copied here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Copied {
    Key,
    Command,
    Settings,
}

impl Copied {
    /// The id and the label of its button.
    fn button(self) -> (&'static str, &'static str) {
        match self {
            Self::Key => ("ai-key-copy", "Copy key"),
            Self::Command => ("ai-command-copy", "Copy command"),
            Self::Settings => ("ai-settings-copy", "Copy settings"),
        }
    }
}

/// What a change gave, beside the new state.
type Done = Result<Option<IssuedKey>, McpError>;

impl Page {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Access>(|page: &mut Self, cx| page.look(cx)).detach();
        let client = cx.new(|cx| InputState::new(window, cx).placeholder("Claude Desktop"));
        // What is typed decides whether a key can be made.
        cx.observe(&client, |_, _, cx| cx.notify()).detach();
        let calls = cx.new(|cx| Table::new(Calls::default(), columns(), cx).empty("No program has asked anything yet."));
        let mut page = Self {
            seen: None,
            calls,
            client,
            issued: None,
            copied: None,
            wrong: None,
            no_key: None,
            busy: false,
            again: false,
        };
        page.look(cx);
        page
    }

    /// Reads everything again.
    fn look(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            self.again = true;
            return;
        }
        self.run(cx, |_| Ok(None), |_, _| {});
    }

    /// Does `work` off this thread, then shows how it is. Without a control it waits for one.
    fn run(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce(&McpControl) -> Done + Send + 'static,
        then: impl FnOnce(&mut Self, Done) + 'static,
    ) {
        let Some(control) = cx.global::<Access>().made().map(|made| made.control.clone()) else {
            // It is on its way again, or there is a new reason.
            return cx.notify();
        };
        self.busy = true;
        let work = data::beside(cx, move || {
            let done = work(&control);
            Ok((done, control.get(), control.audit()))
        });
        cx.spawn(async move |page, cx| {
            let answer = work.await;
            if let Ok((Err(e), ..)) = &answer {
                log::warn!("AI access: a change was refused: {:?}", e.code);
            }
            let told = page.update(cx, |page, cx| {
                match answer {
                    Ok((done, view, calls)) => {
                        then(page, done);
                        page.seen = Some(view);
                        page.calls.update(cx, |table, cx| table.change(cx, |rows| rows.0 = calls));
                    }
                    // No thread could do it.
                    Err(e) => page.wrong = Some(e.message.into()),
                }
                page.busy = false;
                cx.notify();
                if std::mem::take(&mut page.again) {
                    page.look(cx);
                }
            });
            if told.is_err() {
                log::debug!("the settings closed before AI access answered");
            }
        })
        .detach();
        cx.notify();
    }

    /// Changes the settings that are saved now.
    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut McpSettings) + Send + 'static) {
        if self.busy {
            return;
        }
        let work = |control: &McpControl| {
            let mut settings = control.get().settings;
            change(&mut settings);
            control.save(settings).map(|_| None)
        };
        self.run(cx, work, |page, done| page.wrong = done.err().map(|e| e.message.into()));
    }

    fn make_key(&mut self, cx: &mut Context<Self>) {
        let client = self.client.read(cx).value().to_string();
        if self.busy || client.trim().is_empty() {
            return;
        }
        let work = move |control: &McpControl| control.issue_key(&client).map(Some);
        self.run(cx, work, |page, done| match done {
            Ok(issued) => (page.issued, page.copied, page.no_key) = (issued, None, None),
            Err(e) => page.no_key = Some(e.message.into()),
        });
    }

    fn revoke(&mut self, key: &KeyInfo, window: &Window, cx: &mut Context<Self>) {
        let question = Question {
            title: format!("Revoke the key of \u{201c}{}\u{201d}?", key.client).into(),
            message: "It stops working at once. To connect again, the program needs a new key.".into(),
            choices: vec![Choice::new("revoke", "Revoke key").destroys()],
        };
        let (asked, id) = (dialogs::ask(window.window_handle(), question, cx), key.id);
        cx.spawn(async move |page, cx| {
            let answer = asked.await;
            let told = page.update(cx, |page, cx| match answer {
                Ok(Some(_)) => page.run(
                    cx,
                    move |control| control.revoke_key(id).map(|_| None),
                    |page, done| page.wrong = done.err().map(|e| e.message.into()),
                ),
                Ok(None) => {}
                Err(e) => {
                    page.wrong = Some(e.to_string().into());
                    cx.notify();
                }
            });
            if told.is_err() {
                log::debug!("the settings closed before the question about a key was answered");
            }
        })
        .detach();
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.run(
            cx,
            |control| {
                control.clear_audit();
                Ok(None)
            },
            |_, _| {},
        );
    }
}

impl Part for Page {}

fn column(gap: gpui::Pixels) -> Div {
    div().flex().flex_col().items_start().gap(gap).w_full().min_w(px(0.0))
}

/// Where the listener is, in words; the flag says that it went wrong.
fn connection(listener: &ListenerView) -> (SharedString, bool) {
    match listener {
        ListenerView::Listening { port, discovery_file } => (
            format!("Dyno listens on this computer only, on port {port}. Programs find the port in {discovery_file}.").into(),
            false,
        ),
        ListenerView::NoKey => ("Nothing listens yet. Make a key below for the program that will ask.".into(), false),
        ListenerView::Off => ("Nothing listens, because AI access is off.".into(), false),
        ListenerView::Failed { message } => (format!("Dyno does not listen: {message}").into(), true),
        // Only where the folder was refused; the keys say why.
        ListenerView::Unavailable => ("Dyno does not listen. The reason stands at the keys.".into(), true),
    }
}

fn outcome(of: Outcome) -> &'static str {
    match of {
        Outcome::Ok => "Answered",
        Outcome::ToolError => "Failed",
        Outcome::Refused => "Refused",
        Outcome::TimedOut => "Took too long",
        Outcome::Panicked => "Crashed",
        Outcome::Cancelled => "Cancelled",
    }
}

/// A moment as the person's region writes it.
fn moment(ms: i64, cx: &App) -> SharedString {
    match Timestamp::from_millisecond(ms) {
        Ok(at) => Region::get(cx).date_time(at.to_zoned(TimeZone::system()).datetime()).into(),
        // conformance: dropped-error — the page says that the time isn't known
        Err(_) => "Time not known".into(),
    }
}

/// The questions, the newest first.
#[derive(Default)]
struct Calls(Vec<AuditRow>);

impl Rows for Calls {
    /// When it was asked, and how many of the same moment were asked before it.
    type Key = (i64, usize);

    fn count(&self) -> u64 {
        self.0.len() as u64
    }

    fn key(&self, place: u64) -> Option<Self::Key> {
        let place = usize::try_from(place).ok()?;
        let at = self.0.get(place)?.at_ms;
        Some((at, self.0[place + 1..].iter().take_while(|r| r.at_ms == at).count()))
    }

    fn place(&self, key: &Self::Key) -> Option<u64> {
        (0..self.count()).find(|place| self.key(*place).as_ref() == Some(key))
    }

    fn text(&self, place: u64, column: &'static str, cx: &App) -> SharedString {
        let Some(row) = usize::try_from(place).ok().and_then(|p| self.0.get(p)) else {
            return SharedString::default();
        };
        match column {
            "time" => moment(row.at_ms, cx),
            "client" => row.client.clone().into(),
            "tool" => row.tool.clone().into(),
            "outcome" => outcome(row.outcome).into(),
            "size" => Region::get(cx).size(row.result_bytes, Thousand::Memory).into(),
            "took" => format!("{} ms", Region::get(cx).number(row.duration_ms as f64, 0)).into(),
            _ => row.arguments.to_string().into(),
        }
    }
}

fn columns() -> Vec<Column> {
    let share = |share| Width::Share { share, least: 80.0 };
    vec![
        Column::new("time", "Time").always().width(Width::Fixed(130.0)),
        Column::new("client", "Program").width(share(1.0)),
        Column::new("tool", "Tool").always().width(share(1.4)),
        Column::new("outcome", "Result").width(Width::Fixed(100.0)),
        Column::new("size", "Size").number().width(Width::Fixed(80.0)).off(),
        Column::new("took", "Took").number().width(Width::Fixed(80.0)).off(),
        Column::new("arguments", "Asked with").width(share(2.0)).from_width(620.0),
    ]
}

impl Page {
    fn title(cx: &App, words: &'static str) -> Div {
        let size = Theme::get(cx).text.subtitle;
        div()
            .text_size(size.size)
            .line_height(size.line)
            .font_weight(FontWeight::SEMIBOLD)
            .child(words)
    }

    /// One thing that can be on or off, with what it does below it.
    fn choice(
        &self,
        id: String,
        label: String,
        about: &str,
        on: bool,
        cx: &mut Context<Self>,
        change: impl Fn(&mut McpSettings, bool) + Clone + Send + 'static,
    ) -> Div {
        let look = *Theme::get(cx);
        let set = cx.listener(move |page, on: &bool, _, cx| {
            let (on, change) = (*on, change.clone());
            page.change(cx, move |settings| change(settings, on));
        });
        column(look.space.s0)
            .child(
                Checkbox::new(SharedString::from(id))
                    .label(label)
                    .checked(on)
                    .disabled(self.busy)
                    .on_change(set),
            )
            .child(
                div()
                    .pl(look.space.s6)
                    .text_size(look.text.label.size)
                    .text_color(look.colors.text_muted)
                    .debug_selector(|| about.to_owned())
                    .child(SharedString::from(about.to_owned())),
            )
    }

    fn tools(&self, view: &McpView, cx: &mut Context<Self>) -> Div {
        let look = *Theme::get(cx);
        let quiet = |words: &'static str| div().text_color(look.colors.text_muted).child(words);
        let (actions, questions): (Vec<&ToolInfo>, Vec<_>) = view.tools.iter().partition(|t| t.action);
        let name = |tool: &ToolInfo| tool.title.clone().unwrap_or_else(|| tool.name.clone());
        let about = |tool: &ToolInfo| crate::mcp::for_the_person(&tool.name).map_or_else(|| tool.description.clone(), str::to_owned);
        let mut asks = column(look.space.s3)
            .child(Self::title(cx, "What a program may ask"))
            .child(quiet("These only read. Switch off what you don't want to share."));
        for tool in questions {
            let (id, on, it) = (
                format!("tool-{}", tool.name),
                !view.settings.disabled_tools.contains(&tool.name),
                tool.name.clone(),
            );
            asks = asks.child(self.choice(id, name(tool), &about(tool), on, cx, move |settings, on| {
                put(&mut settings.disabled_tools, &it, !on);
            }));
        }
        if actions.is_empty() {
            return asks;
        }
        let mut acts = column(look.space.s3)
            .child(Self::title(cx, "What a program may change"))
            .child(quiet(
            "These change something on this computer. Once you allow one, every program with a key can use it without asking you again.",
        ));
        for tool in actions {
            let (id, on, it) = (
                format!("action-{}", tool.name),
                view.settings.allowed_actions.contains(&tool.name),
                tool.name.clone(),
            );
            let label = format!("Allow \u{201c}{}\u{201d}", name(tool));
            acts = acts.child(self.choice(id, label, &about(tool), on, cx, move |settings, on| {
                put(&mut settings.allowed_actions, &it, on);
            }));
        }
        column(look.space.s6).child(asks).child(acts)
    }

    fn new_key(&self, view: &McpView, cx: &mut Context<Self>) -> Div {
        let look = *Theme::get(cx);
        if let Some(issued) = &self.issued {
            let done = cx.listener(|page, _, window, cx| {
                page.client.update(cx, |field, cx| field.set_value("", window, cx));
                (page.issued, page.copied) = (None, None);
                cx.notify();
            });
            return column(look.space.s2)
                .p(look.space.s4)
                .rounded(look.radius.card)
                .border_1()
                .border_color(look.colors.hairline)
                .bg(look.colors.surface_1)
                .child(heard("ai-key-title", format!("The key of \u{201c}{}\u{201d}", issued.client)).font_weight(FontWeight::MEDIUM))
                .child("It is shown only this once. Copy it, because Dyno keeps no copy that it could show again.")
                .child(
                    div()
                        .w_full()
                        .font_family(gpui::font::MONO)
                        .child(selectable("ai-key", issued.key.clone())),
                )
                .child(div().text_color(look.colors.text_muted).child(format!(
                    "Give it to the program in the variable {}, or copy the settings below, which have it in them. Whoever has the key can ask everything that is on below.",
                    names::MCP_KEY_VARIABLE,
                )))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(look.space.s2)
                        .child(self.copy(Copied::Key, issued.key.clone(), cx))
                        .child(Button::new("ai-key-done", Kind::Main, "Done").on_click(done))
                        .children(self.was_copied(&[Copied::Key])),
                );
        }
        let used = view.keys.iter().filter(|k| !k.revoked).count();
        let full = used >= view.max_keys as usize;
        let about = if full {
            format!("{} keys are in use, and there can't be more. Revoke one first.", view.max_keys)
        } else {
            "The name of the program, so that you recognise it later.".into()
        };
        let empty = self.client.read(cx).value().trim().is_empty();
        let make = Button::new("ai-key-make", Kind::Ordinary, "Make key")
            .off(self.busy || full || empty)
            .on_click(cx.listener(|page, _, _, cx| page.make_key(cx)));
        column(look.space.s2)
            .child(
                Field::text("ai-key-client", "New key for", &self.client, cx)
                    .on(look.colors.bg)
                    .about(about)
                    .wrong(self.no_key.clone()),
            )
            .child(make)
    }

    fn keys(&self, view: &McpView, cx: &mut Context<Self>) -> Div {
        let look = *Theme::get(cx);
        let mut all = column(look.space.s3).child(Self::title(cx, "Keys"));
        if let Some(why) = &view.keys_problem {
            all = all.child(
                column(look.space.s1)
                    .text_color(look.colors.danger)
                    .child(
                        heard("ai-keys-problem", "The saved keys are not in use, so no program can connect.")
                            .font_weight(FontWeight::MEDIUM),
                    )
                    .child(heard("ai-keys-why", why.clone())),
            );
        } else if view.keys.is_empty() {
            all = all
                .child(heard("ai-no-keys", "There is no key yet. Without one, no program can connect.").text_color(look.colors.text_muted));
        }
        for key in &view.keys {
            let since = format!("Made {}", moment(key.created_ms, cx));
            let mut row = div()
                .id(SharedString::from(format!("ai-key-{}", key.id)))
                .w_full()
                .flex()
                .items_center()
                .gap(look.space.s4)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .child(SharedString::from(key.client.clone())),
                )
                .child(div().flex_none().text_color(look.colors.text_muted).child(since));
            row = if key.revoked {
                row.child(heard("ai-key-revoked", "Revoked").flex_none().text_color(look.colors.text_muted))
            } else {
                let it = key.clone();
                row.child(
                    Button::new(SharedString::from(format!("ai-key-revoke-{}", key.id)), Kind::Ordinary, "Revoke...")
                        .off(self.busy)
                        .on_click(cx.listener(move |page, _, window, cx| page.revoke(&it, window, cx))),
                )
            };
            all = all.child(row);
        }
        all.child(self.new_key(view, cx))
    }

    fn copy(&self, what: Copied, text: String, cx: &mut Context<Self>) -> Button {
        let copy = cx.listener(move |page, _, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            page.copied = Some(what);
            cx.notify();
        });
        let (id, label) = what.button();
        Button::new(id, Kind::Ordinary, label).on_click(copy)
    }

    fn was_copied(&self, here: &[Copied]) -> Option<impl IntoElement + use<>> {
        self.copied.filter(|what| here.contains(what)).map(|_| heard("ai-copied", "Copied"))
    }

    /// What the other program starts.
    fn program(&self, cx: &mut Context<Self>) -> Div {
        let look = *Theme::get(cx);
        let all = column(look.space.s3).child(Self::title(cx, "Connect a program"));
        let found = cx.global::<Access>().made().map(|made| made.program.clone());
        let program = match found {
            // The page waits for the control, which comes together with this.
            None => return all,
            Some(Err(why)) => return all.child(heard("ai-no-program", why).text_color(look.colors.danger)),
            Some(Ok(program)) => program,
        };
        let quiet = |words: &'static str| div().text_color(look.colors.text_muted).child(words);
        let key = self.issued.as_ref().map(|issued| issued.key.as_str());
        let about = if key.is_some() {
            "The settings are for a file with \u{201c}mcpServers\u{201d}, such as that of Claude Desktop. They have the new key in them."
        } else {
            "The settings are for a file with \u{201c}mcpServers\u{201d}, such as that of Claude Desktop. Put a key into them where they say so."
        };
        all.child(quiet("A program that asks Dyno starts this command:"))
            .child(
                div()
                    .w_full()
                    .font_family(gpui::font::MONO)
                    .child(selectable("ai-command", program.line())),
            )
            .child(quiet(about))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(look.space.s2)
                    .child(self.copy(Copied::Command, program.line(), cx))
                    .child(self.copy(Copied::Settings, program.entry(key), cx))
                    .children(self.was_copied(&[Copied::Command, Copied::Settings])),
            )
    }

    fn asked(&self, cx: &mut Context<Self>) -> Div {
        let look = *Theme::get(cx);
        let none = self.calls.read(cx).rows().0.is_empty();
        column(look.space.s3)
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(Self::title(cx, "What was asked"))
                    .child(
                        Button::new("ai-calls-clear", Kind::Ordinary, "Clear list")
                            .off(self.busy || none)
                            .on_click(cx.listener(|page, _, _, cx| page.clear(cx))),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(px(260.0))
                    .rounded(look.radius.card)
                    .overflow_hidden()
                    .border_1()
                    .border_color(look.colors.hairline)
                    .bg(look.colors.surface_1)
                    .child(self.calls.clone()),
            )
    }
}

/// Puts a name into a list or takes it out.
fn put(names: &mut Vec<String>, name: &str, there: bool) {
    names.retain(|n| n != name);
    if there {
        names.push(name.to_owned());
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = *Theme::get(cx);
        let page = column(look.space.s6);
        let Some(view) = &self.seen else {
            let (why, is_made) = match &cx.global::<Access>().now {
                Now::Waits => (None, false),
                Now::Failed(why) => (Some(why.clone()), false),
                Now::Made(_) => (self.wrong.clone(), true),
            };
            let Some(why) = why else {
                return page.child(Instead::waiting("ai-waits"));
            };
            let again = Button::new("ai-again", Kind::Ordinary, "Try again").on_click(cx.listener(move |page, _, _, cx| {
                page.wrong = None;
                if is_made {
                    page.look(cx);
                } else {
                    make_it(cx);
                }
            }));
            let title = if is_made {
                "AI access could not be read"
            } else {
                "AI access could not start"
            };
            return page.child(Instead::failed("ai-failed", title, why).button(again));
        };
        let on = view.settings.enabled;
        let (says, bad) = connection(&view.listener);
        let color = if bad { look.colors.danger } else { look.colors.text_muted };
        let switch = Switch::new("ai-switch")
            .checked(on)
            .disabled(self.busy)
            .on_change(cx.listener(|page, on: &bool, _, cx| {
                let on = *on;
                page.change(cx, move |settings| settings.enabled = on);
            }));
        let head = div()
            .w_full()
            .flex()
            .items_center()
            .gap(look.space.s4)
            .child(
                column(look.space.s1)
                    .flex_1()
                    .child(heard("ai-state", if on { "AI access is on" } else { "AI access is off" }).font_weight(FontWeight::MEDIUM))
                    .child(heard("ai-connection", says).text_size(look.text.label.size).text_color(color))
                    .children(self.wrong.clone().map(|why| {
                        heard("ai-wrong", why)
                            .text_size(look.text.label.size)
                            .text_color(look.colors.danger)
                    })),
            )
            .child(switch);
        let (keys, program) = (self.keys(view, cx), self.program(cx));
        let (tools, asked) = (self.tools(view, cx), self.asked(cx));
        page.child(head).child(keys).child(program).child(tools).child(asked)
    }
}

#[cfg(test)]
mod tests;
