//! "Report a problem": a file with what helps to find a fault. The person sees what will be in it, and chooses where it goes. Nothing is sent.
//!
//! `paddock-diag` puts the report together, takes names, folders and secrets out of it and writes the file. Here it is shown.

use crate::app::Program;
use crate::browser;
use crate::frame::{Frame, window_options};
use crate::jobs::JobRegistry;
use crate::menus::Command;
use crate::save::{self, OnTheWay};
use crate::state::Instead;
use crate::windows::{self, Showing};
use gpui::button::{Button, Kind};
use gpui::component::input::{InputEvent, TextareaState};
use gpui::component::scroll::ScrollableElement;
use gpui::field::{Field, lines};
use gpui::font::MONO;
use gpui::number::{Region, Thousand};
use gpui::path::path;
use gpui::select::selectable;
use gpui::text::t;
use gpui::theme::{TextSize, Theme};
use gpui::{
    AnyWindowHandle, App, AppContext, AsyncApp, ClickEvent, Context, Div, Entity, FontWeight, Global, InteractiveElement, IntoElement,
    ParentElement, Pixels, Render, SharedString, Size, Styled, Subscription, Task, WeakEntity, Window, WindowBounds, WindowOptions, div,
    px, size,
};
use jiff::Timestamp;
use paddock_diag::{DiagErrorCode, Diagnostics, PendingSave, SavePicker, suggested_name};
use paddock_env::AppDirs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// What a program adds to its reports, such as a [`Section`] of its own.
pub use paddock_diag::{AppInfo, Content, Context as SectionContext, Section, SectionFile, SectionOutput, Setup};

/// What the window shows.
pub use paddock_diag::{FileKind, NameList, Preview, PreviewFile, PreviewReply, RedactionCounts, SaveOutcome, Saved};

const SIZE: Size<Pixels> = size(px(680.0), px(720.0));
/// The reports have a last folder of their own, so none lands beside other files by chance.
const KEPT: &str = "report";
/// So long after the last letter the list is made anew.
const PAUSE: Duration = Duration::from_millis(300);
const LEAST: Size<Pixels> = size(px(520.0), px(420.0));

/// The reports of this program.
#[derive(Clone)]
struct Reports {
    app: AppInfo,
    diag: Arc<Diagnostics>,
    place: Place,
    jobs: Arc<JobRegistry>,
    /// Where the logs lie.
    logs: PathBuf,
}

impl Global for Reports {}

/// Where the person wants the file. The window asks before the writing begins, so nobody has to wait there.
#[derive(Clone, Default)]
struct Place(Arc<Mutex<Option<PathBuf>>>);

impl Place {
    fn get(&self) -> MutexGuard<'_, Option<PathBuf>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl SavePicker for Place {
    fn pick(&self, _: &str, _: &str) -> Option<PathBuf> {
        self.get().take()
    }
}

/// Lets the program make reports of itself, with what `more` adds. The writing is one of its `jobs`.
pub fn start(app: AppInfo, dirs: AppDirs, more: impl FnOnce(Setup) -> Setup, jobs: Arc<JobRegistry>, cx: &mut App) {
    let place = Place::default();
    let logs = dirs.logs().to_path_buf();
    let mut setup = more(Setup::new(app.clone(), dirs));
    if let Some(log) = Program::get(cx).and_then(|p| p.log.clone()) {
        setup = setup.log(log);
    }
    let diag = Arc::new(Diagnostics::new(setup, Some(Arc::new(place.clone()))));
    cx.set_global(Reports {
        app,
        diag,
        place,
        jobs,
        logs,
    });
}

fn options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, SIZE, cx)),
        window_min_size: Some(LEAST),
        ..window_options()
    }
}

/// Shows the window. Before [`start`] nothing happens.
pub fn show(cx: &mut App) -> Option<Showing> {
    let reports = cx.try_global::<Reports>()?.clone();
    Some(windows::show("report", options(cx), cx, |window, cx| {
        window.set_window_title(&t("report-title"));
        cx.new(|cx| View::new(reports, window, cx))
    }))
}

/// The window for the pictures: with this report, and with how its saving ended.
#[cfg(any(test, feature = "test-support"))]
pub fn pretend(reply: PreviewReply, ended: Option<SaveOutcome>, cx: &mut App) -> Option<Showing> {
    use paddock_env::{AppId, MapVars, Os};
    let id = AppId::new("pretended", "Pretended").ok()?;
    // Below a file nothing can be made: a report writes its key for the codes of names.
    let nowhere = std::env::current_exe().ok()?.join("not-there");
    let vars = MapVars::new().with("PRETENDED_HOME", &nowhere);
    let dirs = AppDirs::resolve(&id, Os::current(), &vars, None, true).ok()?;
    let app = AppInfo::new("pretended", "Pretended", "1.0.0", "");
    start(app, dirs, |setup| setup, Arc::new(JobRegistry::new(crate::jobs::news().0)), cx);
    let reports = cx.try_global::<Reports>()?.clone();
    Some(windows::show("report", options(cx), cx, |window, cx| {
        cx.new(|cx| {
            let mut view = View::new(reports, window, cx);
            (view.report, view.asking, view.ended) = (Some(reply), None, ended);
            view
        })
    }))
}

/// Whether the writing of a report begins just now.
#[cfg(any(test, feature = "test-support"))]
pub fn writes(cx: &App) -> bool {
    cx.try_global::<Reports>().is_some_and(|r| r.place.get().is_some())
}

/// Stops the saving of a report. When it has ended meanwhile, it says so itself.
pub fn stop(cx: &mut App) {
    if let Some(reports) = cx.try_global::<Reports>() {
        reports.diag.cancel_save(&reports.jobs);
    }
}

/// "Report a problem..." for a menu.
pub fn command() -> Command {
    Command::new("report", t("report-command"), |cx| drop(show(cx)))
}

/// How far the saving is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Saving {
    /// The system's window for the place is open.
    Chooses,
    Writes,
}

struct View {
    reports: Reports,
    typed: Entity<TextareaState>,
    /// `None` while it is being put together.
    report: Option<PreviewReply>,
    /// Only the newest answer counts.
    asking: Option<Task<()>>,
    saving: Option<Saving>,
    /// How the last save ended.
    ended: Option<SaveOutcome>,
    _hears: Subscription,
}

impl View {
    fn new(reports: Reports, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let typed = lines("", window, cx);
        let hears = cx.subscribe(&typed, |view: &mut Self, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                // What was saved holds the text from before.
                view.ended = None;
                view.put_together(false, cx);
            }
        });
        let mut view = Self {
            reports,
            typed,
            report: None,
            asking: None,
            saving: None,
            ended: None,
            _hears: hears,
        };
        view.put_together(true, cx);
        view
    }

    /// Puts the report together with what is typed. `anew`: everything is collected again; else only the typed text changes.
    fn put_together(&mut self, anew: bool, cx: &mut Context<Self>) {
        if anew {
            self.report = None;
        }
        let token = self.report.as_ref().map(|r| r.token.clone());
        let (diag, typed) = (self.reports.diag.clone(), self.typed.read(cx).value().to_string());
        // clock: matter — the pause in the typing is over, and the preview shows the new text
        let pause = cx.background_executor().timer(if anew { Duration::ZERO } else { PAUSE });
        let made = cx.background_spawn(async move {
            pause.await;
            diag.preview(token.as_deref(), &typed)
        });
        self.asking = Some(cx.spawn(async move |view, cx| {
            let reply = made.await;
            // The window may be closed.
            gpui::if_there(view.update(cx, |view, cx| {
                view.report = Some(reply);
                cx.notify();
            }));
        }));
        cx.notify();
    }

    fn save(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(token) = self.report.as_ref().map(|r| r.token.clone()) else {
            return;
        };
        if self.saving.is_some() {
            return;
        }
        (self.saving, self.ended) = (Some(Saving::Chooses), None);
        let (reports, typed, over) = (
            self.reports.clone(),
            self.typed.read(cx).value().to_string(),
            window.window_handle(),
        );
        cx.spawn(async move |view, cx| {
            let (diag, jobs) = (reports.diag.clone(), reports.jobs.clone());
            // The label is only for a picker that opens a window.
            let begun = cx.background_spawn(async move { diag.start_save(&jobs, "report", &token, &typed) });
            // The program's end waits until the person knows how it went.
            let mut on_its_way = None;
            let (ended, expired) = match begun.await {
                Ok(pending) => (write(pending, &reports, &view, &mut on_its_way, cx).await, false),
                Err(e) => (SaveOutcome::Failed { message: e.message }, e.code == DiagErrorCode::Expired),
            };
            if let (SaveOutcome::Failed { .. }, Some(way)) = (&ended, &on_its_way) {
                way.failed(true);
            }
            tell(ended, expired, over, &view, cx).await;
        })
        // The file is written also when the person closes the window meanwhile.
        .detach();
        cx.notify();
    }
}

/// Asks where, and writes the file there.
async fn write(
    pending: PendingSave,
    reports: &Reports,
    view: &WeakEntity<View>,
    on_its_way: &mut Option<OnTheWay>,
    cx: &mut AsyncApp,
) -> SaveOutcome {
    let name = suggested_name(&reports.app, Timestamp::now());
    let place = match cx.update(|cx| save::ask_from(KEPT, &name, cx)).await {
        Ok(place) => place,
        Err(e) => {
            return SaveOutcome::Failed { message: format!("{e:#}") };
        }
    };
    let mut there = None;
    if place.is_some() {
        there = Some(on_its_way.insert(cx.update(OnTheWay::begin)).writes());
        // The window may be closed.
        gpui::if_there(view.update(cx, |view, cx| {
            view.saving = Some(Saving::Writes);
            cx.notify();
        }));
    }
    *reports.place.get() = place;
    let run = cx.background_executor().spawn(async move {
        let _there = there;
        pending.run()
    });
    run.await
}

/// Says how it ended, in the window. When that is closed, only a failure is said, in a dialog.
async fn tell(ended: SaveOutcome, expired: bool, over: AnyWindowHandle, view: &WeakEntity<View>, cx: &mut AsyncApp) {
    match &ended {
        SaveOutcome::Saved(saved) => log::info!("a report of a problem is saved: {} files, {} bytes", saved.files, saved.bytes),
        SaveOutcome::Failed { message } => log::error!("a report of a problem was not saved: {message}"),
        SaveOutcome::Dismissed | SaveOutcome::Cancelled => log::info!("a report of a problem was not saved: the person chose so"),
    }
    let shown = view.update(cx, |view, cx| {
        (view.saving, view.ended) = (None, Some(ended.clone()));
        if expired {
            view.put_together(true, cx);
        }
        cx.notify();
    });
    // conformance: dropped-error — the only failure is that the window is closed
    if let (Err(_), SaveOutcome::Failed { message }) = (shown, ended) {
        save::say_failed(over, message, cx).await;
    }
}

/// What was taken out of the report, in words.
fn removed(c: &RedactionCounts, cx: &App) -> Vec<String> {
    let all = [
        (c.secrets, t("report-secret"), t("report-secrets")),
        (c.fields, t("report-hidden-value"), t("report-hidden-values")),
        (c.user_names, t("report-user"), t("report-users")),
        (c.home_paths + c.profile_paths, t("report-home"), t("report-homes")),
        (c.names, t("report-name"), t("report-names")),
        (c.machine_names, t("report-computer"), t("report-computers")),
        (c.emails, t("report-email"), t("report-emails")),
        (c.ip_addresses, t("report-address"), t("report-addresses")),
    ];
    let words = |(count, one, more): (u32, SharedString, SharedString)| match count {
        0 => None,
        1 => Some(one.to_string()),
        _ => Some(more.replace("{n}", &Region::get(cx).number(f64::from(count), 0))),
    };
    all.into_iter().filter_map(words).collect()
}

fn text(size: TextSize) -> Div {
    div().text_size(size.size).line_height(size.line)
}

/// A text that a test finds by its words.
fn words(words: impl Into<SharedString>) -> Div {
    let words = words.into();
    let seen = words.to_string();
    div().min_w(px(0.0)).debug_selector(move || seen).child(words)
}

fn points(all: impl IntoIterator<Item = SharedString>, theme: &Theme) -> Div {
    let space = theme.space;
    let point = move |point| div().flex().gap(space.s2).child("\u{2022}").child(words(point).flex_1());
    div().flex().flex_col().gap(space.s1).children(all.into_iter().map(point))
}

/// What the report holds: each file with its size, what was taken out, and what is missing.
fn contents(reply: &PreviewReply, cx: &App) -> Div {
    let theme = *Theme::get(cx);
    let (space, c) = (theme.space, theme.colors);
    let size = |bytes| Region::get(cx).size(bytes, Thousand::Storage);
    let preview = &reply.preview;
    let row = || div().flex().gap(space.s3).py(space.s1).border_b_1().border_color(c.hairline);
    let columns = |row: Div, name: gpui::AnyElement, what: Div, bytes: Div| {
        row.child(div().w(px(200.0)).flex_none().child(name))
            .child(what.flex_1().min_w(px(0.0)))
            .child(bytes.w(px(80.0)).flex_none().text_right())
    };
    let head = columns(
        row().font_weight(FontWeight::SEMIBOLD),
        t("report-file").into_any_element(),
        div().child(t("report-what")),
        div().child(t("report-size")),
    );
    let files = preview.files.iter().map(|file| {
        columns(
            row(),
            path(SharedString::from(format!("file-{}", file.name)), file.name.clone()).into_any_element(),
            words(file.summary.clone()).text_color(c.text_muted),
            div().child(size(file.bytes)),
        )
    });
    let total = t("report-total")
        .replace("{files}", &Region::get(cx).number(preview.files.len() as f64, 0))
        .replace("{size}", &size(preview.total_bytes));
    let removed = removed(&preview.redactions, cx);
    let removed = (!removed.is_empty()).then(|| words(t("report-removed").replace("{list}", &removed.join(", "))));
    let left_out = (!preview.notes.is_empty()).then(|| {
        let notes = preview.notes.iter().map(|note| note.clone().into());
        div()
            .flex()
            .flex_col()
            .gap(space.s1)
            .child(t("report-left-out"))
            .child(points(notes, &theme))
            .text_color(c.text_muted)
    });
    div()
        .flex()
        .flex_col()
        .gap(space.s3)
        .child(div().flex().flex_col().child(head).children(files))
        .child(words(total).text_color(c.text_muted))
        .children(removed)
        .children(left_out)
}

/// Where the list lies that says what the codes of a saved report stand for.
fn names(list: &NameList, cx: &App) -> Option<Div> {
    let theme = Theme::get(cx);
    let column = div().flex().flex_col().gap(theme.space.s1).pt(theme.space.s2);
    Some(match list {
        NameList::NotNeeded => return None,
        NameList::Written { path, missing } => column
            .child(words(t("report-names-at")))
            .child(div().font_family(MONO).child(selectable("names-place", path.clone())))
            .children(match missing {
                0 => None,
                1 => Some(words(t("report-names-missing-one"))),
                n => Some(words(
                    t("report-names-missing").replace("{n}", &Region::get(cx).number(*n as f64, 0)),
                )),
            }),
        NameList::NotWritten { message } => column
            .text_color(theme.colors.danger)
            .child(words(t("report-names-not").replace("{why}", message))),
    })
}

impl View {
    /// How the saving stands, above the buttons.
    fn state(&self, cx: &App) -> Option<Div> {
        let theme = Theme::get(cx);
        let c = theme.colors;
        let column = |title: SharedString| {
            div()
                .flex()
                .flex_col()
                .gap(theme.space.s1)
                .child(words(title).font_weight(FontWeight::SEMIBOLD))
        };
        Some(match (self.saving, &self.ended) {
            (Some(Saving::Chooses), _) => words(t("report-chooses")).text_color(c.text_muted),
            (Some(Saving::Writes), _) => words(t("report-writes")),
            (None, None) => return None,
            (None, Some(SaveOutcome::Saved(saved))) => column(t("report-saved"))
                .child(div().font_family(MONO).child(selectable("saved-place", saved.path.clone())))
                .child(div().text_color(c.text_muted).child(t("report-attach")))
                .children(names(&saved.names, cx)),
            (None, Some(SaveOutcome::Dismissed)) => words(t("report-dismissed")).text_color(c.text_muted),
            (None, Some(SaveOutcome::Cancelled)) => words(t("report-stopped")).text_color(c.text_muted),
            (None, Some(SaveOutcome::Failed { message })) => column(t("report-failed"))
                .text_color(c.danger)
                .child(div().text_color(c.text).child(selectable("save-why", message.clone()))),
        })
    }

    fn buttons(&self, cx: &mut Context<Self>) -> Vec<Button> {
        let click =
            |f: fn(&mut Self, &mut Window, &mut Context<Self>)| cx.listener(move |view, _: &ClickEvent, window, cx| f(view, window, cx));
        let logs = Button::new("open-logs", Kind::Ordinary, t("report-logs"))
            .on_click(click(|view, _, cx| browser::open_folder(&view.reports.logs, cx).detach()));
        if matches!(self.ended, Some(SaveOutcome::Saved(_))) {
            let done = Button::new("done", Kind::Main, t("report-done"));
            return vec![
                logs,
                done.on_click(click(|_, window, cx| windows::ask_to_close(window.window_handle(), cx))),
            ];
        }
        let save = Button::new("save-report", Kind::Main, t("report-save"))
            .off(self.saving.is_some() || self.report.as_ref().is_none())
            .on_click(click(|view, window, cx| view.save(window, cx)));
        let stop = (self.saving == Some(Saving::Writes))
            .then(|| Button::new("stop-saving", Kind::Ordinary, t("report-stop")).on_click(|_, _, cx| stop(cx)));
        [logs].into_iter().chain(stop).chain([save]).collect()
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *Theme::get(cx);
        let (space, c) = (theme.space, theme.colors);
        let group = |title: SharedString| {
            div()
                .flex()
                .flex_col()
                .gap(space.s2)
                .child(text(theme.text.subtitle).font_weight(FontWeight::SEMIBOLD).child(title))
        };
        let not_in = [t("report-no-contents"), t("report-no-secrets"), t("report-no-names")];
        let contents = match self.report.as_ref() {
            Some(reply) => contents(reply, cx),
            None => div().h(px(120.0)).child(Instead::waiting("report-waits")),
        };
        let page = text(theme.text.body)
            .p(space.s6)
            .flex()
            .flex_col()
            .gap(space.s4)
            .child(words(t("report-lede")))
            .child(words(t("report-public")).font_weight(FontWeight::SEMIBOLD))
            .child(
                Field::lines("report-typed", t("report-describe"), &self.typed, cx)
                    .about(t("report-hint"))
                    .on(c.bg),
            )
            .child(
                group(t("report-not-in"))
                    .child(points(not_in, &theme).text_color(c.text_muted))
                    .child(words(t("report-may-remain")).text_color(c.text_muted))
                    .child(words(t("report-codes")).text_color(c.text_muted)),
            )
            .child(group(t("report-contains")).child(contents));
        let foot = text(theme.text.body)
            .px(space.s6)
            .py(space.s4)
            .border_t_1()
            .border_color(c.hairline)
            .flex()
            // Beside the buttons where both have room, else above them, so that the page keeps its place in a small window.
            .flex_wrap()
            .justify_end()
            .items_center()
            .gap(space.s4)
            .children(self.state(cx).map(|state| div().flex_1().min_w(px(300.0)).child(state)))
            .child(div().flex().flex_none().gap(space.s2).children(self.buttons(cx)));
        Frame::new(t("report-title")).child(
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex_1()
                        .min_h(px(0.0))
                        .debug_selector(|| "report-page".into())
                        .child(div().size_full().overflow_y_scrollbar().id("report-scroll").child(page)),
                )
                .child(foot),
        )
    }
}
